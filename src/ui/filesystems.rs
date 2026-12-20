//! File Systems tab: mounted block-device file systems with usage.

use egui::{Align, Layout, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};

use crate::app::TaskApp;
use crate::ui::{fmt, t, theme};

impl TaskApp {
    pub fn filesystems_ui(&mut self, ui: &mut Ui) {
        let fss = self.snap.filesystems.clone();
        let mut open: Option<String> = None;
        ui.label(
            RichText::new("💡 Double-click a row to open it in the file manager")
                .small()
                .color(t().warn),
        );
        ui.add_space(4.0);
        TableBuilder::new(ui)
            .id_salt("filesystems")
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::initial(170.0).clip(true))
            .column(Column::initial(220.0).clip(true))
            .column(Column::initial(70.0))
            .column(Column::initial(90.0))
            .column(Column::initial(90.0))
            .column(Column::initial(90.0))
            .column(Column::remainder().at_least(140.0))
            .header(24.0, |mut h| {
                for t in ["Device", "Mounted on", "Type", "Size", "Used", "Available", "Usage"] {
                    h.col(|ui| {
                        ui.label(RichText::new(t).small().color(crate::ui::t().weak));
                    });
                }
            })
            .body(|body| {
                body.rows(30.0, fss.len(), |mut row| {
                    let th = t();
                    let f = &fss[row.index()];
                    let frac = f.used as f32 / (f.used + f.avail).max(1) as f32;
                    row.col(|ui| {
                        theme::dot(ui, theme::hash_color(&f.device));
                        ui.label(RichText::new(&f.device).color(th.weak));
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(format!("📁 {}", f.mount)).strong().color(th.tabs[3]));
                    });
                    row.col(|ui| {
                        theme::pill(ui, &f.fstype, theme::hash_color(&f.fstype));
                    });
                    for (v, color) in [(f.total, th.info), (f.used, theme::heat(frac)), (f.avail, th.ok)] {
                        row.col(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(fmt::bytes(v)).color(color));
                            });
                        });
                    }
                    row.col(|ui| {
                        // Track + gradient fill that warms up from green to red as the disk fills.
                        let rect = ui.max_rect().shrink2(egui::vec2(4.0, 6.0));
                        let p = ui.painter();
                        p.rect_filled(rect, 8.0, th.chart_bg);
                        let fill = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width() * frac, rect.height()));
                        theme::hgrad(
                            p,
                            fill.shrink2(egui::vec2(0.0, 1.0)),
                            theme::heat(0.0),
                            theme::heat(frac),
                        );
                        p.rect_stroke(
                            rect,
                            8.0,
                            egui::Stroke::new(1.0, theme::heat(frac).gamma_multiply(0.7)),
                            egui::StrokeKind::Inside,
                        );
                        p.text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            format!("{:.0}%", frac * 100.0),
                            egui::FontId::proportional(13.0),
                            if th.dark { egui::Color32::WHITE } else { th.text },
                        );
                    });
                    if row.response().double_clicked() {
                        open = Some(f.mount.clone());
                    }
                });
            });
        if let Some(m) = open
            && let Err(e) = std::process::Command::new("xdg-open").arg(&m).spawn()
        {
            self.notify(format!("xdg-open failed: {e}"), true);
        }
    }
}
