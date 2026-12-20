//! Startup tab: apps launched when the user logs in (XDG autostart).

use std::collections::HashMap;

use egui::{Align, Layout, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};

use crate::app::TaskApp;
use crate::apps::{exec_display, exec_program};
use crate::sys::startup::{self, Source, StartupEntry};
use crate::ui::{fmt, t, theme};

#[cfg(test)]
mod tests {
    use super::program_key;

    #[test]
    fn program_keys() {
        assert_eq!(
            program_key("sh -c '/usr/bin/nvidia-settings --load-config-only'"),
            "nvidia-settings"
        );
        assert_eq!(
            program_key("/usr/bin/gnome-keyring-daemon --start"),
            "gnome-keyring-daemon"
        );
        assert_eq!(program_key("env A=1 /snap/bin/slack -u"), "slack");
    }
}

#[derive(Default)]
pub struct AddForm {
    pub name: String,
    pub command: String,
    pub comment: String,
    pub icon: Option<String>,
    pub search: String,
}

#[derive(Default)]
pub struct StartupState {
    pub list: Vec<StartupEntry>,
    pub loaded: bool,
    pub filter: String,
    /// Entries for other desktops (KDE, XFCE…) and desktop components.
    pub show_all: bool,
    pub selected: Option<String>,
    pub add: Option<AddForm>,
    pub confirm_delete: Option<StartupEntry>,
}

/// Processes running a given program: (count, private memory).
fn running_programs(procs: &[crate::sys::ProcInfo]) -> HashMap<String, (u32, u64)> {
    let mut m: HashMap<String, (u32, u64)> = HashMap::new();
    for p in procs {
        let exe_base = p.exe.rsplit('/').next().unwrap_or("").trim_end_matches(" (deleted)");
        let mut keys = vec![p.name.to_lowercase()];
        if !exe_base.is_empty() && exe_base.to_lowercase() != keys[0] {
            keys.push(exe_base.to_lowercase());
        }
        for k in keys {
            let e = m.entry(k).or_default();
            e.0 += 1;
            e.1 += p.mem;
        }
    }
    m
}

/// Program name an entry starts, for matching running processes. `sh -c '<cmd> …'` → `<cmd>`.
fn program_key(exec: &str) -> String {
    let prog = exec_program(exec).unwrap_or_default();
    let base = prog.rsplit('/').next().unwrap_or(&prog).to_lowercase();
    if matches!(base.as_str(), "sh" | "bash" | "dash" | "zsh")
        && let Some(inner) = exec.split_once(" -c ").map(|x| x.1)
    {
        let inner = inner.trim().trim_matches(['\'', '"']);
        return program_key(inner);
    }
    base
}

fn lookup(running: &HashMap<String, (u32, u64)>, exec: &str) -> Option<(u32, u64)> {
    let k = program_key(exec);
    if k.is_empty() {
        return None;
    }
    // /proc/<pid>/comm keeps only 15 bytes of the name.
    running
        .get(&k)
        .or_else(|| running.get(&k.chars().take(15).collect::<String>()))
        .copied()
}

impl TaskApp {
    pub fn load_startup(&mut self) {
        self.spawn(startup::list, |app, list| {
            app.startup.list = list;
            app.startup.loaded = true;
        });
    }

    fn startup_result(&mut self, r: std::io::Result<()>, ok: String) {
        match r {
            Ok(()) => self.notify(ok, false),
            Err(e) => self.notify(format!("Startup: {e}"), true),
        }
        self.load_startup();
    }

    pub fn startup_ui(&mut self, ui: &mut Ui) {
        if !self.startup.loaded {
            self.startup.loaded = true;
            self.load_startup();
        }
        let th = t();
        let running = running_programs(&self.snap.procs);

        let mut reload = false;
        ui.horizontal(|ui| {
            let st = &mut self.startup;
            ui.add(
                egui::TextEdit::singleline(&mut st.filter)
                    .hint_text("🔍 Filter startup apps")
                    .desired_width(260.0),
            );
            ui.checkbox(&mut st.show_all, RichText::new("Show all").color(th.rainbow[5])).on_hover_text(
                "Also list entries for other desktops (KDE, XFCE…) and the ones systemd starts instead of this file",
            );
            if ui.button(RichText::new("⟳ Refresh").color(th.info)).clicked() {
                reload = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let b = egui::Button::new(RichText::new("➕ Add…").strong().color(theme::on_accent())).fill(th.tabs[4]);
                if ui.add(b).on_hover_text("Run a program when you log in").clicked() {
                    st.add = Some(AddForm::default());
                }
                if ui.button(RichText::new("📁 Open folder").color(th.tabs[3])).clicked() {
                    let dir = startup::user_dir();
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
                }
            });
        });
        if reload {
            self.load_startup();
        }
        ui.add_space(4.0);

        let q = self.startup.filter.to_lowercase();
        let show_all = self.startup.show_all;
        let rows: Vec<&StartupEntry> = self
            .startup
            .list
            .iter()
            .filter(|e| show_all || (e.applies_here && !e.systemd_managed))
            .filter(|e| {
                q.is_empty()
                    || e.name.to_lowercase().contains(&q)
                    || e.id.to_lowercase().contains(&q)
                    || e.exec.to_lowercase().contains(&q)
                    || e.comment.to_lowercase().contains(&q)
            })
            .collect();
        let visible = self
            .startup
            .list
            .iter()
            .filter(|e| e.applies_here && !e.systemd_managed);
        let (n, enabled) = visible.fold((0, 0), |(n, en), e| (n + 1, en + e.enabled as usize));

        let selected = self.startup.selected.clone();
        let mut clicked: Option<String> = None;
        let mut toggle: Option<(StartupEntry, bool)> = None;
        let mut reset: Option<StartupEntry> = None;
        let mut delete: Option<StartupEntry> = None;

        egui::Panel::bottom("startup_detail")
            .resizable(true)
            .default_size(150.0)
            .size_range(90.0..=400.0)
            .show(ui, |ui| {
                ui.set_min_height(ui.available_height());
                ui.add_space(6.0);
                let sel = selected.as_ref().and_then(|id| self.startup.list.iter().find(|e| &e.id == id));
                let Some(e) = sel else {
                    ui.label(
                        RichText::new(format!(
                            "{n} startup apps · {enabled} enabled · {} disabled — select one to change it",
                            n - enabled
                        ))
                        .weak(),
                    );
                    return;
                };
                ui.horizontal(|ui| {
                    let icon = e.icon.as_deref().and_then(|i| self.icons.resolve_name(i));
                    self.icons.show(ui, icon.as_deref(), theme::hash_color(&e.name), 28.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&e.name).strong().size(16.0).color(th.tabs[4]));
                        if !e.comment.is_empty() {
                            ui.label(RichText::new(&e.comment).color(th.weak));
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let btn = |label: &str, color| {
                            egui::Button::new(RichText::new(label).strong().color(theme::on_accent())).fill(color)
                        };
                        if e.source == Source::User && ui.add(btn("🗑 Delete", th.bad)).clicked() {
                            delete = Some(e.clone());
                        }
                        if e.source == Source::Overridden
                            && ui
                                .add(btn("↺ Reset", th.warn))
                                .on_hover_text("Remove your customised copy and use the system default")
                                .clicked()
                        {
                            reset = Some(e.clone());
                        }
                        if e.enabled {
                            if ui.add(btn("✖ Disable", th.weak)).clicked() {
                                toggle = Some((e.clone(), false));
                            }
                        } else if ui.add(btn("✔ Enable", th.ok)).clicked() {
                            toggle = Some((e.clone(), true));
                        }
                    });
                });
                ui.add_space(4.0);
                egui::Grid::new("startup_kv").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
                    let kv = |ui: &mut Ui, k: &str, v: String, color| {
                        ui.label(RichText::new(k).color(th.weak));
                        ui.add(egui::Label::new(RichText::new(v).color(color)).truncate());
                        ui.end_row();
                    };
                    kv(ui, "Command", exec_display(&e.exec), th.text);
                    let file = e.user_path.as_ref().or(e.system_path.as_ref());
                    kv(ui, "File", file.map(|p| p.display().to_string()).unwrap_or_default(), th.info);
                    kv(ui, "Desktops", e.desktops.clone(), th.rainbow[5]);
                    if let Some(d) = e.delay {
                        kv(ui, "Delay", format!("{d} s after login"), th.rainbow[3]);
                    }
                    if let Some(c) = &e.condition {
                        kv(ui, "Only when", c.clone(), th.rainbow[1]);
                    }
                });
                if e.systemd_managed {
                    ui.colored_label(
                        th.info,
                        "⚙ Started by a systemd user unit on this system: this file is not used, so enabling or disabling it has no effect.",
                    );
                } else if e.core {
                    ui.colored_label(
                        th.warn,
                        "⚠ Part of the desktop session: disabling it can break features such as passwords, accessibility or input methods.",
                    );
                } else if e.source != Source::User {
                    ui.label(
                        RichText::new("System entry: changes are saved as your own copy in ~/.config/autostart.")
                            .small()
                            .color(th.weak),
                    );
                }
            });

        let icons = &mut self.icons;
        egui::CentralPanel::no_frame().show(ui, |ui| {
            TableBuilder::new(ui)
                .id_salt("startup")
                .striped(true)
                .resizable(true)
                .sense(Sense::click())
                .cell_layout(Layout::left_to_right(Align::Center))
                .min_scrolled_height(0.0)
                .column(Column::initial(260.0).at_least(100.0).clip(true))
                .column(Column::initial(105.0).clip(true))
                .column(Column::initial(150.0).clip(true))
                .column(Column::initial(150.0).clip(true))
                .column(Column::remainder().clip(true))
                .header(24.0, |mut h| {
                    for title in ["Name", "Status", "Running now", "Source", "Command"] {
                        h.col(|ui| {
                            ui.label(RichText::new(title).small().weak());
                        });
                    }
                })
                .body(|body| {
                    body.rows(26.0, rows.len(), |mut row| {
                        let e = rows[row.index()];
                        row.set_selected(selected.as_deref() == Some(e.id.as_str()));
                        row.col(|ui| {
                            let icon = e.icon.as_deref().and_then(|i| icons.resolve_name(i));
                            icons.show(ui, icon.as_deref(), theme::hash_color(&e.name), 20.0);
                            let mut text = RichText::new(&e.name);
                            if !e.enabled {
                                text = text.color(th.weak);
                            }
                            ui.add(egui::Label::new(text).truncate())
                                .on_hover_text(if e.comment.is_empty() { &e.name } else { &e.comment });
                            if e.core {
                                ui.label(RichText::new("core").small().color(th.warn))
                                    .on_hover_text("Part of the desktop session");
                            } else if e.background {
                                ui.label(RichText::new("background").small().color(th.weak))
                                    .on_hover_text("Runs without a window");
                            }
                        });
                        row.col(|ui| {
                            if e.enabled {
                                theme::pill(ui, "✔ Enabled", th.ok);
                            } else {
                                theme::pill(ui, "✖ Disabled", th.bad);
                            }
                        });
                        row.col(|ui| match lookup(&running, &e.exec) {
                            Some((count, mem)) => {
                                let text = if count > 1 {
                                    format!("▶ {count}× · {}", fmt::bytes(mem))
                                } else {
                                    format!("▶ {}", fmt::bytes(mem))
                                };
                                ui.label(RichText::new(text).color(th.mem))
                                    .on_hover_text("Processes and private memory");
                            }
                            None => {
                                ui.label(RichText::new("—").color(th.weak));
                            }
                        });
                        row.col(|ui| {
                            let color = match e.source {
                                Source::User => th.tabs[1],
                                Source::System => th.tabs[0],
                                Source::Overridden => th.tabs[3],
                            };
                            ui.label(RichText::new(e.source.label()).color(color));
                            if !e.applies_here {
                                ui.label(RichText::new("· other desktop").small().color(th.weak))
                                    .on_hover_text(&e.desktops);
                            } else if e.systemd_managed {
                                ui.label(RichText::new("· systemd").small().color(th.weak));
                            }
                        });
                        row.col(|ui| {
                            ui.add(egui::Label::new(RichText::new(exec_display(&e.exec)).color(th.weak)).truncate());
                        });
                        if row.response().clicked() {
                            clicked = Some(e.id.clone());
                        }
                    });
                });
        });

        if let Some(id) = clicked {
            self.startup.selected = Some(id);
        }
        if let Some((e, on)) = toggle {
            let r = startup::set_enabled(&e, on).map(|_| ());
            self.startup_result(r, format!("{} {}", e.name, if on { "enabled" } else { "disabled" }));
        }
        if let Some(e) = reset {
            let r = startup::remove_user_file(&e);
            self.startup_result(r, format!("{} reset to the system default", e.name));
        }
        if let Some(e) = delete {
            self.startup.confirm_delete = Some(e);
        }
        self.startup_modals(ui.ctx());
    }

    fn startup_modals(&mut self, ctx: &egui::Context) {
        let th = t();
        if let Some(e) = self.startup.confirm_delete.clone() {
            let mut close = false;
            let mut confirmed = false;
            let m = egui::Modal::new(egui::Id::unique("startup_delete")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(
                    RichText::new(format!("🗑 Remove {} from startup?", e.name))
                        .strong()
                        .size(16.0),
                );
                ui.add_space(6.0);
                ui.label(RichText::new(format!("Deletes {}", e.user_path.as_ref().unwrap().display())).color(th.weak));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let b = egui::Button::new(RichText::new("Delete").strong().color(theme::on_accent())).fill(th.bad);
                    if ui.add(b).clicked() {
                        confirmed = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            });
            if confirmed {
                self.startup.confirm_delete = None;
                self.startup.selected = None;
                let r = startup::remove_user_file(&e);
                self.startup_result(r, format!("{} removed from startup", e.name));
            } else if close || m.should_close() {
                self.startup.confirm_delete = None;
            }
        }

        if self.startup.add.is_none() {
            return;
        }
        let index = self.icons.index.clone();
        let mut close = false;
        let mut submit = false;
        let form_icon = self.startup.add.as_ref().and_then(|f| f.icon.clone());
        let form_icon_uri = form_icon.as_deref().and_then(|i| self.icons.resolve_name(i));
        let m = egui::Modal::new(egui::Id::unique("startup_add")).show(ctx, |ui| {
            let f = self.startup.add.as_mut().unwrap();
            ui.set_width(520.0);
            ui.horizontal(|ui| {
                self.icons.show(ui, form_icon_uri.as_deref(), th.tabs[4], 26.0);
                ui.label(RichText::new("Add a startup app").strong().size(17.0).color(th.tabs[4]));
            });
            ui.add_space(6.0);
            egui::Grid::new("add_form")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut f.name).desired_width(400.0));
                    ui.end_row();
                    ui.label("Command");
                    ui.add(
                        egui::TextEdit::singleline(&mut f.command)
                            .hint_text("e.g. /usr/bin/syncthing --no-browser")
                            .desired_width(400.0),
                    );
                    ui.end_row();
                    ui.label("Comment");
                    ui.add(egui::TextEdit::singleline(&mut f.comment).desired_width(400.0));
                    ui.end_row();
                });
            ui.add_space(6.0);
            ui.label(RichText::new("…or pick an installed app").color(th.weak));
            ui.add(
                egui::TextEdit::singleline(&mut f.search)
                    .hint_text("🔍 Search apps")
                    .desired_width(f32::INFINITY),
            );
            let q = f.search.to_lowercase();
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .auto_shrink([false, true])
                .show(ui, |ui| match &index {
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Loading apps…");
                        });
                    }
                    Some(idx) => {
                        let mut apps: Vec<_> = idx
                            .entries
                            .iter()
                            .filter(|e| !e.no_display && !e.exec.is_empty())
                            .filter(|e| {
                                q.is_empty() || e.name.to_lowercase().contains(&q) || e.id.to_lowercase().contains(&q)
                            })
                            .collect();
                        apps.sort_by_key(|e| e.name.to_lowercase());
                        for e in apps.into_iter().take(200) {
                            let uri = e.icon.as_deref().and_then(|i| self.icons.resolve(idx, i));
                            let resp = ui
                                .horizontal(|ui| {
                                    self.icons.show(ui, uri.as_deref(), theme::hash_color(&e.name), 18.0);
                                    ui.add(egui::Label::new(&e.name).truncate().sense(Sense::click()))
                                })
                                .inner;
                            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                f.name = e.name.clone();
                                f.command = exec_display(&e.exec);
                                f.comment = e.comment.clone();
                                f.icon = e.icon.clone();
                            }
                        }
                    }
                });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let ok = !f.command.trim().is_empty();
                let b = egui::Button::new(RichText::new("➕ Add").strong().color(theme::on_accent())).fill(th.ok);
                if ui.add_enabled(ok, b).clicked() {
                    submit = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if submit {
            let f = self.startup.add.take().unwrap();
            let r = startup::add(&f.name, &f.command, &f.comment, f.icon.as_deref());
            match r {
                Ok(p) => {
                    self.startup.selected = p.file_stem().map(|s| s.to_string_lossy().into_owned());
                    self.startup_result(Ok(()), format!("Added {} to startup", p.display()));
                }
                Err(e) => self.startup_result(Err(e), String::new()),
            }
        } else if close || m.should_close() {
            self.startup.add = None;
        }
    }
}
