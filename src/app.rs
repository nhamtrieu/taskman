use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use egui::{Color32, RichText, Ui};

use crate::sys::{Cmd, Monitor, Snapshot};
use crate::ui::chart::Series;
use crate::ui::icons::Icons;
use crate::ui::performance::PerfState;
use crate::ui::processes::ProcessesState;
use crate::ui::services::ServicesState;
use crate::ui::startup::StartupState;
use crate::ui::{fmt, theme};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Processes,
    Performance,
    Services,
    FileSystems,
    Startup,
}

/// Rolling history of everything the Performance tab plots.
#[derive(Default)]
pub struct History {
    pub cpu: Series,
    pub cores: Vec<Series>,
    pub mem: Series,
    pub swap: Series,
    /// interface → (rx, tx) bytes/s
    pub net: HashMap<String, (Series, Series)>,
    /// disk → (read, write) bytes/s and busy %
    pub disk: HashMap<String, (Series, Series, Series)>,
    /// One per GPU, by index.
    pub gpu: Vec<GpuHistory>,
}

#[derive(Default)]
pub struct GpuHistory {
    pub util: Series,
    pub engines: HashMap<String, Series>,
    /// Dedicated memory used, bytes.
    pub mem: Series,
    /// Shared (system) memory used by GPU clients, bytes.
    pub shared: Series,
}

impl History {
    fn push(&mut self, s: &Snapshot) {
        self.cpu.push(s.cpu_total);
        self.cores.resize_with(s.cpu_cores.len(), Series::default);
        for (h, v) in self.cores.iter_mut().zip(&s.cpu_cores) {
            h.push(*v);
        }
        let pct = |a: u64, b: u64| {
            if b == 0 { 0.0 } else { a as f32 / b as f32 * 100.0 }
        };
        self.mem.push(pct(s.mem.used, s.mem.total));
        self.swap.push(pct(s.mem.swap_used, s.mem.swap_total));
        for n in &s.nets {
            let e = self.net.entry(n.name.clone()).or_default();
            e.0.push(n.rx_rate as f32);
            e.1.push(n.tx_rate as f32);
        }
        for d in &s.disks {
            let e = self.disk.entry(d.name.clone()).or_default();
            e.0.push(d.read_rate as f32);
            e.1.push(d.write_rate as f32);
            e.2.push(d.busy);
        }
        self.gpu.resize_with(s.gpus.len(), GpuHistory::default);
        for (h, g) in self.gpu.iter_mut().zip(&s.gpus) {
            h.util.push(g.util.unwrap_or(0.0));
            for (name, v) in &g.engines {
                h.engines.entry(name.clone()).or_default().push(*v);
            }
            // Engines that are only reported while the GPU is awake keep a continuous line.
            let present: Vec<&String> = g.engines.iter().map(|e| &e.0).collect();
            for (name, series) in h.engines.iter_mut() {
                if !present.contains(&name) {
                    series.push(0.0);
                }
            }
            h.mem.push(g.mem_used.unwrap_or(0) as f32);
            h.shared.push(g.shared_used.unwrap_or(0) as f32);
        }
    }
}

/// Set by SIGUSR1, which the top-bar item sends to bring this window to the front.
static RAISE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn on_raise(_: libc::c_int) {
    RAISE.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn listen_for_raise() {
    // SAFETY: the handler only stores to an atomic, which is async-signal-safe.
    unsafe { libc::signal(libc::SIGUSR1, on_raise as *const () as libc::sighandler_t) };
}

pub struct Toast {
    pub text: String,
    pub error: bool,
    pub at: Instant,
}

/// Work finished on a background thread, applied to the app on the UI thread.
pub type Job = Box<dyn FnOnce(&mut TaskApp) + Send>;

pub const INTERVALS: [(u64, &str); 5] = [
    (500, "0.5 s"),
    (1000, "1 s"),
    (2000, "2 s"),
    (3000, "3 s"),
    (5000, "5 s"),
];

pub struct TaskApp {
    pub ctx: egui::Context,
    pub mon: Monitor,
    pub snap: Snapshot,
    pub samples: u64,
    pub hist: History,
    pub tab: Tab,
    pub interval_ms: u64,
    pub paused: bool,
    pub procs: ProcessesState,
    pub perf: PerfState,
    pub services: ServicesState,
    pub startup: StartupState,
    pub icons: Icons,
    pub toast: Option<Toast>,
    pub saved_settings: Option<String>,
    jobs_tx: Sender<Job>,
    jobs_rx: Receiver<Job>,
}

impl TaskApp {
    pub fn new(cc: &eframe::CreationContext) -> Self {
        let ctx = cc.egui_ctx.clone();
        setup_style(&ctx);
        let repaint = ctx.clone();
        let interval_ms = 1000;
        let mon = Monitor::start(Duration::from_millis(interval_ms), move || repaint.request_repaint());
        let (jobs_tx, jobs_rx) = mpsc::channel();
        let mut app = TaskApp {
            ctx,
            mon,
            snap: Snapshot::default(),
            samples: 0,
            hist: History::default(),
            tab: Tab::Processes,
            interval_ms,
            paused: false,
            procs: ProcessesState::default(),
            perf: PerfState::default(),
            services: ServicesState::default(),
            startup: StartupState::default(),
            icons: Icons::default(),
            toast: None,
            saved_settings: None,
            jobs_tx,
            jobs_rx,
        };
        app.load_settings();
        // Dev override (not saved unless something else changes afterwards).
        match std::env::var("TASKMAN_TAB").as_deref() {
            Ok("procs") => app.tab = Tab::Processes,
            Ok("perf") => app.tab = Tab::Performance,
            Ok("services") => app.tab = Tab::Services,
            Ok("fs") => app.tab = Tab::FileSystems,
            Ok("startup") => app.tab = Tab::Startup,
            _ => {}
        }
        app.saved_settings = Some(app.settings_text());
        egui_extras::install_image_loaders(&app.ctx);
        app.icons.loading = true;
        app.spawn(crate::apps::AppIndex::build, |app, index| {
            app.icons.index = Some(std::sync::Arc::new(index));
            app.icons.loading = false;
        });
        app
    }

    /// Run `work` on a worker thread, then `done` with its result on the UI thread.
    pub fn spawn<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut TaskApp, T) + Send + 'static,
    ) {
        let tx = self.jobs_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let r = work();
            let _ = tx.send(Box::new(move |app: &mut TaskApp| done(app, r)));
            ctx.request_repaint();
        });
    }

    pub fn notify(&mut self, text: impl Into<String>, error: bool) {
        self.toast = Some(Toast {
            text: text.into(),
            error,
            at: Instant::now(),
        });
    }

    pub fn refresh_now(&self) {
        self.mon.send(Cmd::RefreshNow);
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        let th = crate::ui::t();
        let full = ui.max_rect();
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(theme::rainbow_text("⚡ TASK MANAGER", 17.0));
            ui.add_space(14.0);
            for (i, (tab, label)) in [
                (Tab::Processes, "📋 Processes"),
                (Tab::Performance, "📈 Performance"),
                (Tab::Services, "⚙ Services"),
                (Tab::FileSystems, "💾 File Systems"),
                (Tab::Startup, "🚀 Startup"),
            ]
            .into_iter()
            .enumerate()
            {
                let next = th.tabs[(i + 1) % th.tabs.len()];
                if tab_pill(ui, label, self.tab == tab, th.tabs[i], next).clicked() {
                    self.tab = tab;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut idx = theme::current_index();
                egui::ComboBox::from_id_salt("theme")
                    .selected_text(format!("🎨 {}", crate::ui::t().name))
                    .width(130.0)
                    .show_ui(ui, |ui| {
                        for (i, t) in theme::THEMES.iter().enumerate() {
                            ui.selectable_value(&mut idx, i, t.name);
                        }
                    });
                if idx != theme::current_index() {
                    theme::set(&self.ctx, idx);
                }
                let current = INTERVALS
                    .iter()
                    .find(|i| i.0 == self.interval_ms)
                    .map(|i| i.1)
                    .unwrap_or("?");
                egui::ComboBox::from_id_salt("interval")
                    .selected_text(format!("⏱ {current}"))
                    .width(80.0)
                    .show_ui(ui, |ui| {
                        for (ms, label) in INTERVALS {
                            if ui.selectable_value(&mut self.interval_ms, ms, label).changed() {
                                self.mon.send(Cmd::SetInterval(Duration::from_millis(ms)));
                            }
                        }
                    });
                let (pause_text, pause_color) = if self.paused {
                    ("▶ Resume", th.ok)
                } else {
                    ("⏸ Pause", th.warn)
                };
                if ui
                    .button(RichText::new(pause_text).color(pause_color))
                    .on_hover_text("Freeze all readings")
                    .clicked()
                {
                    self.paused = !self.paused;
                    self.mon.send(Cmd::SetPaused(self.paused));
                }
                if ui
                    .button(RichText::new("⟳").color(th.info).size(16.0))
                    .on_hover_text("Refresh now (F5)")
                    .clicked()
                {
                    self.refresh_now();
                }
                if ui
                    .button(RichText::new("📌").color(th.tabs[4]).size(15.0))
                    .on_hover_text("Show CPU and memory in the top bar")
                    .clicked()
                {
                    if crate::tray::is_running() {
                        self.notify("Already in the top bar — click it for details", false);
                    } else {
                        match crate::tray::start() {
                            Ok(()) => self.notify("CPU and memory added to the top bar", false),
                            Err(e) => self.notify(format!("Cannot start the top-bar item: {e}"), true),
                        }
                    }
                }
            });
        });
        // Rainbow accent line along the bottom edge of the bar.
        let stripe = egui::Rect::from_min_max(
            egui::pos2(full.left() - 8.0, full.bottom() - 2.0),
            egui::pos2(full.right() + 8.0, full.bottom()),
        );
        theme::rainbow_stripe(ui.painter(), stripe);
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let th = crate::ui::t();
        let s = &self.snap;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let mem_pct = s.mem.used as f32 / s.mem.total.max(1) as f32;
            chip(ui, "⚙", "Processes", s.procs.len().to_string(), th.rainbow[4]);
            chip(ui, "🔀", "Threads", s.threads.to_string(), th.rainbow[5]);
            chip(
                ui,
                "🔥",
                "CPU",
                format!("{:.0}%", s.cpu_total),
                theme::heat(s.cpu_total / 100.0),
            );
            chip(
                ui,
                "📦",
                "Memory",
                format!("{} / {}", fmt::bytes(s.mem.used), fmt::bytes(s.mem.total)),
                theme::heat(mem_pct),
            );
            if s.mem.swap_total > 0 {
                chip(
                    ui,
                    "💤",
                    "Swap",
                    format!("{} / {}", fmt::bytes(s.mem.swap_used), fmt::bytes(s.mem.swap_total)),
                    th.rainbow[6],
                );
            }
            chip(
                ui,
                "📊",
                "Load",
                format!("{:.2} {:.2} {:.2}", s.load[0], s.load[1], s.load[2]),
                th.rainbow[1],
            );
            chip(ui, "⏰", "Up", fmt::duration(s.uptime), th.rainbow[3]);
            if self.paused {
                theme::pill(ui, "⏸ PAUSED", th.warn);
            }

            if let Some(t) = &self.toast {
                if t.at.elapsed() > Duration::from_secs(6) {
                    self.toast = None;
                } else {
                    let color = if t.error { th.bad } else { th.ok };
                    let text = format!("{} {}", if t.error { "✖" } else { "✔" }, t.text);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(text).color(color).strong()).truncate());
                    });
                    self.ctx.request_repaint_after(Duration::from_secs(1));
                }
            }
        });
    }
}

/// A tab button: outlined text in its own colour, filled with a gradient when selected.
fn tab_pill(ui: &mut Ui, label: &str, selected: bool, color: Color32, next: Color32) -> egui::Response {
    let th = crate::ui::t();
    let font = egui::FontId::proportional(15.0);
    let text_color = if selected { theme::on_accent() } else { color };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, text_color);
    let size = galley.size() + egui::vec2(24.0, 12.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let p = ui.painter();
    if selected {
        // Gradient fill clipped to a rounded shape: draw the gradient, then mask the corners.
        p.rect_filled(rect, 9.0, color);
        theme::hgrad(
            p,
            rect.shrink2(egui::vec2(9.0, 0.0)),
            color,
            theme::mix(color, next, 0.55),
        );
        p.rect_filled(
            egui::Rect::from_min_max(egui::pos2(rect.right() - 10.0, rect.top()), rect.right_bottom()),
            9.0,
            theme::mix(color, next, 0.55),
        );
    } else if resp.hovered() {
        p.rect_filled(rect, 9.0, color.gamma_multiply(0.16));
        p.rect_stroke(
            rect,
            9.0,
            egui::Stroke::new(1.0, color.gamma_multiply(0.7)),
            egui::StrokeKind::Inside,
        );
    } else {
        p.rect_stroke(
            rect,
            9.0,
            egui::Stroke::new(1.0, color.gamma_multiply(0.25)),
            egui::StrokeKind::Inside,
        );
    }
    let _ = th;
    p.galley(rect.center() - galley.size() / 2.0, galley, text_color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Status-bar chip: icon + caption + value on a tinted rounded background.
fn chip(ui: &mut Ui, icon: &str, key: &str, value: String, color: Color32) {
    let th = crate::ui::t();
    egui::Frame::new()
        .fill(color.gamma_multiply(if th.dark { 0.14 } else { 0.12 }))
        .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.45)))
        .corner_radius(9.0)
        .inner_margin(egui::Margin::symmetric(8, 1))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(RichText::new(icon).size(12.5));
            ui.label(RichText::new(key).size(12.5).color(th.weak));
            ui.label(RichText::new(value).size(12.5).color(color).strong());
        });
}

impl eframe::App for TaskApp {
    #[cfg(feature = "dev")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        crate::dev::raw_input(ctx, raw);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        for s in self.mon.drain() {
            self.hist.push(&s);
            self.snap = s;
            self.samples += 1;
            self.on_snapshot();
        }
        while let Ok(job) = self.jobs_rx.try_recv() {
            job(self);
        }
        if RAISE.swap(false, std::sync::atomic::Ordering::Relaxed) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if ui.ctx().input(|i| i.key_pressed(egui::Key::F5)) {
            self.refresh_now();
            if self.tab == Tab::Services {
                self.load_services();
            }
        }

        egui::Panel::top("tabs")
            .exact_size(48.0)
            .frame(
                egui::Frame::new()
                    .fill(crate::ui::t().bar)
                    .inner_margin(egui::Margin::symmetric(8, 0)),
            )
            .show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status")
            .exact_size(32.0)
            .frame(
                egui::Frame::new()
                    .fill(crate::ui::t().bar)
                    .inner_margin(egui::Margin::symmetric(8, 0)),
            )
            .show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::default().show(ui, |ui| match self.tab {
            Tab::Processes => self.processes_ui(ui),
            Tab::Performance => self.performance_ui(ui),
            Tab::Services => self.services_ui(ui),
            Tab::FileSystems => self.filesystems_ui(ui),
            Tab::Startup => self.startup_ui(ui),
        });
        self.process_windows(ui.ctx());
        self.save_settings_if_changed();
        #[cfg(feature = "dev")]
        crate::dev::maybe_screenshot(ui.ctx(), self.samples);
    }
}

impl TaskApp {
    fn on_snapshot(&mut self) {
        self.procs.on_snapshot(&self.snap);
    }
}

fn setup_style(ctx: &egui::Context) {
    use egui::{FontFamily, FontId, TextStyle};
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Small, FontId::new(12.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(14.5, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(14.5, FontFamily::Proportional)),
            (TextStyle::Heading, FontId::new(22.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(13.5, FontFamily::Monospace)),
        ]
        .into();
        s.spacing.button_padding = egui::vec2(8.0, 3.0);
        s.interaction.selectable_labels = false;
    });
    theme::apply(ctx);
}
