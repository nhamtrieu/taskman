//! Dev-only hooks (`--features dev`) to check the UI without a screenshot tool.
//!
//! - `TASKMAN_SHOT=out.png` saves a screenshot and exits once `TASKMAN_SHOT_AFTER` samples
//!   (default 5) arrived and input frame `TASKMAN_SHOT_FRAME` (default 0) passed.
//! - `TASKMAN_CLICKS=frame:button:x,y;…` clicks at a point (`l`, `r`, `m`; `sl`/`cl` add
//!   Shift/Ctrl; pressed on that input frame, released on the next). `frame:t:text` types
//!   text, `frame:k:Delete` presses a key.

use std::sync::atomic::{AtomicU64, Ordering};

static INPUT_FRAME: AtomicU64 = AtomicU64::new(0);

pub fn raw_input(ctx: &egui::Context, raw: &mut egui::RawInput) {
    let Ok(spec) = std::env::var("TASKMAN_CLICKS") else {
        if std::env::var_os("TASKMAN_SHOT").is_some() {
            INPUT_FRAME.fetch_add(1, Ordering::Relaxed);
        }
        return;
    };
    let now = INPUT_FRAME.fetch_add(1, Ordering::Relaxed) + 1;
    if now == 1 {
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(1280.0, 820.0)));
    }
    raw.events.retain(|e| {
        !matches!(
            e,
            egui::Event::PointerMoved(_)
                | egui::Event::PointerButton { .. }
                | egui::Event::PointerGone
                | egui::Event::MouseMoved(_)
        )
    });
    for click in spec.split(';') {
        let mut parts = click.trim().splitn(3, ':');
        let (Some(frame), Some(button), Some(at)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let Ok(frame) = frame.parse::<u64>() else {
            continue;
        };
        if button == "t" {
            if now == frame {
                raw.events.push(egui::Event::Text(at.to_string()));
            }
            continue;
        }
        if button == "k" {
            if let Some(key) = egui::Key::from_name(at)
                && (now == frame || now == frame + 1)
            {
                raw.events.push(egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: now == frame,
                    repeat: false,
                    modifiers: Default::default(),
                });
            }
            continue;
        }
        let (modifiers, button) = match button.split_at(button.len().saturating_sub(1)) {
            ("s", b) => (egui::Modifiers::SHIFT, b),
            ("c", b) => (egui::Modifiers::COMMAND, b),
            (_, b) => (egui::Modifiers::NONE, b),
        };
        let Some((x, y)) = at
            .split_once(',')
            .and_then(|(x, y)| Some((x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?)))
        else {
            continue;
        };
        let button = match button {
            "r" => egui::PointerButton::Secondary,
            "m" => egui::PointerButton::Middle,
            _ => egui::PointerButton::Primary,
        };
        let pos = egui::pos2(x, y);
        let pressed = match now {
            n if n == frame => true,
            n if n == frame + 1 => false,
            _ => continue,
        };
        if pressed {
            raw.events.push(egui::Event::PointerMoved(pos));
        }
        raw.events.push(egui::Event::ModifiersChanged(modifiers));
        raw.events.push(egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        });
    }
}

pub fn maybe_screenshot(ctx: &egui::Context, samples: u64) {
    let Some(path) = std::env::var_os("TASKMAN_SHOT") else {
        return;
    };
    let after: u64 = std::env::var("TASKMAN_SHOT_AFTER")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5);
    let frame: u64 = std::env::var("TASKMAN_SHOT_FRAME")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    ctx.request_repaint();
    static TAKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if samples < after || INPUT_FRAME.load(Ordering::Relaxed) < frame || TAKEN.swap(true, Ordering::Relaxed) {
        return;
    }
    ctx.request_screenshot(move |img| {
        let [w, h] = img.resolution();
        let bytes: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
        if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
            let _ = buf.save(&path);
        }
        std::process::exit(0);
    });
}
