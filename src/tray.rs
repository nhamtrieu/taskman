//! `taskman --tray`: CPU and memory usage in the top bar.
//!
//! A StatusNotifierItem (what Ubuntu's AppIndicator extension shows next to the clock) whose
//! text label carries the figures. It runs as its own small process without the egui window, so
//! it can stay on all the time: one read of `/proc/stat` and `/proc/meminfo` every 2 seconds.
//!
//! Click: menu with details. Double-click (or "Open Task Manager"): opens the window, or brings
//! the running one to the front.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use ksni::blocking::TrayMethods;
use ksni::menu::{CheckmarkItem, RadioGroup, RadioItem, StandardItem, SubMenu};
use ksni::{Category, Icon, MenuItem, ToolTip};

use crate::sys::{self, MemInfo};
use crate::ui::fmt;

const PERIOD: Duration = Duration::from_secs(2);

/// What the top-bar label shows.
const MODES: [&str; 4] = [
    "CPU 12% · RAM 61%",
    "CPU 12% · RAM 19.2 GiB",
    "CPU 12% · RAM 61% · 65 °C",
    "12% · 61%",
];

#[derive(Default, Clone)]
struct Stats {
    cpu: f32,
    freq_mhz: f32,
    temp: Option<f32>,
    mem: MemInfo,
    load: [f64; 3],
    ready: bool,
}

struct TaskTray {
    stats: Stats,
    mode: usize,
    icon: Vec<Icon>,
}

impl TaskTray {
    fn mem_pct(&self) -> f32 {
        self.stats.mem.used as f32 / self.stats.mem.total.max(1) as f32 * 100.0
    }

    fn label(&self) -> String {
        if !self.stats.ready {
            return "CPU — · RAM —".into();
        }
        let s = &self.stats;
        let cpu = s.cpu.round();
        let mem = self.mem_pct().round();
        match self.mode {
            1 => format!("CPU {cpu}% · RAM {:.1} GiB", s.mem.used as f64 / (1u64 << 30) as f64),
            2 => match s.temp {
                Some(t) => format!("CPU {cpu}% · RAM {mem}% · {t:.0} °C"),
                None => format!("CPU {cpu}% · RAM {mem}%"),
            },
            3 => format!("{cpu}% · {mem}%"),
            _ => format!("CPU {cpu}% · RAM {mem}%"),
        }
    }
}

fn info(label: String) -> MenuItem<TaskTray> {
    StandardItem {
        label,
        enabled: false,
        ..Default::default()
    }
    .into()
}

impl ksni::Tray for TaskTray {
    fn id(&self) -> String {
        "taskman".into()
    }

    fn title(&self) -> String {
        "Task Manager".into()
    }

    fn category(&self) -> Category {
        Category::Hardware
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.icon.clone()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "Task Manager".into(),
            description: self.label(),
            ..Default::default()
        }
    }

    fn x_ayatana_label(&self) -> String {
        self.label()
    }

    /// Widest text the label can take, so the panel does not jump around as digits change.
    fn x_ayatana_label_guide(&self) -> String {
        match self.mode {
            1 => "CPU 100% · RAM 100.0 GiB".into(),
            2 => "CPU 100% · RAM 100% · 100 °C".into(),
            3 => "100% · 100%".into(),
            _ => "CPU 100% · RAM 100%".into(),
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        open_window();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let s = &self.stats;
        let mut cpu = format!("CPU  {:.0}%", s.cpu);
        if s.freq_mhz > 0.0 {
            cpu.push_str(&format!(" · {:.2} GHz", s.freq_mhz / 1000.0));
        }
        if let Some(t) = s.temp {
            cpu.push_str(&format!(" · {t:.0} °C"));
        }
        let mut items = vec![
            info(cpu),
            info(format!(
                "Memory  {} / {} ({:.0}%)",
                fmt::bytes(s.mem.used),
                fmt::bytes(s.mem.total),
                self.mem_pct()
            )),
        ];
        if s.mem.swap_total > 0 {
            items.push(info(format!(
                "Swap  {} / {}",
                fmt::bytes(s.mem.swap_used),
                fmt::bytes(s.mem.swap_total)
            )));
        }
        items.push(info(format!(
            "Load  {:.2}  {:.2}  {:.2}",
            s.load[0], s.load[1], s.load[2]
        )));
        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Open Task Manager".into(),
                icon_name: "utilities-system-monitor".into(),
                activate: Box::new(|_| open_window()),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            SubMenu {
                label: "Top bar shows".into(),
                submenu: vec![
                    RadioGroup {
                        selected: self.mode,
                        select: Box::new(|t: &mut Self, i| {
                            t.mode = i;
                            save_mode(i);
                        }),
                        options: MODES
                            .iter()
                            .map(|m| RadioItem {
                                label: m.to_string(),
                                ..Default::default()
                            })
                            .collect(),
                    }
                    .into(),
                ],
                ..Default::default()
            }
            .into(),
        );
        items.push(
            CheckmarkItem {
                label: "Show at login".into(),
                checked: autostart_path().exists(),
                activate: Box::new(|_| toggle_autostart()),
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Remove from top bar".into(),
                icon_name: "window-close".into(),
                activate: Box::new(|_| std::process::exit(0)),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

/// The window icon as ARGB32 (network byte order), as the spec wants.
fn tray_icon() -> Vec<Icon> {
    let i = crate::icon::icon();
    let mut data = Vec::with_capacity(i.rgba.len());
    for &[r, g, b, a] in i.rgba.as_chunks::<4>().0 {
        data.extend_from_slice(&[a, r, g, b]);
    }
    vec![Icon {
        width: i.width as i32,
        height: i.height as i32,
        data,
    }]
}

fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"))
}

fn mode_path() -> PathBuf {
    config_dir().join("taskman").join("tray")
}

fn load_mode() -> usize {
    fs::read_to_string(mode_path())
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("mode=")?.trim().parse().ok()))
        .filter(|m: &usize| *m < MODES.len())
        .unwrap_or(0)
}

fn save_mode(m: usize) {
    let p = mode_path();
    if let Some(d) = p.parent() {
        let _ = fs::create_dir_all(d);
    }
    let _ = fs::write(p, format!("mode={m}\n"));
}

fn autostart_path() -> PathBuf {
    crate::sys::startup::user_dir().join("taskman-tray.desktop")
}

fn toggle_autostart() {
    let p = autostart_path();
    if p.exists() {
        let _ = fs::remove_file(p);
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.to_string_lossy().trim_end_matches(" (deleted)").to_string();
    let _ = fs::create_dir_all(crate::sys::startup::user_dir());
    let _ = fs::write(
        p,
        format!(
            "[Desktop Entry]\nType=Application\nName=Task Manager (top bar)\n\
             Comment=CPU and memory usage in the top bar\nExec=\"{exe}\" --tray\n\
             Icon=utilities-system-monitor\nX-GNOME-Autostart-enabled=true\nX-GNOME-Autostart-Delay=3\n"
        ),
    );
}

/// Other running copies of this program: (pid, is a tray).
fn other_instances() -> Vec<(i32, bool)> {
    let me = std::process::id() as i32;
    let Some(exe) = std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().trim_end_matches(" (deleted)").to_string())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let Ok(dir) = fs::read_dir("/proc") else { return out };
    for e in dir.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else {
            continue;
        };
        if pid == me {
            continue;
        }
        let Ok(link) = fs::read_link(e.path().join("exe")) else {
            continue;
        };
        if link.to_string_lossy().trim_end_matches(" (deleted)") != exe {
            continue;
        }
        let cmd = fs::read(e.path().join("cmdline")).unwrap_or_default();
        let tray = cmd.split(|b| *b == 0).any(|a| a == b"--tray");
        out.push((pid, tray));
    }
    out
}

fn catches_sigusr1(pid: i32) -> bool {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    status
        .lines()
        .find_map(|l| l.strip_prefix("SigCgt:"))
        .and_then(|m| u64::from_str_radix(m.trim(), 16).ok())
        .is_some_and(|mask| mask & (1 << (libc::SIGUSR1 - 1)) != 0)
}

pub fn is_running() -> bool {
    other_instances().iter().any(|(_, tray)| *tray)
}

/// Start the top-bar item as its own process (it outlives this window).
pub fn start() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let exe = PathBuf::from(exe.to_string_lossy().trim_end_matches(" (deleted)"));
    let mut child = std::process::Command::new(exe).arg("--tray").spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Bring the running window to the front (SIGUSR1, see `app.rs`), or start a new one.
fn open_window() {
    // Only signal a window that handles SIGUSR1: for an older build the default action would
    // terminate it.
    if let Some((pid, _)) = other_instances()
        .into_iter()
        .find(|(pid, tray)| !tray && catches_sigusr1(*pid))
    {
        unsafe { libc::kill(pid, libc::SIGUSR1) };
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let exe = PathBuf::from(exe.to_string_lossy().trim_end_matches(" (deleted)"));
        if let Ok(mut child) = std::process::Command::new(exe).spawn() {
            // Reap it when it exits so it does not linger as a zombie.
            std::thread::spawn(move || child.wait());
        }
    }
}

struct CpuMeter {
    prev: Option<(u64, u64)>,
}

impl CpuMeter {
    /// Busy share of all cores since the previous call, %.
    fn sample(&mut self) -> Option<f32> {
        let s = fs::read_to_string("/proc/stat").ok()?;
        let f: Vec<u64> = s
            .lines()
            .next()?
            .split_whitespace()
            .skip(1)
            .filter_map(|x| x.parse().ok())
            .collect();
        if f.len() < 4 {
            return None;
        }
        // user nice system idle iowait irq softirq steal (guest is already in user)
        let total: u64 = f.iter().take(8).sum();
        let idle = f[3] + f.get(4).copied().unwrap_or(0);
        let r = self.prev.map(|(pt, pi)| {
            let dt = total.saturating_sub(pt).max(1) as f32;
            (1.0 - idle.saturating_sub(pi) as f32 / dt) * 100.0
        });
        self.prev = Some((total, idle));
        r.map(|v| v.clamp(0.0, 100.0))
    }
}

fn read_load() -> [f64; 3] {
    let s = fs::read_to_string("/proc/loadavg").unwrap_or_default();
    let mut it = s.split_whitespace().filter_map(|x| x.parse().ok());
    [
        it.next().unwrap_or(0.0),
        it.next().unwrap_or(0.0),
        it.next().unwrap_or(0.0),
    ]
}

pub fn run() {
    if is_running() {
        eprintln!("taskman: already in the top bar");
        return;
    }
    let ncpu = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let temp_path = sys::find_cpu_temp_sensor();
    let mut meter = CpuMeter { prev: None };
    meter.sample();

    let tray = TaskTray {
        stats: Stats::default(),
        mode: load_mode(),
        icon: tray_icon(),
    };
    let handle = match tray.spawn() {
        Ok(h) => h,
        Err(e) => {
            eprintln!("taskman: cannot add the top-bar item: {e}");
            std::process::exit(1);
        }
    };
    loop {
        std::thread::sleep(PERIOD);
        let stats = Stats {
            cpu: meter.sample().unwrap_or(0.0),
            freq_mhz: sys::read_cpu_freq(ncpu),
            temp: temp_path.as_ref().and_then(sys::read_num::<f32>).map(|m| m / 1000.0),
            mem: sys::read_meminfo(),
            load: read_load(),
            ready: true,
        };
        if handle.update(|t| t.stats = stats).is_none() {
            break; // service stopped
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        let mut t = TaskTray {
            stats: Stats {
                cpu: 12.4,
                temp: Some(65.2),
                mem: MemInfo {
                    total: 32 << 30,
                    used: 8 << 30,
                    ..Default::default()
                },
                ready: true,
                ..Default::default()
            },
            mode: 0,
            icon: Vec::new(),
        };
        assert_eq!(t.label(), "CPU 12% · RAM 25%");
        t.mode = 1;
        assert_eq!(t.label(), "CPU 12% · RAM 8.0 GiB");
        t.mode = 2;
        assert_eq!(t.label(), "CPU 12% · RAM 25% · 65 °C");
        t.mode = 3;
        assert_eq!(t.label(), "12% · 25%");
        assert_eq!(tray_icon()[0].data.len(), 128 * 128 * 4);
        // The test binary does not handle SIGUSR1; pid 1 is never ours to check either way.
        assert!(!catches_sigusr1(std::process::id() as i32));
    }
}
