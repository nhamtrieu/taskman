//! Installed desktop applications (`.desktop` files) and their icons, used to show an icon and
//! a friendly name next to processes and startup entries.
//!
//! Built once on a background thread: parsing a few hundred desktop files and listing the icon
//! theme directories takes a few tens of milliseconds.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct DesktopEntry {
    /// File name without `.desktop`, e.g. `org.gnome.Nautilus`.
    pub id: String,
    pub name: String,
    pub comment: String,
    pub exec: String,
    pub icon: Option<String>,
    pub wm_class: Option<String>,
    pub no_display: bool,
    pub hidden: bool,
    pub only_show_in: Vec<String>,
    pub not_show_in: Vec<String>,
    /// `X-GNOME-Autostart-enabled` (default true).
    pub autostart_enabled: bool,
}

/// Parse the `[Desktop Entry]` group of a desktop file. Localised `Name[xx]` wins over `Name`
/// when it matches the user's language.
pub fn parse_desktop(path: &Path) -> Option<DesktopEntry> {
    let text = fs::read_to_string(path).ok()?;
    let lang = std::env::var("LANG").unwrap_or_default();
    let lang = lang.split(['_', '.']).next().unwrap_or("").to_string();
    let mut e = DesktopEntry {
        id: path.file_stem()?.to_string_lossy().into_owned(),
        autostart_enabled: true,
        ..Default::default()
    };
    let mut in_main = false;
    let mut local_name = None;
    let mut local_comment = None;
    let mut is_app = true;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_main = line == "[Desktop Entry]";
            continue;
        }
        if !in_main || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        let list = |v: &str| {
            v.split(';')
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        match k {
            "Name" => e.name = v.to_string(),
            "Comment" => e.comment = v.to_string(),
            "Exec" => e.exec = v.to_string(),
            "Icon" if !v.is_empty() => e.icon = Some(v.to_string()),
            "StartupWMClass" => e.wm_class = Some(v.to_string()),
            "NoDisplay" => e.no_display = v == "true",
            "Hidden" => e.hidden = v == "true",
            "OnlyShowIn" => e.only_show_in = list(v),
            "NotShowIn" => e.not_show_in = list(v),
            "X-GNOME-Autostart-enabled" => e.autostart_enabled = v != "false",
            "Type" => is_app = v == "Application",
            _ if !lang.is_empty() && k == format!("Name[{lang}]") => local_name = Some(v.to_string()),
            _ if !lang.is_empty() && k == format!("Comment[{lang}]") => local_comment = Some(v.to_string()),
            _ => {}
        }
    }
    if !is_app {
        return None;
    }
    if let Some(n) = local_name {
        e.name = n;
    }
    if let Some(c) = local_comment {
        e.comment = c;
    }
    if e.name.is_empty() {
        e.name = e.id.clone();
    }
    Some(e)
}

/// The program an `Exec=` line runs: skips `env VAR=x`, quotes and field codes.
pub fn exec_program(exec: &str) -> Option<String> {
    let words = split_exec(exec);
    let mut rest = words
        .iter()
        .skip_while(|w| *w == "env" || (w.contains('=') && !w.starts_with('/')));
    let prog = rest.next()?;
    if prog.rsplit('/').next() == Some("flatpak") {
        // flatpak run [--opts] <app-id> [@@u %U @@]
        return words
            .iter()
            .rev()
            .find(|x| !x.starts_with('-') && !x.starts_with("@@") && x.contains('.'))
            .cloned();
    }
    Some(prog.clone())
}

/// Split an Exec line into words (double quotes and backslash escapes, as in the spec).
fn split_exec(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = s.chars();
    let mut have = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                have = true;
            }
            '\\' if quoted => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            ' ' | '\t' if !quoted => {
                if have || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    have = false;
                }
            }
            _ => cur.push(c),
        }
    }
    if have || !cur.is_empty() {
        out.push(cur);
    }
    out.retain(|w| !(w.len() == 2 && w.starts_with('%')));
    out
}

/// Exec line without field codes (`%U`, `%f`…), for showing and running.
pub fn exec_display(exec: &str) -> String {
    exec.split_whitespace()
        .filter(|w| !(w.len() == 2 && w.starts_with('%')))
        .collect::<Vec<_>>()
        .join(" ")
}

fn data_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(h) = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        v.push(h);
    } else if let Some(h) = std::env::var_os("HOME") {
        v.push(PathBuf::from(h).join(".local/share"));
    }
    let sys = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    v.extend(sys.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
    for extra in ["/usr/share", "/var/lib/snapd/desktop", "/var/lib/flatpak/exports/share"] {
        v.push(PathBuf::from(extra));
    }
    if let Some(h) = std::env::var_os("HOME") {
        v.push(PathBuf::from(h).join(".local/share/flatpak/exports/share"));
    }
    let mut seen = std::collections::HashSet::new();
    v.retain(|p| seen.insert(p.clone()));
    v
}

pub struct AppIndex {
    pub entries: Vec<DesktopEntry>,
    keys: HashMap<String, usize>,
    /// icon name → files found in the themes (size, path); size 0 = scalable.
    icons: IconMap,
    pixmaps: Vec<PathBuf>,
}

/// Directories that hold binaries of many unrelated programs: a process living there is not
/// matched to an app by directory alone.
const SHARED_DIRS: &[&str] = &[
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
    "/usr/local/bin",
    "/usr/libexec",
    "/usr/lib",
    "/snap/bin",
    "/usr/games",
];

impl AppIndex {
    pub fn build() -> Self {
        let dirs = data_dirs();
        let mut entries: Vec<DesktopEntry> = Vec::new();
        let mut seen_ids = std::collections::HashSet::new();
        for d in &dirs {
            let Ok(rd) = fs::read_dir(d.join("applications")) else {
                continue;
            };
            let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            files.sort();
            for f in files {
                // Earlier dirs (user) shadow later ones (system).
                if f.extension().is_some_and(|x| x == "desktop")
                    && let Some(e) = parse_desktop(&f)
                    && seen_ids.insert(e.id.clone())
                    && !e.hidden
                {
                    entries.push(e);
                }
            }
        }

        // Lookup keys, from most to least specific. Visible launchers beat NoDisplay helpers.
        let mut keys: HashMap<String, usize> = HashMap::new();
        let mut order: Vec<usize> = (0..entries.len()).collect();
        order.sort_by_key(|&i| entries[i].no_display);
        for &i in order.iter().rev() {
            // Reverse so that the first (preferred) entry is inserted last and wins.
            let e = &entries[i];
            let mut add = |k: String| {
                if !k.is_empty() {
                    keys.insert(k, i);
                }
            };
            add(format!("id:{}", e.id.to_lowercase()));
            if let Some(last) = e.id.rsplit('.').next() {
                add(format!("name:{}", last.to_lowercase()));
            }
            // snap desktop files are named <snap>_<app>.desktop
            if let Some((snap, _)) = e.id.split_once('_') {
                add(format!("snap:{}", snap.to_lowercase()));
            }
            if let Some(w) = &e.wm_class {
                add(format!("name:{}", w.to_lowercase()));
            }
            if let Some(prog) = exec_program(&e.exec) {
                let base = prog.rsplit('/').next().unwrap_or(&prog).to_lowercase();
                add(format!("name:{base}"));
                let full = if prog.starts_with('/') {
                    Some(PathBuf::from(&prog))
                } else {
                    which(&prog)
                };
                if let Some(full) = full {
                    add(format!("exe:{}", full.display()));
                    if let Ok(real) = fs::canonicalize(&full) {
                        add(format!("exe:{}", real.display()));
                        if let Some(base) = real.file_name() {
                            add(format!("name:{}", base.to_string_lossy().to_lowercase()));
                        }
                        if let Some(dir) = real.parent() {
                            let ds = dir.to_string_lossy();
                            if !SHARED_DIRS.contains(&ds.as_ref()) {
                                add(format!("dir:{ds}"));
                            }
                        }
                    }
                }
            }
        }

        let (icons, pixmaps) = index_icons(&dirs);
        AppIndex {
            entries,
            keys,
            icons,
            pixmaps,
        }
    }

    pub fn get(&self, key: &str) -> Option<&DesktopEntry> {
        self.keys.get(key).map(|&i| &self.entries[i])
    }

    /// Best desktop entry for a process.
    pub fn match_process(&self, name: &str, exe: &str, cmdline: &str, scope: Option<&str>) -> Option<&DesktopEntry> {
        let lname = name.to_lowercase();
        if !exe.is_empty() {
            let exe = exe.trim_end_matches(" (deleted)");
            if let Some(e) = self.get(&format!("exe:{exe}")) {
                return Some(e);
            }
            // /snap/<name>/<rev>/…
            if let Some(rest) = exe.strip_prefix("/snap/")
                && let Some(snap) = rest.split('/').next()
                && let Some(e) = self.get(&format!("snap:{}", snap.to_lowercase()))
            {
                return Some(e);
            }
            // Apps installed in their own directory (/opt/google/chrome/chrome, /usr/share/cursor/…).
            let mut dir = Path::new(exe).parent();
            while let Some(d) = dir {
                let ds = d.to_string_lossy();
                if ds.len() <= 1
                    || SHARED_DIRS.contains(&ds.as_ref())
                    || ds == "/opt"
                    || ds == "/usr/share"
                    || ds == "/usr"
                {
                    break;
                }
                if let Some(e) = self.get(&format!("dir:{ds}")) {
                    return Some(e);
                }
                dir = d.parent();
            }
        }
        if let Some(e) = self.get(&format!("name:{lname}")) {
            return Some(e);
        }
        if let Some(argv0) = cmdline.split(' ').next() {
            let base = argv0.rsplit('/').next().unwrap_or(argv0).to_lowercase();
            if !base.is_empty()
                && let Some(e) = self.get(&format!("name:{base}"))
            {
                return Some(e);
            }
        }
        // Sandboxed apps (flatpak: exe under /app, or unreadable) by the scope GNOME started them
        // in. Not used for ordinary binaries: a shell opened in an editor's terminal shares the
        // editor's scope but is not the editor.
        let sandboxed = exe.is_empty() || exe.starts_with("/app/");
        if let Some(id) = scope.filter(|_| sandboxed) {
            let id = id.to_lowercase();
            if let Some(e) = self
                .get(&format!("id:{id}"))
                .or_else(|| self.get(&format!("snap:{id}")))
            {
                return Some(e);
            }
        }
        None
    }

    /// Icon file for an `Icon=` value (a name or an absolute path).
    pub fn icon_path(&self, icon: &str) -> Option<PathBuf> {
        if icon.starts_with('/') {
            let p = PathBuf::from(icon);
            return p.exists().then_some(p);
        }
        // Names sometimes carry an extension. Prefer the coloured variant of "-symbolic" icons:
        // symbolic ones are monochrome and hard to see on a dark background.
        let name = icon.trim_end_matches(".png").trim_end_matches(".svg");
        if let Some(full) = name.strip_suffix("-symbolic")
            && let Some(p) = self.icon_path(full)
        {
            return Some(p);
        }
        if let Some(files) = self.icons.get(name) {
            // Prefer a PNG close to 48 px, else SVG, else whatever exists.
            let score = |(size, p): &(u32, PathBuf)| {
                let svg = p.extension().is_some_and(|e| e == "svg");
                match (*size, svg) {
                    (32..=96, false) => 0,
                    (0, true) | (_, true) => 1,
                    (97.., false) => 2,
                    _ => 3,
                }
            };
            if let Some(best) = files.iter().min_by_key(|f| (score(f), f.0.abs_diff(48))) {
                return Some(best.1.clone());
            }
        }
        for dir in &self.pixmaps {
            for ext in ["png", "svg"] {
                let p = dir.join(format!("{name}.{ext}"));
                if p.exists() {
                    return Some(p);
                }
            }
        }
        None
    }
}

fn which(prog: &str) -> Option<PathBuf> {
    let path = std::env::var("PATH").unwrap_or_default();
    path.split(':').map(|d| Path::new(d).join(prog)).find(|p| p.is_file())
}

/// The user's icon theme and the themes it inherits from, ending with hicolor.
fn theme_chain(dirs: &[PathBuf]) -> Vec<String> {
    let current = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "icon-theme"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().trim_matches('\'').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Yaru".into());
    let mut chain = Vec::new();
    let mut queue = vec![current];
    while let Some(t) = queue.pop() {
        if chain.contains(&t) || chain.len() > 8 {
            continue;
        }
        let inherits = dirs
            .iter()
            .map(|d| d.join("icons").join(&t).join("index.theme"))
            .find_map(|p| fs::read_to_string(p).ok())
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix("Inherits=").map(str::to_string)));
        chain.push(t);
        if let Some(i) = inherits {
            for parent in i.split(',').rev() {
                queue.push(parent.trim().to_string());
            }
        }
    }
    if !chain.iter().any(|t| t == "hicolor") {
        chain.push("hicolor".into());
    }
    chain
}

/// Index `<theme>/<size>/apps/*` (and a few other contexts) for every theme in the chain.
/// Earlier themes win: a name found in the user's theme is not overridden by hicolor.
type IconMap = HashMap<String, Vec<(u32, PathBuf)>>;

fn index_icons(dirs: &[PathBuf]) -> (IconMap, Vec<PathBuf>) {
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Some(h) = std::env::var_os("HOME") {
        bases.push(PathBuf::from(h).join(".icons"));
    }
    bases.extend(dirs.iter().map(|d| d.join("icons")));
    let chain = theme_chain(dirs);
    let mut map: IconMap = HashMap::new();
    for theme in &chain {
        let mut found: IconMap = HashMap::new();
        for base in &bases {
            let tdir = base.join(theme);
            let Ok(sizes) = fs::read_dir(&tdir) else { continue };
            for sz in sizes.flatten() {
                let sname = sz.file_name().to_string_lossy().into_owned();
                // "48x48", "48x48@2x", "scalable", "256x256@2"; Yaru also nests size/context.
                let size: u32 = if sname.starts_with("scalable") {
                    0
                } else if let Some(n) = sname.split('x').next().and_then(|n| n.parse().ok()) {
                    if sname.contains('@') { n * 2 } else { n }
                } else {
                    continue;
                };
                for ctx in ["apps", "categories", "devices", "legacy", "mimetypes"] {
                    let Ok(files) = fs::read_dir(sz.path().join(ctx)) else {
                        continue;
                    };
                    for f in files.flatten() {
                        let p = f.path();
                        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
                        if ext != "png" && ext != "svg" {
                            continue;
                        }
                        let stem = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                        found.entry(stem).or_default().push((size, p));
                    }
                }
            }
        }
        for (k, v) in found {
            map.entry(k).or_insert(v);
        }
    }
    let pixmaps = dirs.iter().map(|d| d.join("pixmaps")).filter(|p| p.is_dir()).collect();
    (map, pixmaps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_parsing() {
        assert_eq!(
            exec_program("/usr/share/cursor/cursor %F").as_deref(),
            Some("/usr/share/cursor/cursor")
        );
        assert_eq!(
            exec_program("env BAMF_DESKTOP_FILE_HINT=/x.desktop /snap/bin/slack %U").as_deref(),
            Some("/snap/bin/slack")
        );
        assert_eq!(
            exec_program("/usr/bin/flatpak run --branch=stable --arch=x86_64 --command=spotify com.spotify.Client")
                .as_deref(),
            Some("com.spotify.Client")
        );
        assert_eq!(
            exec_program("flatpak run --command=x org.gnome.Boxes @@u %U @@").as_deref(),
            Some("org.gnome.Boxes")
        );
        assert_eq!(
            exec_program("\"/opt/My App/app\" --x").as_deref(),
            Some("/opt/My App/app")
        );
        assert_eq!(exec_display("code --new-window %F"), "code --new-window");
    }

    #[test]
    fn desktop_file() {
        let dir = std::env::temp_dir().join(format!("taskman-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("demo.app.desktop");
        fs::write(
            &f,
            "[Desktop Entry]\nType=Application\nName=Demo\nExec=demo %U\nIcon=demo-icon\nX-GNOME-Autostart-enabled=false\nOnlyShowIn=GNOME;Unity;\n[Desktop Action new]\nName=Other\n",
        )
        .unwrap();
        let e = parse_desktop(&f).unwrap();
        assert_eq!(e.id, "demo.app");
        assert_eq!(e.name, "Demo");
        assert_eq!(e.icon.as_deref(), Some("demo-icon"));
        assert!(!e.autostart_enabled);
        assert_eq!(e.only_show_in, vec!["GNOME", "Unity"]);
        fs::remove_dir_all(dir).unwrap();
    }
}
