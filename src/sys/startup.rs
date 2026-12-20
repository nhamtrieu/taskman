//! Autostart entries (XDG Autostart spec): `~/.config/autostart/*.desktop` for the user, and
//! `$XDG_CONFIG_DIRS/autostart` (`/etc/xdg/autostart`) for everyone.
//!
//! A user file with the same name overrides the system one, so enabling or disabling a system
//! entry writes a copy into the user directory; "reset" deletes that copy.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::apps::{DesktopEntry, parse_desktop};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Only in the user's directory (added by the user or an app).
    User,
    /// Only in the system directory.
    System,
    /// System entry with a user copy that overrides it.
    Overridden,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::User => "User",
            Source::System => "System",
            Source::Overridden => "System (customised)",
        }
    }
}

#[derive(Clone, Debug)]
pub struct StartupEntry {
    pub id: String,
    pub name: String,
    pub comment: String,
    pub exec: String,
    pub icon: Option<String>,
    pub enabled: bool,
    pub source: Source,
    pub user_path: Option<PathBuf>,
    pub system_path: Option<PathBuf>,
    /// Applies to the current desktop (OnlyShowIn / NotShowIn).
    pub applies_here: bool,
    pub desktops: String,
    /// Started by a systemd user unit instead of this file (`X-GNOME-HiddenUnderSystemd`):
    /// the file is ignored, so it is hidden by default and cannot be toggled meaningfully.
    pub systemd_managed: bool,
    /// Core part of the desktop session (keyring, accessibility bus, input method…).
    pub core: bool,
    /// Runs without a window (`NoDisplay=true`).
    pub background: bool,
    pub delay: Option<u32>,
    /// `AutostartCondition`, e.g. "GSettings org.gnome.desktop.a11y.applications screen-reader-enabled".
    pub condition: Option<String>,
}

/// Entries the desktop needs to work properly.
const CORE: &[&str] = &[
    "org.gnome.SettingsDaemon.",
    "gnome-keyring-",
    "at-spi-dbus-bus",
    "im-launch",
    "snap-userd-autostart",
    "xdg-user-dirs",
    "user-dirs-update",
    "spice-vdagent",
    "pulseaudio",
    "polkit",
];

pub fn user_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"))
        .join("autostart")
}

fn system_dirs() -> Vec<PathBuf> {
    let dirs = std::env::var("XDG_CONFIG_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/etc/xdg".into());
    dirs.split(':')
        .filter(|s| !s.is_empty())
        .map(|d| Path::new(d).join("autostart"))
        .collect()
}

fn desktop_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "desktop"))
        .collect();
    v.sort();
    v
}

fn current_desktops() -> Vec<String> {
    std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .map(|s| s.to_lowercase())
        .collect()
}

fn read_raw(path: &Path, key: &str) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let mut main = false;
    for l in text.lines() {
        let l = l.trim();
        if l.starts_with('[') {
            main = l == "[Desktop Entry]";
        } else if main
            && let Some((k, v)) = l.split_once('=')
            && k.trim() == key
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

pub fn list() -> Vec<StartupEntry> {
    let mut system: BTreeMap<String, PathBuf> = BTreeMap::new();
    // Earlier XDG_CONFIG_DIRS take precedence.
    for d in system_dirs().iter().rev() {
        for f in desktop_files(d) {
            if let Some(stem) = f.file_stem() {
                system.insert(stem.to_string_lossy().into_owned(), f);
            }
        }
    }
    let mut user: BTreeMap<String, PathBuf> = BTreeMap::new();
    for f in desktop_files(&user_dir()) {
        if let Some(stem) = f.file_stem() {
            user.insert(stem.to_string_lossy().into_owned(), f);
        }
    }
    let here = current_desktops();
    let mut ids: Vec<&String> = system.keys().chain(user.keys()).collect();
    ids.sort();
    ids.dedup();
    let mut out = Vec::new();
    for id in ids {
        let up = user.get(id).cloned();
        let sp = system.get(id).cloned();
        let path = up.clone().or_else(|| sp.clone()).unwrap();
        let path = &path;
        let Some(e) = parse_desktop(path) else { continue };
        // The name, icon and description come from the system file when the user copy is a bare
        // override (e.g. only "Hidden=true").
        let base: Option<DesktopEntry> = sp.as_ref().and_then(|p| parse_desktop(p));
        let pick = |a: &str, b: Option<&str>| {
            if a.is_empty() || a == e.id {
                b.unwrap_or(a).to_string()
            } else {
                a.to_string()
            }
        };
        let source = match (&up, &sp) {
            (Some(_), Some(_)) => Source::Overridden,
            (Some(_), None) => Source::User,
            _ => Source::System,
        };
        let applies_here = (e.only_show_in.is_empty()
            || e.only_show_in.iter().any(|d| here.contains(&d.to_lowercase())))
            && !e.not_show_in.iter().any(|d| here.contains(&d.to_lowercase()));
        let desktops = if !e.only_show_in.is_empty() {
            format!("Only in {}", e.only_show_in.join(", "))
        } else if !e.not_show_in.is_empty() {
            format!("Not in {}", e.not_show_in.join(", "))
        } else {
            "All desktops".into()
        };
        let under_systemd = read_raw(path, "X-GNOME-HiddenUnderSystemd").is_some_and(|v| v == "true");
        let delay = read_raw(path, "X-GNOME-Autostart-Delay").and_then(|v| v.parse().ok());
        out.push(StartupEntry {
            id: e.id.clone(),
            name: pick(&e.name, base.as_ref().map(|b| b.name.as_str())),
            comment: pick(&e.comment, base.as_ref().map(|b| b.comment.as_str())),
            exec: pick(&e.exec, base.as_ref().map(|b| b.exec.as_str())),
            icon: e.icon.clone().or_else(|| base.as_ref().and_then(|b| b.icon.clone())),
            enabled: !e.hidden && e.autostart_enabled,
            source,
            user_path: up,
            system_path: sp,
            applies_here,
            desktops,
            systemd_managed: under_systemd,
            core: source != Source::User && CORE.iter().any(|c| e.id.starts_with(c)),
            background: e.no_display,
            delay,
            condition: read_raw(path, "AutostartCondition"),
        });
    }
    out
}

/// Set (or add) `key=value` in the `[Desktop Entry]` group.
fn set_key(text: &str, key: &str, value: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut main = false;
    let mut done = false;
    let mut header_at = None;
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            if main && !done {
                out.push(format!("{key}={value}"));
                done = true;
            }
            main = t == "[Desktop Entry]";
            if main {
                header_at = Some(out.len());
            }
        } else if main
            && let Some((k, _)) = t.split_once('=')
            && k.trim() == key
        {
            if !done {
                out.push(format!("{key}={value}"));
                done = true;
            }
            continue;
        }
        out.push(l.to_string());
    }
    if !done {
        match header_at {
            Some(_) if main => out.push(format!("{key}={value}")),
            Some(i) => out.insert(i + 1, format!("{key}={value}")),
            None => {
                out.insert(0, "[Desktop Entry]".into());
                out.insert(1, format!("{key}={value}"));
            }
        }
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

pub fn set_enabled(e: &StartupEntry, enabled: bool) -> io::Result<PathBuf> {
    let dir = user_dir();
    fs::create_dir_all(&dir)?;
    let target = e
        .user_path
        .clone()
        .unwrap_or_else(|| dir.join(format!("{}.desktop", e.id)));
    let mut text = match (&e.user_path, &e.system_path) {
        (Some(p), _) | (None, Some(p)) => fs::read_to_string(p)?,
        (None, None) => return Err(io::Error::new(io::ErrorKind::NotFound, "entry has no file")),
    };
    text = set_key(&text, "Hidden", if enabled { "false" } else { "true" });
    text = set_key(
        &text,
        "X-GNOME-Autostart-enabled",
        if enabled { "true" } else { "false" },
    );
    write_atomic(&target, &text)?;
    Ok(target)
}

/// Delete the user's file: removes a user entry, or resets a customised system entry.
pub fn remove_user_file(e: &StartupEntry) -> io::Result<()> {
    match &e.user_path {
        Some(p) => fs::remove_file(p),
        None => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "system entries cannot be deleted",
        )),
    }
}

/// File name for a new entry: lowercase letters, digits, '-', '.', '_'; never overwrites.
fn new_path(name: &str) -> PathBuf {
    let dir = user_dir();
    let mut slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        slug = "custom".into();
    }
    let mut p = dir.join(format!("{slug}.desktop"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{slug}-{n}.desktop"));
        n += 1;
    }
    p
}

pub fn add(name: &str, command: &str, comment: &str, icon: Option<&str>) -> io::Result<PathBuf> {
    let clean = |s: &str| s.replace(['\n', '\r'], " ").trim().to_string();
    let (name, command, comment) = (clean(name), clean(command), clean(comment));
    if command.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "command is empty"));
    }
    let name = if name.is_empty() {
        command.split_whitespace().next().unwrap_or("custom").to_string()
    } else {
        name
    };
    fs::create_dir_all(user_dir())?;
    let path = new_path(&name);
    let mut text = format!("[Desktop Entry]\nType=Application\nName={name}\nExec={command}\n");
    if !comment.is_empty() {
        text.push_str(&format!("Comment={comment}\n"));
    }
    if let Some(i) = icon.map(clean).filter(|i| !i.is_empty()) {
        text.push_str(&format!("Icon={i}\n"));
    }
    text.push_str("X-GNOME-Autostart-enabled=true\n");
    write_atomic(&path, &text)?;
    Ok(path)
}

fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_extension("desktop.tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_editing() {
        let t = "[Desktop Entry]\nName=A\nHidden=true\n[Desktop Action x]\nName=B\n";
        let r = set_key(t, "Hidden", "false");
        assert_eq!(r, "[Desktop Entry]\nName=A\nHidden=false\n[Desktop Action x]\nName=B\n");
        let r = set_key(t, "X-GNOME-Autostart-enabled", "false");
        assert_eq!(
            r,
            "[Desktop Entry]\nName=A\nHidden=true\nX-GNOME-Autostart-enabled=false\n[Desktop Action x]\nName=B\n"
        );
        assert_eq!(
            set_key("[Desktop Entry]\nName=A", "K", "v"),
            "[Desktop Entry]\nName=A\nK=v\n"
        );
    }

    /// Runs against a throwaway XDG_CONFIG_HOME: the real ~/.config is never touched.
    #[test]
    fn add_toggle_remove() {
        let base = std::env::temp_dir().join(format!("taskman-autostart-{}", std::process::id()));
        // SAFETY: tests that read these variables run in this process only through this test.
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", &base);
            std::env::set_var("XDG_CONFIG_DIRS", base.join("sys"));
        }
        fs::create_dir_all(base.join("sys/autostart")).unwrap();
        fs::write(
            base.join("sys/autostart/sysapp.desktop"),
            "[Desktop Entry]\nType=Application\nName=Sys App\nExec=sysapp\nIcon=sys\n",
        )
        .unwrap();
        add("My Tool", "mytool --flag", "does things", None).unwrap();
        let all = list();
        let mine = all.iter().find(|e| e.name == "My Tool").unwrap();
        assert_eq!(mine.source, Source::User);
        assert!(mine.enabled);
        assert_eq!(mine.exec, "mytool --flag");
        let sys = all.iter().find(|e| e.id == "sysapp").unwrap().clone();
        assert_eq!(sys.source, Source::System);
        set_enabled(&sys, false).unwrap();
        let sys = list().into_iter().find(|e| e.id == "sysapp").unwrap();
        assert_eq!(sys.source, Source::Overridden);
        assert!(!sys.enabled);
        assert_eq!(sys.name, "Sys App");
        remove_user_file(&sys).unwrap();
        let sys = list().into_iter().find(|e| e.id == "sysapp").unwrap();
        assert!(sys.enabled);
        assert_eq!(sys.source, Source::System);
        fs::remove_dir_all(&base).unwrap();
    }
}
