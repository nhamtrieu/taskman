//! View settings kept between runs in `~/.config/taskman/settings` (plain `key=value` lines).

use std::path::PathBuf;
use std::time::Duration;

use crate::app::{INTERVALS, Tab, TaskApp};
use crate::sys::Cmd;

fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("taskman").join("settings"))
}

fn tab_name(t: Tab) -> &'static str {
    match t {
        Tab::Processes => "processes",
        Tab::Performance => "performance",
        Tab::Services => "services",
        Tab::FileSystems => "filesystems",
        Tab::Startup => "startup",
    }
}

impl TaskApp {
    pub fn settings_text(&self) -> String {
        let mut out = vec![
            ("tab".to_string(), tab_name(self.tab).to_string()),
            ("theme".into(), crate::ui::t().name.to_string()),
            ("interval_ms".into(), self.interval_ms.to_string()),
            ("perf.per_core".into(), self.perf.per_core.to_string()),
            ("perf.show_plumbing".into(), self.perf.show_plumbing.to_string()),
            ("services.user".into(), self.services.user.to_string()),
        ];
        out.extend(
            self.procs
                .settings()
                .into_iter()
                .map(|(k, v)| (format!("procs.{k}"), v)),
        );
        out.iter().map(|(k, v)| format!("{k}={v}\n")).collect()
    }

    pub fn load_settings(&mut self) {
        let Some(p) = path() else { return };
        let Ok(text) = std::fs::read_to_string(p) else {
            return;
        };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let b = v == "true";
            match k {
                "tab" => {
                    self.tab = match v {
                        "performance" => Tab::Performance,
                        "services" => Tab::Services,
                        "filesystems" => Tab::FileSystems,
                        "startup" => Tab::Startup,
                        _ => Tab::Processes,
                    }
                }
                "interval_ms" => {
                    if let Some(ms) = v.parse().ok().filter(|ms| INTERVALS.iter().any(|i| i.0 == *ms)) {
                        self.interval_ms = ms;
                        self.mon.send(Cmd::SetInterval(Duration::from_millis(ms)));
                    }
                }
                "theme" => {
                    if let Some(i) = crate::ui::theme::index_by_name(v) {
                        crate::ui::theme::set(&self.ctx, i);
                    }
                }
                "perf.per_core" => self.perf.per_core = b,
                "perf.show_plumbing" => self.perf.show_plumbing = b,
                "services.user" => self.services.user = b,
                _ => {
                    if let Some(k) = k.strip_prefix("procs.") {
                        self.procs.load_setting(k, v);
                    }
                }
            }
        }
    }

    /// Write the settings file when anything in it changed (checked once per frame; cheap).
    pub fn save_settings_if_changed(&mut self) {
        let text = self.settings_text();
        if self.saved_settings.as_deref() == Some(text.as_str()) {
            return;
        }
        if let Some(p) = path() {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(p, &text);
        }
        self.saved_settings = Some(text);
    }
}
