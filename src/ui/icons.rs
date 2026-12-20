//! App icons next to processes and startup entries.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use egui::{Color32, Rect, Sense, Ui, Vec2};

use crate::apps::AppIndex;
use crate::sys::ProcInfo;

#[derive(Clone, Debug)]
pub struct AppMatch {
    /// Friendly name from the desktop file ("Google Chrome").
    pub name: String,
    pub icon: Option<String>,
}

#[derive(Default)]
pub struct Icons {
    pub index: Option<Arc<AppIndex>>,
    pub loading: bool,
    by_proc: HashMap<(String, String, Option<String>), Option<AppMatch>>,
    by_icon: HashMap<String, Option<String>>,
    broken: HashSet<String>,
}

/// Icons for programs that have no desktop file of their own.
const FALLBACKS: &[(&str, &str)] = &[
    ("bash", "utilities-terminal"),
    ("zsh", "utilities-terminal"),
    ("fish", "utilities-terminal"),
    ("sh", "utilities-terminal"),
    ("dash", "utilities-terminal"),
    ("tmux", "utilities-terminal"),
    ("ssh", "utilities-terminal"),
    ("sshd", "utilities-terminal"),
    ("Xorg", "video-display"),
    ("Xwayland", "video-display"),
    ("gnome-shell", "org.gnome.Settings"),
    ("pipewire", "audio-card"),
    ("pipewire-pulse", "audio-card"),
    ("wireplumber", "audio-card"),
    ("pulseaudio", "audio-card"),
    ("NetworkManager", "network-wired"),
    ("docker", "docker"),
    ("dockerd", "docker"),
    ("containerd", "docker"),
    ("python3", "python"),
    ("python", "python"),
    ("java", "java"),
    ("node", "nodejs"),
    ("cupsd", "printer"),
    ("bluetoothd", "bluetooth"),
    ("systemd", "applications-system"),
];

impl Icons {
    /// App and icon for a process; looked up once per (name, exe, scope).
    pub fn for_proc(&mut self, p: &ProcInfo) -> Option<&AppMatch> {
        let index = self.index.clone()?;
        let key = (p.name.clone(), p.exe.clone(), p.app_scope.clone());
        if !self.by_proc.contains_key(&key) {
            let m = match index.match_process(&p.name, &p.exe, &p.cmdline, p.app_scope.as_deref()) {
                Some(e) => {
                    let icon = e.icon.as_deref().and_then(|i| self.resolve(&index, i));
                    Some(AppMatch {
                        name: e.name.clone(),
                        icon,
                    })
                }
                None if p.kernel_thread => None,
                None => {
                    let icon = FALLBACKS
                        .iter()
                        .find(|f| f.0 == p.name)
                        .and_then(|f| self.resolve(&index, f.1))
                        .or_else(|| self.resolve(&index, &p.name));
                    icon.map(|icon| AppMatch {
                        name: String::new(),
                        icon: Some(icon),
                    })
                }
            };
            self.by_proc.insert(key.clone(), m);
        }
        self.by_proc[&key].as_ref()
    }

    /// `file://` URI of an `Icon=` value, cached.
    pub fn resolve(&mut self, index: &AppIndex, icon: &str) -> Option<String> {
        if let Some(v) = self.by_icon.get(icon) {
            return v.clone();
        }
        let uri = index.icon_path(icon).map(|p| file_uri(&p));
        self.by_icon.insert(icon.to_string(), uri.clone());
        uri
    }

    pub fn resolve_name(&mut self, icon: &str) -> Option<String> {
        let index = self.index.clone()?;
        self.resolve(&index, icon)
    }

    /// Draw an icon, or the coloured dot when there is none (or it fails to load).
    pub fn show(&mut self, ui: &mut Ui, uri: Option<&str>, fallback: Color32, size: f32) {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
        if let Some(uri) = uri.filter(|u| !self.broken.contains(*u)) {
            let img = egui::Image::new(uri.to_string());
            // Ask for 2x so SVGs rasterise crisply on HiDPI.
            match img.load_for_size(ui.ctx(), Vec2::splat(size * 2.0)) {
                Ok(egui::load::TexturePoll::Ready { texture }) => {
                    let fit = fit_rect(rect, texture.size);
                    ui.painter().image(
                        texture.id,
                        fit,
                        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    return;
                }
                Ok(egui::load::TexturePoll::Pending { .. }) => {}
                Err(_) => {
                    self.broken.insert(uri.to_string());
                }
            }
        }
        let r = size * 0.22;
        ui.painter().circle_filled(rect.center(), r, fallback);
    }
}

fn fit_rect(rect: Rect, tex: Vec2) -> Rect {
    if tex.x <= 0.0 || tex.y <= 0.0 {
        return rect;
    }
    let scale = (rect.width() / tex.x).min(rect.height() / tex.y);
    Rect::from_center_size(rect.center(), tex * scale)
}

fn file_uri(p: &Path) -> String {
    format!("file://{}", p.display())
}
