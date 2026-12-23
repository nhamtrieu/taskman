//! Colour themes and the small painting helpers that use them (gradients, pills, rainbow text).

use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, CornerRadius, FontId, Mesh, Painter, Rect, Response, Sense, Shadow, Stroke, Ui, pos2, vec2};

pub struct Theme {
    pub name: &'static str,
    pub dark: bool,
    /// Main area, top/bottom bars, cards & windows, chart background, chart grid.
    pub bg: Color32,
    pub bar: Color32,
    pub card: Color32,
    pub chart_bg: Color32,
    pub grid: Color32,
    pub text: Color32,
    pub weak: Color32,
    pub selection: Color32,
    pub cpu: Color32,
    pub mem: Color32,
    pub disk: Color32,
    pub disk_w: Color32,
    pub net: Color32,
    pub net_tx: Color32,
    pub gpu: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub bad: Color32,
    pub info: Color32,
    /// Processes, Performance, Services, File Systems.
    pub tabs: [Color32; 5],
    /// Low → high load.
    pub heat: [Color32; 3],
    pub rainbow: [Color32; 8],
}

const fn c(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub static THEMES: [Theme; 6] = [
    Theme {
        name: "Neon",
        dark: true,
        bg: c(0x13132b),
        bar: c(0x0b0b1d),
        card: c(0x1c1c3d),
        chart_bg: c(0x0d0d22),
        grid: c(0x2a2a58),
        text: c(0xecebff),
        weak: c(0x9a98d0),
        selection: c(0x7a1fa8),
        cpu: c(0x00e5ff),
        mem: c(0xc04bff),
        disk: c(0x39ff88),
        disk_w: c(0xd4ff4d),
        net: c(0xff9f1c),
        net_tx: c(0xffe14d),
        gpu: c(0xa66bff),
        ok: c(0x39ff88),
        warn: c(0xffd60a),
        bad: c(0xff3b6b),
        info: c(0x4d9fff),
        tabs: [c(0x00e5ff), c(0xff2bd6), c(0x39ff88), c(0xff9f1c), c(0xa66bff)],
        heat: [c(0x39ff88), c(0xffd60a), c(0xff3b6b)],
        rainbow: [
            c(0xff3b6b),
            c(0xff9f1c),
            c(0xffe14d),
            c(0x39ff88),
            c(0x00e5ff),
            c(0x4d7cff),
            c(0xc04bff),
            c(0xff2bd6),
        ],
    },
    Theme {
        name: "Sunset",
        dark: true,
        bg: c(0x22101f),
        bar: c(0x170a16),
        card: c(0x2f1630),
        chart_bg: c(0x1b0c1a),
        grid: c(0x4d2346),
        text: c(0xffeef2),
        weak: c(0xd19ab6),
        selection: c(0x9c2a5a),
        cpu: c(0xff5e7e),
        mem: c(0xffa94d),
        disk: c(0xffe066),
        disk_w: c(0xfff3a8),
        net: c(0xd36bff),
        net_tx: c(0xff9ee6),
        gpu: c(0x8f7bff),
        ok: c(0x7bf1a8),
        warn: c(0xffd166),
        bad: c(0xff4d6d),
        info: c(0x8fa8ff),
        tabs: [c(0xff5e7e), c(0xffa94d), c(0xffe066), c(0xd36bff), c(0x5ad1ff)],
        heat: [c(0xffe066), c(0xff8c42), c(0xff2e63)],
        rainbow: [
            c(0xff2e63),
            c(0xff5e7e),
            c(0xff8c42),
            c(0xffa94d),
            c(0xffe066),
            c(0xff9ee6),
            c(0xd36bff),
            c(0x9d7bff),
        ],
    },
    Theme {
        name: "Aurora",
        dark: true,
        bg: c(0x0b1d22),
        bar: c(0x061317),
        card: c(0x10292f),
        chart_bg: c(0x08171b),
        grid: c(0x1d4148),
        text: c(0xe6fffa),
        weak: c(0x86c5c0),
        selection: c(0x0f6e73),
        cpu: c(0x2ef2c3),
        mem: c(0x5ab8ff),
        disk: c(0xb5f25a),
        disk_w: c(0xeaff9e),
        net: c(0xff4fa3),
        net_tx: c(0xffc94f),
        gpu: c(0xc77dff),
        ok: c(0x2ef2c3),
        warn: c(0xffc94f),
        bad: c(0xff4f6e),
        info: c(0x5ab8ff),
        tabs: [c(0x2ef2c3), c(0x5ab8ff), c(0xb5f25a), c(0xff4fa3), c(0xc77dff)],
        heat: [c(0x2ef2c3), c(0xffc94f), c(0xff4f6e)],
        rainbow: [
            c(0x2ef2c3),
            c(0x5ab8ff),
            c(0x8c7bff),
            c(0xff4fa3),
            c(0xff8f5a),
            c(0xffc94f),
            c(0xb5f25a),
            c(0x5af27e),
        ],
    },
    Theme {
        name: "Dracula",
        dark: true,
        bg: c(0x282a36),
        bar: c(0x21222c),
        card: c(0x343746),
        chart_bg: c(0x191a21),
        grid: c(0x44475a),
        text: c(0xf8f8f2),
        weak: c(0x6272a4),
        selection: c(0x44475a),
        cpu: c(0x8be9fd),
        mem: c(0xbd93f9),
        disk: c(0x50fa7b),
        disk_w: c(0xf1fa8c),
        net: c(0xffb86c),
        net_tx: c(0xff79c6),
        gpu: c(0xff79c6),
        ok: c(0x50fa7b),
        warn: c(0xf1fa8c),
        bad: c(0xff5555),
        info: c(0x8be9fd),
        tabs: [c(0xbd93f9), c(0xff79c6), c(0x50fa7b), c(0xffb86c), c(0x8be9fd)],
        heat: [c(0x50fa7b), c(0xf1fa8c), c(0xff5555)],
        rainbow: [
            c(0xff5555),
            c(0xffb86c),
            c(0xf1fa8c),
            c(0x50fa7b),
            c(0x8be9fd),
            c(0x6272a4),
            c(0xbd93f9),
            c(0xff79c6),
        ],
    },
    Theme {
        name: "Candy (light)",
        dark: false,
        bg: c(0xfff6fb),
        bar: c(0xffe4f2),
        card: c(0xffffff),
        chart_bg: c(0xffffff),
        grid: c(0xf3cfe3),
        text: c(0x2d1b3d),
        weak: c(0x8a6d9e),
        selection: c(0xffb3dc),
        cpu: c(0x0091ff),
        mem: c(0xb026ff),
        disk: c(0x00b86b),
        disk_w: c(0x7ccf00),
        net: c(0xff6a00),
        net_tx: c(0xffb300),
        gpu: c(0x8a3ffc),
        ok: c(0x00a85a),
        warn: c(0xe69500),
        bad: c(0xff1f5a),
        info: c(0x0091ff),
        tabs: [c(0x0091ff), c(0xff2d95), c(0x00b86b), c(0xff6a00), c(0x8a3ffc)],
        heat: [c(0x00c46a), c(0xffb300), c(0xff1f5a)],
        rainbow: [
            c(0xff1f5a),
            c(0xff6a00),
            c(0xe6a800),
            c(0x00b86b),
            c(0x00a3c4),
            c(0x0062ff),
            c(0xb026ff),
            c(0xff2d95),
        ],
    },
    Theme {
        name: "Classic",
        dark: true,
        bg: c(0x1b1b1b),
        bar: c(0x232323),
        card: c(0x262626),
        chart_bg: c(0x161616),
        grid: c(0x333333),
        text: c(0xdcdcdc),
        weak: c(0x8c8c8c),
        selection: c(0x264f78),
        cpu: c(0x4ca3de),
        mem: c(0xb26edc),
        disk: c(0x6ebe4b),
        disk_w: c(0xb4e68c),
        net: c(0xe0913a),
        net_tx: c(0xf0c878),
        gpu: c(0x76b900),
        ok: c(0x64c878),
        warn: c(0xf0b43c),
        bad: c(0xe85a5a),
        info: c(0x4ca3de),
        tabs: [c(0x4ca3de); 5],
        heat: [c(0xc8821e), c(0xc8821e), c(0xe85a5a)],
        rainbow: [c(0x9a9a9a); 8],
    },
];

static CURRENT: AtomicUsize = AtomicUsize::new(0);

pub fn t() -> &'static Theme {
    &THEMES[CURRENT.load(Ordering::Relaxed).min(THEMES.len() - 1)]
}

pub fn current_index() -> usize {
    CURRENT.load(Ordering::Relaxed)
}

pub fn set(ctx: &egui::Context, idx: usize) {
    CURRENT.store(idx.min(THEMES.len() - 1), Ordering::Relaxed);
    apply(ctx);
}

pub fn index_by_name(name: &str) -> Option<usize> {
    THEMES.iter().position(|t| t.name == name)
}

pub fn apply(ctx: &egui::Context) {
    let th = t();
    let mut v = if th.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    v.panel_fill = th.bg;
    v.window_fill = th.card;
    v.extreme_bg_color = th.chart_bg;
    v.faint_bg_color = mix(th.bg, th.text, 0.035);
    v.code.bg_color = th.card;
    v.override_text_color = None;
    v.weak_text_color = Some(th.weak);
    v.hyperlink_color = th.info;
    v.warn_fg_color = th.warn;
    v.error_fg_color = th.bad;
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);
    v.window_stroke = Stroke::new(1.0, th.tabs[1].gamma_multiply(0.6));
    v.window_shadow = Shadow {
        offset: [0, 8],
        blur: 28,
        spread: 0,
        color: th.tabs[1].gamma_multiply(0.18),
    };
    v.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: th.tabs[0].gamma_multiply(0.15),
    };
    v.selection.bg_fill = th.selection;
    v.selection.stroke = Stroke::new(1.0, th.text);

    let r = CornerRadius::same(7);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = th.bg;
    w.noninteractive.weak_bg_fill = th.bg;
    w.noninteractive.fg_stroke = Stroke::new(1.0, th.text);
    w.noninteractive.bg_stroke = Stroke::new(1.0, mix(th.bg, th.text, 0.12));
    w.inactive.bg_fill = mix(th.card, th.text, 0.06);
    w.inactive.weak_bg_fill = mix(th.card, th.text, 0.06);
    w.inactive.fg_stroke = Stroke::new(1.0, th.text);
    w.inactive.bg_stroke = Stroke::new(1.0, mix(th.card, th.tabs[0], 0.25));
    w.hovered.bg_fill = mix(th.card, th.tabs[0], 0.28);
    w.hovered.weak_bg_fill = mix(th.card, th.tabs[0], 0.28);
    w.hovered.bg_stroke = Stroke::new(1.0, th.tabs[0]);
    w.hovered.fg_stroke = Stroke::new(1.5, th.text);
    w.active.bg_fill = mix(th.card, th.tabs[1], 0.45);
    w.active.weak_bg_fill = mix(th.card, th.tabs[1], 0.45);
    w.active.bg_stroke = Stroke::new(1.0, th.tabs[1]);
    w.open.bg_fill = mix(th.card, th.tabs[1], 0.3);
    w.open.weak_bg_fill = mix(th.card, th.tabs[1], 0.3);
    for wv in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        wv.corner_radius = r;
    }

    let theme = if th.dark { egui::Theme::Dark } else { egui::Theme::Light };
    ctx.set_visuals_of(theme, v);
    ctx.set_theme(theme);
}

// ---------------------------------------------------------------------------
// Colour helpers
// ---------------------------------------------------------------------------

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// Colour on the theme's low → mid → high scale.
pub fn heat(t: f32) -> Color32 {
    let h = &self::t().heat;
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        mix(h[0], h[1], t * 2.0)
    } else {
        mix(h[1], h[2], (t - 0.5) * 2.0)
    }
}

/// A stable rainbow colour for a string (process names, users…).
pub fn hash_color(s: &str) -> Color32 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    let r = &t().rainbow;
    r[(h.finish() % r.len() as u64) as usize]
}

/// Text coloured letter by letter through the rainbow.
pub fn rainbow_text(text: &str, size: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let r = &t().rainbow;
    for (i, ch) in text.chars().enumerate() {
        let color = r[i % r.len()];
        job.append(
            &ch.to_string(),
            0.0,
            TextFormat {
                font_id: FontId::proportional(size),
                color,
                ..Default::default()
            },
        );
    }
    job
}

// ---------------------------------------------------------------------------
// Painting helpers
// ---------------------------------------------------------------------------

/// Rectangle filled with a left → right gradient.
pub fn hgrad(painter: &Painter, rect: Rect, left: Color32, right: Color32) {
    let mut m = Mesh::default();
    m.colored_vertex(rect.left_top(), left);
    m.colored_vertex(rect.right_top(), right);
    m.colored_vertex(rect.right_bottom(), right);
    m.colored_vertex(rect.left_bottom(), left);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    painter.add(m);
}

/// Rectangle filled with a top → bottom gradient.
pub fn vgrad(painter: &Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut m = Mesh::default();
    m.colored_vertex(rect.left_top(), top);
    m.colored_vertex(rect.right_top(), top);
    m.colored_vertex(rect.right_bottom(), bottom);
    m.colored_vertex(rect.left_bottom(), bottom);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    painter.add(m);
}

/// Thin multi-colour stripe (rainbow accent line).
pub fn rainbow_stripe(painter: &Painter, rect: Rect) {
    let r = &t().rainbow;
    let n = r.len();
    let w = rect.width() / (n - 1) as f32;
    for i in 0..n - 1 {
        let seg = Rect::from_min_size(
            pos2(rect.left() + i as f32 * w, rect.top()),
            vec2(w + 0.5, rect.height()),
        );
        hgrad(painter, seg, r[i], r[i + 1]);
    }
}

/// Bar inside a table cell: a track plus a gradient fill proportional to `frac`.
pub fn cell_bar(ui: &Ui, frac: f32, color: Color32) {
    let rect = ui.max_rect().shrink2(vec2(2.0, 3.0));
    let p = ui.painter();
    let th = t();
    p.rect_filled(rect, 4.0, color.gamma_multiply(if th.dark { 0.10 } else { 0.08 }));
    let frac = frac.clamp(0.0, 1.0);
    if frac > 0.0 {
        let w = (rect.width() * frac).max(3.0);
        let fill = Rect::from_min_size(rect.min, vec2(w, rect.height()));
        hgrad(
            p,
            fill,
            color.gamma_multiply(0.25),
            color.gamma_multiply(if th.dark { 0.75 } else { 0.6 }),
        );
    }
}

/// Small filled circle (the bundled fonts have no U+25CF).
pub fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(10.0, 14.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
    if t().dark {
        ui.painter()
            .circle_filled(rect.center(), 6.0, color.gamma_multiply(0.18));
    }
}

/// Rounded coloured badge with text.
pub fn pill(ui: &mut Ui, text: impl Into<String>, color: Color32) -> Response {
    let th = t();
    let text = text.into();
    let galley = ui.painter().layout_no_wrap(
        text,
        FontId::proportional(12.5),
        if th.dark {
            color
        } else {
            mix(color, Color32::BLACK, 0.25)
        },
    );
    let size = galley.size() + vec2(14.0, 4.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(
        rect,
        size.y / 2.0,
        color.gamma_multiply(if th.dark { 0.18 } else { 0.14 }),
    );
    p.rect_stroke(
        rect,
        size.y / 2.0,
        Stroke::new(1.0, color.gamma_multiply(0.7)),
        egui::StrokeKind::Inside,
    );
    p.galley(rect.center() - galley.size() / 2.0, galley, color);
    resp
}

/// Text in a colour readable on a strong accent fill.
pub fn on_accent() -> Color32 {
    if t().dark {
        Color32::from_rgb(12, 10, 28)
    } else {
        Color32::WHITE
    }
}
