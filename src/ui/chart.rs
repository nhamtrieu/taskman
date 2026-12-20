//! Scrolling history charts drawn with the egui painter.

use std::collections::VecDeque;

use egui::{Color32, Mesh, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2};

pub const HISTORY: usize = 120;

#[derive(Default, Clone)]
pub struct Series(pub VecDeque<f32>);

impl Series {
    pub fn push(&mut self, v: f32) {
        if self.0.len() >= HISTORY {
            self.0.pop_front();
        }
        self.0.push_back(v);
    }

    pub fn last(&self) -> f32 {
        self.0.back().copied().unwrap_or(0.0)
    }

    pub fn max(&self) -> f32 {
        self.0.iter().copied().fold(0.0, f32::max)
    }
}

pub struct Line<'a> {
    pub data: &'a Series,
    pub color: Color32,
    pub fill: bool,
}

impl<'a> Line<'a> {
    pub fn filled(data: &'a Series, color: Color32) -> Self {
        Line {
            data,
            color,
            fill: true,
        }
    }
    pub fn plain(data: &'a Series, color: Color32) -> Self {
        Line {
            data,
            color,
            fill: false,
        }
    }
}

/// Smallest 1/2/5 × 10ⁿ at or above `v`, never below `floor`.
pub fn nice_max(v: f32, floor: f32) -> f32 {
    let v = v.max(floor);
    let mag = 10f32.powf(v.log10().floor());
    for m in [1.0, 2.0, 5.0, 10.0] {
        if m * mag >= v {
            return m * mag;
        }
    }
    10.0 * mag
}

/// `nice_max` in binary units, so a byte-rate axis tops out at e.g. 2 MiB/s rather than 1.9.
pub fn nice_max_bytes(v: f32, floor: f32) -> f32 {
    let v = v.max(floor);
    let mut unit = 1.0f32;
    while v / unit >= 1000.0 {
        unit *= 1024.0;
    }
    nice_max(v / unit, 1.0) * unit
}

pub struct ChartOpts<'a> {
    pub max: f32,
    pub grid: bool,
    pub top_right: Option<&'a str>,
    pub top_left: Option<&'a str>,
    pub bottom_left: Option<&'a str>,
    pub border: Color32,
}

pub fn chart(ui: &mut Ui, size: Vec2, lines: &[Line], o: &ChartOpts) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter_at(rect.expand(1.0));
    let th = crate::ui::t();
    // Background: theme colour with a faint wash of the accent towards the bottom.
    painter.rect_filled(rect, 8.0, th.chart_bg);
    crate::ui::theme::vgrad(
        &painter,
        rect.shrink(1.0),
        Color32::TRANSPARENT,
        o.border.gamma_multiply(0.07),
    );

    if o.grid {
        let grid = crate::ui::theme::mix(th.grid, o.border, 0.15);
        let (cols, rows) = (12, 10);
        for i in 1..rows {
            let y = rect.top() + rect.height() * i as f32 / rows as f32;
            painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0, grid));
        }
        for i in 1..cols {
            let x = rect.left() + rect.width() * i as f32 / cols as f32;
            painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0, grid));
        }
    }

    paint_lines(&painter, rect, lines, o.max, 2.0, 0.6);

    painter.rect_stroke(
        rect,
        8.0,
        Stroke::new(1.5, o.border.gamma_multiply(0.85)),
        StrokeKind::Inside,
    );

    let font = egui::FontId::proportional(11.5);
    let tc = crate::ui::theme::mix(th.weak, o.border, 0.35);
    let pad = 4.0;
    if let Some(t) = o.top_right {
        painter.text(
            rect.right_top() + Vec2::new(-pad, pad),
            egui::Align2::RIGHT_TOP,
            t,
            font.clone(),
            tc,
        );
    }
    if let Some(t) = o.top_left {
        painter.text(
            rect.left_top() + Vec2::new(pad, pad),
            egui::Align2::LEFT_TOP,
            t,
            font.clone(),
            tc,
        );
    }
    if let Some(t) = o.bottom_left {
        painter.text(
            rect.left_bottom() + Vec2::new(pad, -pad),
            egui::Align2::LEFT_BOTTOM,
            t,
            font,
            tc,
        );
    }
    resp
}

/// Tiny chart for sidebar entries.
pub fn sparkline(ui: &Ui, rect: Rect, lines: &[Line], max: f32, border: Color32) {
    let painter = ui.painter_at(rect.expand(1.0));
    painter.rect_filled(rect, 5.0, crate::ui::t().chart_bg);
    paint_lines(&painter, rect, lines, max, 1.5, 0.7);
    painter.rect_stroke(rect, 5.0, Stroke::new(1.2, border), StrokeKind::Inside);
}

/// Plot every series right-aligned in `rect` (newest sample at the right edge).
fn paint_lines(painter: &egui::Painter, rect: Rect, lines: &[Line], max: f32, width: f32, fill_alpha: f32) {
    let max = max.max(f32::EPSILON);
    let step = rect.width() / (HISTORY - 1) as f32;
    for line in lines {
        let data = &line.data.0;
        if data.len() < 2 {
            continue;
        }
        let n = data.len();
        let pts: Vec<Pos2> = data
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let x = rect.right() - (n - 1 - i) as f32 * step;
                let y = rect.bottom() - (v / max).clamp(0.0, 1.0) * rect.height();
                pos2(x, y)
            })
            .collect();
        if line.fill {
            // One trapezoid per segment (each convex). Opacity fades with depth below the top
            // of the chart, so peaks glow and the base stays dark.
            let shade = |y: f32| {
                let h = ((rect.bottom() - y) / rect.height()).clamp(0.0, 1.0);
                line.color.gamma_multiply(0.04 + fill_alpha * h)
            };
            let base_c = line.color.gamma_multiply(0.03);
            let mut mesh = Mesh::default();
            for w in pts.windows(2) {
                let base = mesh.vertices.len() as u32;
                mesh.colored_vertex(pos2(w[0].x, rect.bottom()), base_c);
                mesh.colored_vertex(w[0], shade(w[0].y));
                mesh.colored_vertex(w[1], shade(w[1].y));
                mesh.colored_vertex(pos2(w[1].x, rect.bottom()), base_c);
                mesh.add_triangle(base, base + 1, base + 2);
                mesh.add_triangle(base, base + 2, base + 3);
            }
            painter.add(Shape::mesh(mesh));
        }
        // Neon glow: wide faint strokes under the crisp line.
        if crate::ui::t().dark {
            painter.add(Shape::line(
                pts.clone(),
                Stroke::new(width * 4.0, line.color.gamma_multiply(0.08)),
            ));
            painter.add(Shape::line(
                pts.clone(),
                Stroke::new(width * 2.2, line.color.gamma_multiply(0.22)),
            ));
        }
        painter.add(Shape::line(pts, Stroke::new(width, line.color)));
    }
}

#[cfg(test)]
mod tests {
    use super::nice_max;

    #[test]
    fn nice() {
        assert_eq!(nice_max(0.0, 1.0), 1.0);
        assert_eq!(nice_max(3.0, 1.0), 5.0);
        assert_eq!(nice_max(1200.0, 1.0), 2000.0);
        assert_eq!(nice_max(5000.0, 1.0), 5000.0);
        assert_eq!(super::nice_max_bytes(1.5 * 1048576.0, 1.0), 2.0 * 1048576.0);
    }
}
