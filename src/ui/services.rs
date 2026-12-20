//! Services tab: systemd units with start/stop/restart/enable/disable.

use egui::{Align, Layout, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};

use crate::app::TaskApp;
use crate::sys::services::{self, Service};
use crate::ui::{t, theme};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum StateFilter {
    #[default]
    All,
    Running,
    Failed,
    Enabled,
    Disabled,
}

#[derive(Default)]
pub struct ServicesState {
    pub user: bool,
    pub list: Vec<Service>,
    pub loaded_for: Option<bool>,
    pub loading: bool,
    pub error: Option<String>,
    pub filter: String,
    pub state: StateFilter,
    pub selected: Option<String>,
    pub status: String,
    pub busy: Option<String>,
}

impl TaskApp {
    pub fn load_services(&mut self) {
        let user = self.services.user;
        self.services.loading = true;
        self.spawn(
            move || services::list(user),
            move |app, r| {
                let st = &mut app.services;
                if st.user != user {
                    return; // switched scope meanwhile; that reload will land too
                }
                st.loading = false;
                st.loaded_for = Some(user);
                match r {
                    Ok(list) => {
                        st.list = list;
                        st.error = None;
                    }
                    Err(e) => st.error = Some(e),
                }
            },
        );
        if let Some(unit) = self.services.selected.clone() {
            self.load_status(unit);
        }
    }

    fn load_status(&mut self, unit: String) {
        let user = self.services.user;
        self.spawn(
            {
                let unit = unit.clone();
                move || services::status(user, &unit)
            },
            move |app, text| {
                if app.services.selected.as_deref() == Some(unit.as_str()) {
                    app.services.status = text;
                }
            },
        );
    }

    fn control(&mut self, verb: &'static str, unit: String) {
        let user = self.services.user;
        self.services.busy = Some(format!("{verb} {unit}…"));
        self.spawn(
            {
                let unit = unit.clone();
                move || services::control(user, verb, &unit)
            },
            move |app, r| {
                app.services.busy = None;
                match r {
                    Ok(()) => app.notify(format!("systemctl {verb} {unit} — done"), false),
                    Err(e) => app.notify(format!("systemctl {verb} {unit}: {e}"), true),
                }
                app.load_services();
            },
        );
    }

    pub fn services_ui(&mut self, ui: &mut Ui) {
        if self.services.loaded_for != Some(self.services.user) && !self.services.loading {
            self.load_services();
        }

        let mut reload = false;
        ui.horizontal(|ui| {
            let st = &mut self.services;
            if ui
                .selectable_value(&mut st.user, false, RichText::new("🖥 System").color(t().tabs[0]))
                .changed()
            {
                reload = true;
            }
            if ui
                .selectable_value(&mut st.user, true, RichText::new("👤 User").color(t().tabs[1]))
                .changed()
            {
                reload = true;
            }
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut st.filter)
                    .hint_text("🔍 Filter services")
                    .desired_width(260.0),
            );
            egui::ComboBox::from_id_salt("svc_state")
                .selected_text(match st.state {
                    StateFilter::All => "All",
                    StateFilter::Running => "Running",
                    StateFilter::Failed => "Failed",
                    StateFilter::Enabled => "Enabled",
                    StateFilter::Disabled => "Disabled",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut st.state, StateFilter::All, "All");
                    ui.selectable_value(&mut st.state, StateFilter::Running, "Running");
                    ui.selectable_value(&mut st.state, StateFilter::Failed, "Failed");
                    ui.selectable_value(&mut st.state, StateFilter::Enabled, "Enabled");
                    ui.selectable_value(&mut st.state, StateFilter::Disabled, "Disabled");
                });
            if ui.button(RichText::new("⟳ Refresh").color(t().info)).clicked() {
                reload = true;
            }
            if st.loading {
                ui.spinner();
            }
            if let Some(b) = &st.busy {
                ui.spinner();
                ui.label(RichText::new(b).weak());
            }
        });
        if reload {
            self.services.selected = None;
            self.services.status.clear();
            self.load_services();
        }
        if let Some(e) = &self.services.error {
            ui.colored_label(t().bad, e);
        }
        ui.add_space(4.0);

        let q = self.services.filter.to_lowercase();
        let state = self.services.state;
        let rows: Vec<&Service> = self
            .services
            .list
            .iter()
            .filter(|s| q.is_empty() || s.unit.to_lowercase().contains(&q) || s.description.to_lowercase().contains(&q))
            .filter(|s| match state {
                StateFilter::All => true,
                StateFilter::Running => s.sub == "running",
                StateFilter::Failed => s.active == "failed",
                StateFilter::Enabled => s.file_state == "enabled",
                StateFilter::Disabled => s.file_state == "disabled",
            })
            .collect();
        let running = self.services.list.iter().filter(|s| s.sub == "running").count();
        let failed = self.services.list.iter().filter(|s| s.active == "failed").count();

        let mut clicked: Option<String> = None;
        let mut action: Option<(&'static str, String)> = None;
        let selected = self.services.selected.clone();

        // Bottom: status of the selected unit + actions.
        egui::Panel::bottom("svc_detail")
            .resizable(true)
            .default_size(230.0)
            .size_range(120.0..=600.0)
            .show(ui, |ui| {
                ui.set_min_height(ui.available_height());
                ui.add_space(4.0);
                match &selected {
                    None => {
                        ui.label(
                            RichText::new(format!(
                                "{} services · {running} running · {failed} failed — select one to see its status",
                                self.services.list.len()
                            ))
                            .weak(),
                        );
                    }
                    Some(unit) => {
                        let svc = self.services.list.iter().find(|s| &s.unit == unit);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("⚙ {unit}")).strong().color(t().tabs[2]));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let enabled = svc.is_some_and(|s| s.file_state == "enabled");
                                let active = svc.is_some_and(|s| s.active == "active" || s.active == "activating");
                                let idle = self.services.busy.is_none();
                                let th = t();
                                for (verb, label, show, color) in [
                                    ("disable", "✖ Disable", enabled, th.weak),
                                    ("enable", "✔ Enable", !enabled, th.info),
                                    ("restart", "⟳ Restart", true, th.warn),
                                    ("stop", "■ Stop", active, th.bad),
                                    ("start", "▶ Start", !active, th.ok),
                                ] {
                                    let b = egui::Button::new(RichText::new(label).strong().color(theme::on_accent()))
                                        .fill(color);
                                    if show && ui.add_enabled(idle, b).clicked() {
                                        action = Some((verb, unit.clone()));
                                    }
                                }
                            });
                        });
                        ui.separator();
                        egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(&self.services.status).monospace()).extend());
                        });
                    }
                }
            });

        egui::CentralPanel::no_frame().show(ui, |ui| {
            TableBuilder::new(ui)
                .id_salt("services")
                .striped(true)
                .resizable(true)
                .sense(Sense::click())
                .cell_layout(Layout::left_to_right(Align::Center))
                .min_scrolled_height(0.0)
                .column(Column::initial(280.0).at_least(80.0).clip(true))
                .column(Column::initial(120.0).clip(true))
                .column(Column::initial(90.0).clip(true))
                .column(Column::remainder().clip(true))
                .header(24.0, |mut h| {
                    for t in ["Unit", "State", "Startup", "Description"] {
                        h.col(|ui| {
                            ui.label(RichText::new(t).small().weak());
                        });
                    }
                })
                .body(|body| {
                    body.rows(22.0, rows.len(), |mut row| {
                        let s = rows[row.index()];
                        row.set_selected(selected.as_deref() == Some(s.unit.as_str()));
                        row.col(|ui| {
                            ui.add(egui::Label::new(s.unit.trim_end_matches(".service")).truncate())
                                .on_hover_text(format!("{}\nload: {}", s.unit, s.load));
                        });
                        row.col(|ui| {
                            let th = t();
                            let (icon, color) = match (s.active.as_str(), s.sub.as_str()) {
                                ("failed", _) => ("✖", th.bad),
                                (_, "running") => ("▶", th.ok),
                                ("activating" | "deactivating" | "reloading", _) => ("⟳", th.warn),
                                ("active", _) => ("✔", th.info),
                                _ => ("■", th.weak),
                            };
                            theme::pill(ui, format!("{icon} {}", s.sub), color)
                                .on_hover_text(format!("{} ({})", s.active, s.sub));
                        });
                        row.col(|ui| {
                            let th = t();
                            let color = match s.file_state.as_str() {
                                "enabled" | "enabled-runtime" => th.ok,
                                "disabled" => th.weak,
                                "masked" | "masked-runtime" | "bad" => th.bad,
                                "static" | "indirect" | "generated" | "alias" => th.rainbow[5],
                                _ => th.rainbow[6],
                            };
                            if !s.file_state.is_empty() {
                                ui.label(RichText::new(&s.file_state).color(color));
                            }
                        });
                        row.col(|ui| {
                            ui.add(egui::Label::new(RichText::new(&s.description).color(t().weak)).truncate());
                        });
                        if row.response().clicked() {
                            clicked = Some(s.unit.clone());
                        }
                    });
                });
        });

        if let Some(u) = clicked {
            self.services.selected = Some(u.clone());
            self.services.status = "Loading…".into();
            self.load_status(u);
        }
        if let Some((verb, unit)) = action {
            self.control(verb, unit);
        }
    }
}
