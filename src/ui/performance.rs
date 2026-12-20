//! Performance tab: resource list on the left, charts and figures on the right.

use egui::{Color32, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use crate::app::TaskApp;
use crate::sys::gpu::{GpuState, Vendor};
use crate::ui::chart::{self, ChartOpts, HISTORY, Line, Series, nice_max, nice_max_bytes};
use crate::ui::{fmt, t, theme};

#[derive(Clone, PartialEq, Eq, Default)]
pub enum PerfItem {
    #[default]
    Cpu,
    Mem,
    Net(String),
    Disk(String),
    Gpu(usize),
}

#[derive(Default)]
pub struct PerfState {
    pub sel: PerfItem,
    pub per_core: bool,
    pub show_plumbing: bool,
}

fn border(_ui: &Ui, accent: Color32) -> Color32 {
    accent
}

/// Big figure with a small caption above it.
fn stat(ui: &mut Ui, label: &str, value: impl Into<String>) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.label(RichText::new(label).small().weak());
        ui.label(
            RichText::new(value.into())
                .size(21.0)
                .strong()
                .color(theme::hash_color(label)),
        );
    });
    ui.add_space(22.0);
}

fn kv_grid(ui: &mut Ui, id: &str, rows: &[(&str, String)]) {
    egui::Grid::new(id).num_columns(2).spacing([18.0, 3.0]).show(ui, |ui| {
        let th = t();
        for (i, (k, v)) in rows.iter().enumerate() {
            let c = th.rainbow[(i + 3) % th.rainbow.len()];
            ui.horizontal(|ui| {
                theme::dot(ui, c);
                ui.label(RichText::new(*k).color(theme::mix(th.weak, c, 0.6)));
            });
            ui.label(RichText::new(v).color(th.text));
            ui.end_row();
        }
    });
}

fn legend(ui: &mut Ui, color: Color32, text: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
    ui.painter().rect_filled(r, 6.0, color);
    ui.label(RichText::new(text).small().color(color));
}

impl TaskApp {
    fn span_label(&self) -> String {
        format!("{} seconds", HISTORY as u64 * self.interval_ms / 1000)
    }

    pub fn performance_ui(&mut self, ui: &mut Ui) {
        // Fall back to CPU when the selected device disappeared (USB disk unplugged…).
        let exists = match &self.perf.sel {
            PerfItem::Net(n) => self
                .snap
                .nets
                .iter()
                .any(|x| &x.name == n && (self.perf.show_plumbing || !x.plumbing)),
            PerfItem::Disk(d) => self.snap.disks.iter().any(|x| &x.name == d),
            PerfItem::Gpu(i) => *i < self.snap.gpus.len(),
            _ => true,
        };
        if !exists && self.samples > 0 {
            self.perf.sel = PerfItem::Cpu;
        }

        egui::Panel::left("perf_side")
            .resizable(false)
            .exact_size(250.0)
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                right: 8,
                ..Default::default()
            }))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.perf_sidebar(ui));
            });
        egui::CentralPanel::no_frame().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.add_space(2.0);
                match self.perf.sel.clone() {
                    PerfItem::Cpu => self.cpu_view(ui),
                    PerfItem::Mem => self.mem_view(ui),
                    PerfItem::Net(n) => self.net_view(ui, &n),
                    PerfItem::Disk(d) => self.disk_view(ui, &d),
                    PerfItem::Gpu(i) => self.gpu_view(ui, i),
                }
            });
        });
    }

    fn perf_sidebar(&mut self, ui: &mut Ui) {
        let s = &self.snap;
        let h = &self.hist;
        let mut pick = None;

        let cpu_sub = if s.cpu_freq_mhz > 0.0 {
            format!("{:.0}%  {:.2} GHz", s.cpu_total, s.cpu_freq_mhz / 1000.0)
        } else {
            format!("{:.0}%", s.cpu_total)
        };
        if side_item(
            ui,
            self.perf.sel == PerfItem::Cpu,
            "CPU",
            &cpu_sub,
            &[Line::filled(&h.cpu, t().cpu)],
            100.0,
            t().cpu,
        ) {
            pick = Some(PerfItem::Cpu);
        }
        let mem_sub = format!(
            "{}/{} ({:.0}%)",
            fmt::bytes(s.mem.used),
            fmt::bytes(s.mem.total),
            h.mem.last()
        );
        if side_item(
            ui,
            self.perf.sel == PerfItem::Mem,
            "Memory",
            &mem_sub,
            &[Line::filled(&h.mem, t().mem)],
            100.0,
            t().mem,
        ) {
            pick = Some(PerfItem::Mem);
        }
        for d in &s.disks {
            let Some((_, _, busy)) = h.disk.get(&d.name) else {
                continue;
            };
            let title = format!("Disk {}", d.name);
            let sub = format!(
                "{}\n{:.0}%",
                if d.model.is_empty() {
                    fmt::bytes(d.size)
                } else {
                    d.model.clone()
                },
                d.busy
            );
            let sel = self.perf.sel == PerfItem::Disk(d.name.clone());
            if side_item(ui, sel, &title, &sub, &[Line::filled(busy, t().disk)], 100.0, t().disk) {
                pick = Some(PerfItem::Disk(d.name.clone()));
            }
        }
        let hidden = s.nets.iter().filter(|n| n.plumbing).count();
        for n in &s.nets {
            if n.plumbing && !self.perf.show_plumbing {
                continue;
            }
            let Some((rx, tx)) = h.net.get(&n.name) else {
                continue;
            };
            let kind = if n.name.starts_with("wl") {
                "Wi-Fi"
            } else if n.name.starts_with('e') {
                "Ethernet"
            } else {
                "Network"
            };
            let title = format!("{kind} {}", n.name);
            let sub = format!("S: {}  R: {}", fmt::bits(n.tx_rate), fmt::bits(n.rx_rate));
            let max = nice_max(rx.max().max(tx.max()) * 8.0, 8000.0) / 8.0;
            let sel = self.perf.sel == PerfItem::Net(n.name.clone());
            if side_item(
                ui,
                sel,
                &title,
                &sub,
                &[Line::filled(rx, t().net), Line::plain(tx, t().net_tx)],
                max,
                t().net,
            ) {
                pick = Some(PerfItem::Net(n.name.clone()));
            }
        }
        for (i, g) in s.gpus.iter().enumerate() {
            let Some(gh) = h.gpu.get(i) else { continue };
            let sub = match &g.state {
                GpuState::Sleeping => format!("{}\nSleeping", short_gpu_name(&g.name)),
                GpuState::Idle => format!("{}\nIdle", short_gpu_name(&g.name)),
                GpuState::Error(_) => format!("{}\nUnavailable", short_gpu_name(&g.name)),
                GpuState::Active => {
                    let temp = g.temp.map(|t| format!(" ({t:.0} °C)")).unwrap_or_default();
                    format!("{}\n{:.0}%{temp}", short_gpu_name(&g.name), g.util.unwrap_or(0.0))
                }
            };
            let sel = self.perf.sel == PerfItem::Gpu(i);
            if side_item(
                ui,
                sel,
                &format!("GPU {i}"),
                &sub,
                &[Line::filled(&gh.util, t().gpu)],
                100.0,
                t().gpu,
            ) {
                pick = Some(PerfItem::Gpu(i));
            }
        }
        if hidden > 0 {
            ui.add_space(6.0);
            ui.checkbox(
                &mut self.perf.show_plumbing,
                format!("Show {hidden} container/VM adapters"),
            );
        }
        if let Some(p) = pick {
            self.perf.sel = p;
        }
    }

    fn cpu_view(&mut self, ui: &mut Ui) {
        let info = self.mon.info.clone();
        let s = &self.snap;
        let span = self.span_label();
        ui.horizontal(|ui| {
            ui.heading(RichText::new("🔥 CPU").color(t().cpu).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(&info.cpu_model).size(16.0));
            });
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("% Utilization").small().weak());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.toggle_value(&mut self.perf.per_core, "Per-core")
                    .on_hover_text("One graph per logical processor");
            });
        });

        let w = ui.available_width();
        let chart_h = (ui.available_height() * 0.55).clamp(200.0, 520.0);
        let b = border(ui, t().cpu);
        let n = self.hist.cores.len();
        if self.perf.per_core && n > 1 {
            let cols = ((n as f32 * 1.6).sqrt().ceil() as usize).clamp(1, n);
            let rows = n.div_ceil(cols);
            let gap = 4.0;
            let cw = (w - gap * (cols - 1) as f32) / cols as f32;
            let ch = ((chart_h - gap * (rows - 1) as f32) / rows as f32).max(40.0);
            for r in 0..rows {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for c in 0..cols {
                        let i = r * cols + c;
                        if i >= n {
                            break;
                        }
                        let label = format!("CPU {i}  {:.0}%", self.hist.cores[i].last());
                        chart::chart(
                            ui,
                            vec2(cw, ch),
                            &[Line::filled(&self.hist.cores[i], t().rainbow[i % 8])],
                            &ChartOpts {
                                max: 100.0,
                                grid: false,
                                top_right: None,
                                top_left: Some(&label),
                                bottom_left: None,
                                border: t().rainbow[i % 8],
                            },
                        );
                    }
                });
                ui.add_space(gap - ui.spacing().item_spacing.y);
            }
        } else {
            chart::chart(
                ui,
                vec2(w, chart_h),
                &[Line::filled(&self.hist.cpu, t().cpu)],
                &ChartOpts {
                    max: 100.0,
                    grid: true,
                    top_right: Some("100%"),
                    top_left: None,
                    bottom_left: Some(&span),
                    border: b,
                },
            );
        }
        ui.add_space(12.0);

        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    stat(ui, "Utilization", format!("{:.0}%", s.cpu_total));
                    stat(
                        ui,
                        "Speed",
                        if s.cpu_freq_mhz > 0.0 {
                            format!("{:.2} GHz", s.cpu_freq_mhz / 1000.0)
                        } else {
                            "—".into()
                        },
                    );
                    if let Some(t) = s.cpu_temp {
                        stat(ui, "Temperature", format!("{t:.0} °C"));
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    stat(ui, "Processes", s.procs.len().to_string());
                    stat(ui, "Threads", s.threads.to_string());
                    stat(ui, "Running", s.running.to_string());
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    stat(ui, "Up time", fmt::duration(s.uptime));
                    stat(
                        ui,
                        "Load average",
                        format!("{:.2}  {:.2}  {:.2}", s.load[0], s.load[1], s.load[2]),
                    );
                });
            });
            ui.add_space(30.0);
            kv_grid(
                ui,
                "cpu_kv",
                &[
                    (
                        "Base / max speed",
                        if info.cpu_max_mhz > 0.0 {
                            format!("{:.2} GHz", info.cpu_max_mhz / 1000.0)
                        } else {
                            "—".into()
                        },
                    ),
                    ("Sockets", info.sockets.to_string()),
                    ("Cores", info.physical_cores.to_string()),
                    ("Logical processors", info.logical_cpus.to_string()),
                    ("Host", info.hostname.clone()),
                    ("OS", info.os_name.clone()),
                    ("Kernel", info.kernel.clone()),
                ],
            );
        });
    }

    fn mem_view(&mut self, ui: &mut Ui) {
        let m = self.snap.mem.clone();
        let span = self.span_label();
        ui.horizontal(|ui| {
            ui.heading(RichText::new("📦 Memory").color(t().mem).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(fmt::bytes(m.total)).size(16.0));
            });
        });
        ui.label(RichText::new("Memory usage").small().weak());
        let w = ui.available_width();
        let b = border(ui, t().mem);
        let total = fmt::bytes(m.total);
        chart::chart(
            ui,
            vec2(w, (ui.available_height() * 0.45).clamp(180.0, 420.0)),
            &[Line::filled(&self.hist.mem, t().mem)],
            &ChartOpts {
                max: 100.0,
                grid: true,
                top_right: Some(&total),
                top_left: None,
                bottom_left: Some(&span),
                border: b,
            },
        );
        ui.add_space(10.0);

        // Composition: in use | cache+buffers | free
        ui.label(RichText::new("Memory composition").small().weak());
        let (rect, resp) = ui.allocate_exact_size(vec2(w, 34.0), Sense::hover());
        let painter = ui.painter_at(rect);
        let tot = m.total.max(1) as f32;
        let cache = m.cached + m.buffers;
        let used_w = rect.width() * (m.used as f32 / tot);
        let cache_w = rect.width() * ((cache.min(m.total - m.used.min(m.total))) as f32 / tot);
        painter.rect_filled(rect, 0.0, t().chart_bg);
        let r1 = Rect::from_min_size(rect.min, vec2(used_w, rect.height()));
        theme::hgrad(
            &painter,
            r1,
            t().mem.gamma_multiply(0.85),
            t().tabs[1].gamma_multiply(0.85),
        );
        let r2 = Rect::from_min_size(pos2(r1.right(), rect.top()), vec2(cache_w, rect.height()));
        theme::hgrad(
            &painter,
            r2,
            t().info.gamma_multiply(0.35),
            t().cpu.gamma_multiply(0.25),
        );
        painter.line_segment(
            [pos2(r1.right(), rect.top()), pos2(r1.right(), rect.bottom())],
            Stroke::new(1.0, b),
        );
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0, b), StrokeKind::Inside);
        resp.on_hover_text(format!(
            "In use: {}\nCached + buffers: {}\nFree: {}",
            fmt::bytes(m.used),
            fmt::bytes(cache),
            fmt::bytes(m.free)
        ));
        ui.horizontal(|ui| {
            legend(ui, t().mem, "In use");
            legend(ui, t().cpu, "Cached / buffers");
            legend(ui, t().weak, "Free");
        });
        ui.add_space(10.0);

        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    stat(ui, "In use", fmt::bytes(m.used));
                    stat(ui, "Available", fmt::bytes(m.available));
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    stat(ui, "Cached", fmt::bytes(m.cached));
                    stat(ui, "Buffers", fmt::bytes(m.buffers));
                    stat(ui, "Shared", fmt::bytes(m.shmem));
                });
            });
            ui.add_space(30.0);
            if m.swap_total > 0 {
                ui.vertical(|ui| {
                    ui.label(RichText::new(format!(
                        "Swap  {} / {}",
                        fmt::bytes(m.swap_used),
                        fmt::bytes(m.swap_total)
                    )));
                    let sw = (ui.available_width()).clamp(200.0, 420.0);
                    chart::chart(
                        ui,
                        vec2(sw, 90.0),
                        &[Line::filled(&self.hist.swap, t().mem)],
                        &ChartOpts {
                            max: 100.0,
                            grid: false,
                            top_right: None,
                            top_left: None,
                            bottom_left: None,
                            border: b,
                        },
                    );
                });
            }
        });
    }

    fn net_view(&mut self, ui: &mut Ui, name: &str) {
        let Some(n) = self.snap.nets.iter().find(|x| x.name == name).cloned() else {
            return;
        };
        let empty = (Series::default(), Series::default());
        let (rx, tx) = self.hist.net.get(name).unwrap_or(&empty);
        let span = self.span_label();
        ui.horizontal(|ui| {
            ui.heading(
                RichText::new(if n.name.starts_with("wl") {
                    "📶 Wi-Fi"
                } else {
                    "🌐 Network"
                })
                .color(t().net)
                .strong(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(&n.name).size(16.0));
            });
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Throughput").small().weak());
            ui.add_space(12.0);
            legend(ui, t().net, "Receive");
            legend(ui, t().net_tx, "Send");
        });
        let max = nice_max(rx.max().max(tx.max()) * 8.0, 8000.0) / 8.0;
        let top = fmt::bits(max as f64);
        let w = ui.available_width();
        chart::chart(
            ui,
            vec2(w, (ui.available_height() * 0.55).clamp(200.0, 520.0)),
            &[Line::filled(rx, t().net), Line::plain(tx, t().net_tx)],
            &ChartOpts {
                max,
                grid: true,
                top_right: Some(&top),
                top_left: None,
                bottom_left: Some(&span),
                border: border(ui, t().net),
            },
        );
        ui.add_space(12.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    stat(ui, "Send", fmt::bits(n.tx_rate));
                    stat(ui, "Receive", fmt::bits(n.rx_rate));
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    stat(ui, "Total sent", fmt::bytes(n.tx_total));
                    stat(ui, "Total received", fmt::bytes(n.rx_total));
                });
            });
            ui.add_space(30.0);
            kv_grid(
                ui,
                "net_kv",
                &[
                    ("Interface", n.name.clone()),
                    ("IPv4 address", n.ipv4.clone().unwrap_or_else(|| "—".into())),
                    ("Send (bytes)", fmt::rate(n.tx_rate)),
                    ("Receive (bytes)", fmt::rate(n.rx_rate)),
                ],
            );
        });
    }

    fn disk_view(&mut self, ui: &mut Ui, name: &str) {
        let Some(d) = self.snap.disks.iter().find(|x| x.name == name).cloned() else {
            return;
        };
        let empty = (Series::default(), Series::default(), Series::default());
        let (rd, wr, busy) = self.hist.disk.get(name).unwrap_or(&empty);
        let span = self.span_label();
        ui.horizontal(|ui| {
            ui.heading(RichText::new(format!("💾 Disk {}", d.name)).color(t().disk).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(&d.model).size(16.0));
            });
        });
        let w = ui.available_width();
        let b = border(ui, t().disk);
        let h = (ui.available_height() * 0.32).clamp(140.0, 320.0);
        ui.label(RichText::new("Active time").small().weak());
        chart::chart(
            ui,
            vec2(w, h),
            &[Line::filled(busy, t().disk)],
            &ChartOpts {
                max: 100.0,
                grid: true,
                top_right: Some("100%"),
                top_left: None,
                bottom_left: Some(&span),
                border: b,
            },
        );
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Transfer rate").small().weak());
            ui.add_space(12.0);
            legend(ui, t().disk, "Read");
            legend(ui, t().disk_w, "Write");
        });
        let max = nice_max_bytes(rd.max().max(wr.max()), 1024.0 * 1024.0);
        let top = fmt::rate(max as f64);
        chart::chart(
            ui,
            vec2(w, h * 0.7),
            &[Line::filled(rd, t().disk), Line::plain(wr, t().disk_w)],
            &ChartOpts {
                max,
                grid: true,
                top_right: Some(&top),
                top_left: None,
                bottom_left: None,
                border: b,
            },
        );
        ui.add_space(12.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    stat(ui, "Active time", format!("{:.0}%", d.busy));
                    stat(ui, "Read speed", fmt::rate(d.read_rate));
                    stat(ui, "Write speed", fmt::rate(d.write_rate));
                });
            });
            ui.add_space(30.0);
            kv_grid(
                ui,
                "disk_kv",
                &[
                    ("Device", format!("/dev/{}", d.name)),
                    ("Capacity", fmt::bytes(d.size)),
                    ("Read since boot", fmt::bytes(d.read_total)),
                    ("Written since boot", fmt::bytes(d.write_total)),
                ],
            );
        });
    }

    fn gpu_view(&mut self, ui: &mut Ui, i: usize) {
        let Some(g) = self.snap.gpus.get(i).cloned() else {
            return;
        };
        let th = t();
        let span = self.span_label();
        let empty = crate::app::GpuHistory::default();
        let h = self.hist.gpu.get(i).unwrap_or(&empty);
        ui.horizontal(|ui| {
            ui.heading(RichText::new(format!("🎮 GPU {i}")).color(th.gpu).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(&g.name).size(16.0));
            });
        });

        let banner = |ui: &mut Ui, color: Color32, text: &str| {
            egui::Frame::new()
                .fill(color.gamma_multiply(0.14))
                .stroke(Stroke::new(1.0, color.gamma_multiply(0.6)))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(text).color(color));
                });
            ui.add_space(6.0);
        };
        match &g.state {
            GpuState::Sleeping => banner(
                ui,
                th.info,
                "🌙 Sleeping: the GPU is powered off to save battery. It wakes up on its own when an app needs it; \
                 Task Manager does not wake it just to read it.",
            ),
            GpuState::Idle => banner(
                ui,
                th.info,
                "Idle: readings paused for a moment so the GPU can power down (checking again shortly).",
            ),
            GpuState::Error(e) => banner(ui, th.warn, &format!("⚠ {e}")),
            GpuState::Active => {}
        }

        // Engine charts, four per row like Windows (3D, Copy, Video Decode, …).
        let engines: Vec<(String, f32)> = if g.engines.is_empty() {
            vec![("Utilization".to_string(), g.util.unwrap_or(0.0))]
        } else {
            g.engines.clone()
        };
        let w = ui.available_width();
        let gap = 6.0;
        let per_row = engines.len().clamp(1, 4);
        let cw = (w - gap * (per_row - 1) as f32) / per_row as f32;
        let ch = if per_row == 1 {
            (ui.available_height() * 0.4).clamp(180.0, 420.0)
        } else {
            150.0
        };
        let fallback = Series::default();
        for chunk in engines.chunks(per_row) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (k, (name, v)) in chunk.iter().enumerate() {
                    let idx = engines.iter().position(|e| &e.0 == name).unwrap_or(k);
                    let color = if idx == 0 {
                        th.gpu
                    } else {
                        th.rainbow[(idx * 2 + 1) % th.rainbow.len()]
                    };
                    let series = if g.engines.is_empty() {
                        &h.util
                    } else {
                        h.engines.get(name).unwrap_or(&fallback)
                    };
                    let label = format!("{name}  {v:.0}%");
                    chart::chart(
                        ui,
                        vec2(cw, ch),
                        &[Line::filled(series, color)],
                        &ChartOpts {
                            max: 100.0,
                            grid: per_row == 1,
                            top_right: None,
                            top_left: Some(&label),
                            bottom_left: if per_row == 1 { Some(&span) } else { None },
                            border: color,
                        },
                    );
                }
            });
            ui.add_space(gap - ui.spacing().item_spacing.y);
        }
        ui.add_space(8.0);

        // Memory: dedicated (VRAM) when the card reports it, else shared system memory; nothing
        // for a sleeping discrete GPU whose memory size is not known yet.
        let dedicated = g.mem_total.is_some();
        let memory = if dedicated {
            Some((&h.mem, g.mem_total.unwrap_or(0), "Dedicated GPU memory usage"))
        } else if g.shared_used.is_some() {
            let cap = nice_max_bytes(h.shared.max(), 256.0 * 1024.0 * 1024.0) as u64;
            Some((&h.shared, cap, "Shared GPU memory usage"))
        } else {
            None
        };
        if let Some((series, cap, title)) = memory {
            ui.label(RichText::new(title).small().weak());
            let top = fmt::bytes(cap);
            chart::chart(
                ui,
                vec2(w, 110.0),
                &[Line::filled(series, th.mem)],
                &ChartOpts {
                    max: cap.max(1) as f32,
                    grid: false,
                    top_right: Some(&top),
                    top_left: None,
                    bottom_left: None,
                    border: th.mem,
                },
            );
            ui.add_space(12.0);
        }
        let used = g.mem_used.unwrap_or(0);
        let cap = g.mem_total.unwrap_or(0);

        let opt = |v: Option<String>| v.unwrap_or_else(|| "—".into());
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    stat(ui, "Utilization", opt(g.util.map(|u| format!("{u:.0}%"))));
                    if dedicated {
                        stat(
                            ui,
                            "Dedicated memory",
                            format!("{} / {}", fmt::bytes(used), fmt::bytes(cap)),
                        );
                    }
                    if let Some(sh) = g.shared_used {
                        stat(ui, "Shared memory", fmt::bytes(sh));
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if let Some(t) = g.temp {
                        stat(ui, "GPU temperature", format!("{t:.0} °C"));
                    }
                    if let Some(p) = g.power_w {
                        let lim = g.power_limit_w.map(|l| format!(" / {l:.0} W")).unwrap_or_default();
                        stat(ui, "Power", format!("{p:.1} W{lim}"));
                    }
                    if let Some(c) = g.clock_mhz {
                        stat(ui, "Clock", format!("{c} MHz"));
                    }
                    if let Some(f) = g.fan {
                        stat(ui, "Fan", format!("{f}%"));
                    }
                });
            });
            ui.add_space(30.0);
            let vendor = match g.vendor {
                Vendor::Nvidia => "NVIDIA",
                Vendor::Intel => "Intel",
                Vendor::Amd => "AMD",
                Vendor::Other => "Other",
            };
            let driver = match &g.driver_version {
                Some(v) => format!("{} {v}", g.driver),
                None => g.driver.clone(),
            };
            let mut rows = vec![
                ("Vendor", vendor.to_string()),
                ("Driver", driver),
                ("PCI address", g.pdev.clone()),
            ];
            if let Some(c) = g.max_clock_mhz {
                rows.push(("Max clock", format!("{c} MHz")));
            }
            if let Some(m) = g.mem_clock_mhz {
                rows.push(("Memory clock", format!("{m} MHz")));
            }
            if let Some(l) = g.power_limit_w {
                rows.push(("Power limit", format!("{l:.0} W")));
            }
            rows.push(("Index", g.index.to_string()));
            kv_grid(ui, "gpu_kv", &rows);
        });
    }
}

/// "NVIDIA GeForce RTX 4060 Max-Q / Mobile" → "NVIDIA GeForce RTX 4060" for the sidebar.
fn short_gpu_name(name: &str) -> String {
    let n = name.split(" / ").next().unwrap_or(name);
    let n = n
        .trim_end_matches(" Max-Q")
        .trim_end_matches(" Mobile")
        .trim_end_matches(" Laptop GPU");
    if n.chars().count() > 24 {
        format!("{}…", n.chars().take(23).collect::<String>())
    } else {
        n.to_string()
    }
}

fn side_item(ui: &mut Ui, selected: bool, title: &str, sub: &str, lines: &[Line], max: f32, accent: Color32) -> bool {
    let th = t();
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 66.0), Sense::click());
    let painter = ui.painter_at(rect);
    if selected {
        painter.rect_filled(rect, 10.0, accent.gamma_multiply(0.10));
        theme::hgrad(
            &painter,
            rect.shrink2(vec2(6.0, 0.0)),
            accent.gamma_multiply(0.30),
            accent.gamma_multiply(0.02),
        );
        painter.rect_stroke(rect, 10.0, Stroke::new(1.5, accent), StrokeKind::Inside);
    } else if resp.hovered() {
        painter.rect_filled(rect, 10.0, accent.gamma_multiply(0.10));
        painter.rect_stroke(
            rect,
            10.0,
            Stroke::new(1.0, accent.gamma_multiply(0.5)),
            StrokeKind::Inside,
        );
    }
    let spark = Rect::from_min_size(rect.min + vec2(8.0, 9.0), vec2(72.0, 48.0));
    chart::sparkline(ui, spark, lines, max, accent);
    let x = spark.right() + 10.0;
    painter.text(
        pos2(x, rect.top() + 10.0),
        egui::Align2::LEFT_TOP,
        title,
        egui::FontId::proportional(15.5),
        if selected || th.dark {
            theme::mix(accent, th.text, 0.25)
        } else {
            theme::mix(accent, Color32::BLACK, 0.2)
        },
    );
    painter.text(
        pos2(x, rect.top() + 31.0),
        egui::Align2::LEFT_TOP,
        sub,
        egui::FontId::proportional(12.0),
        th.weak,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}
