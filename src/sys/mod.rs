//! Data collection straight from `/proc` and `/sys` (Linux only).
//!
//! A [`Monitor`] runs a sampler on a background thread and sends a fresh
//! [`Snapshot`] to the UI on every tick.

pub mod actions;
pub mod details;
pub mod gpu;
pub mod services;
pub mod startup;

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Public data types
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ProcInfo {
    pub pid: i32,
    pub ppid: i32,
    pub name: String,
    pub cmdline: String,
    pub user: String,
    pub uid: u32,
    pub state: char,
    pub threads: u32,
    pub nice: i32,
    /// Share of the whole machine (all cores = 100 %).
    pub cpu: f32,
    /// Private resident memory (RSS minus shared pages), bytes.
    pub mem: u64,
    pub rss: u64,
    /// Bytes per second; `None` when `/proc/<pid>/io` is not readable.
    pub read_rate: Option<f64>,
    pub write_rate: Option<f64>,
    /// Seconds since boot.
    pub start_time: f64,
    pub kernel_thread: bool,
    /// Executable path ("" when not readable).
    pub exe: String,
    /// Desktop app id from the systemd scope GNOME launched it in (`app-gnome-<id>-<n>.scope`).
    pub app_scope: Option<String>,
    /// Busiest GPU engine use, %; dedicated GPU memory; "GPU 0 - 3D".
    pub gpu: Option<f32>,
    pub gpu_mem: Option<u64>,
    pub gpu_engine: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct MemInfo {
    pub total: u64,
    pub available: u64,
    pub used: u64,
    pub free: u64,
    pub cached: u64,
    pub buffers: u64,
    pub shmem: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

#[derive(Clone, Debug)]
pub struct NetIf {
    pub name: String,
    pub rx_rate: f64,
    pub tx_rate: f64,
    pub rx_total: u64,
    pub tx_total: u64,
    pub ipv4: Option<String>,
    /// Container / VM plumbing (docker bridges, veth pairs…), hidden by default.
    pub plumbing: bool,
}

#[derive(Clone, Debug)]
pub struct DiskIo {
    pub name: String,
    pub model: String,
    pub size: u64,
    pub read_rate: f64,
    pub write_rate: f64,
    pub read_total: u64,
    pub write_total: u64,
    /// Percentage of time the device had I/O in flight.
    pub busy: f32,
}

#[derive(Clone, Debug)]
pub struct FsInfo {
    pub device: String,
    pub mount: String,
    pub fstype: String,
    pub total: u64,
    pub used: u64,
    pub avail: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub procs: Vec<ProcInfo>,
    pub cpu_total: f32,
    pub cpu_cores: Vec<f32>,
    /// Average current frequency in MHz (0 when unknown).
    pub cpu_freq_mhz: f32,
    pub cpu_temp: Option<f32>,
    pub mem: MemInfo,
    pub nets: Vec<NetIf>,
    pub disks: Vec<DiskIo>,
    pub filesystems: Vec<FsInfo>,
    pub gpus: Vec<gpu::GpuInfo>,
    pub load: [f32; 3],
    pub uptime: f64,
    pub threads: u32,
    pub running: u32,
}

#[derive(Clone, Debug, Default)]
pub struct StaticInfo {
    pub cpu_model: String,
    pub logical_cpus: usize,
    pub physical_cores: usize,
    pub sockets: usize,
    pub cpu_max_mhz: f32,
    pub hostname: String,
    pub kernel: String,
    pub os_name: String,
    pub my_uid: u32,
    pub boot_time: u64,
    pub clk_tck: f64,
}

// ---------------------------------------------------------------------------
// Monitor: background sampler thread
// ---------------------------------------------------------------------------

pub enum Cmd {
    RefreshNow,
    SetInterval(Duration),
    SetPaused(bool),
}

pub struct Monitor {
    pub info: StaticInfo,
    rx: Receiver<Snapshot>,
    cmd: Sender<Cmd>,
}

impl Monitor {
    pub fn start(interval: Duration, on_sample: impl Fn() + Send + 'static) -> Self {
        let info = read_static_info();
        let (tx, rx) = mpsc::channel();
        let (cmd, cmd_rx) = mpsc::channel::<Cmd>();
        let thread_info = info.clone();
        std::thread::Builder::new()
            .name("sampler".into())
            .spawn(move || {
                let mut sampler = Sampler::new(thread_info);
                let mut interval = interval;
                let mut paused = false;
                loop {
                    if tx.send(sampler.sample()).is_err() {
                        return;
                    }
                    on_sample();
                    // Wait for the next tick, or a command.
                    loop {
                        let msg = if paused {
                            cmd_rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
                        } else {
                            cmd_rx.recv_timeout(interval)
                        };
                        match msg {
                            Ok(Cmd::RefreshNow) | Err(RecvTimeoutError::Timeout) => break,
                            Ok(Cmd::SetInterval(d)) => interval = d,
                            Ok(Cmd::SetPaused(p)) => {
                                paused = p;
                                if !p {
                                    break;
                                }
                            }
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                }
            })
            .expect("spawn sampler thread");
        Monitor { info, rx, cmd }
    }

    /// All snapshots received since the last call, oldest first.
    pub fn drain(&self) -> Vec<Snapshot> {
        self.rx.try_iter().collect()
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.cmd.send(cmd);
    }
}

// ---------------------------------------------------------------------------
// Sampler
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct CpuTimes {
    total: u64,
    idle: u64,
}

struct PrevProc {
    start_ticks: u64,
    cpu_ticks: u64,
    io: Option<(u64, u64)>,
}

/// Fields that do not change during a process's life (cached by pid + start time).
struct CachedProc {
    start_ticks: u64,
    name: String,
    cmdline: String,
    uid: u32,
    exe: String,
    app_scope: Option<String>,
}

struct Sampler {
    info: StaticInfo,
    page_size: u64,
    last: Option<Instant>,
    prev_cpu: Vec<CpuTimes>,
    prev_procs: HashMap<i32, PrevProc>,
    cache: HashMap<i32, CachedProc>,
    prev_net: HashMap<String, (u64, u64)>,
    prev_disk: HashMap<String, (u64, u64, u64)>,
    users: HashMap<u32, String>,
    users_loaded: Instant,
    temp_path: Option<PathBuf>,
    disk_meta: HashMap<String, (String, u64)>,
    gpu: gpu::GpuSampler,
}

impl Sampler {
    fn new(info: StaticInfo) -> Self {
        Sampler {
            info,
            page_size: unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(1) as u64,
            last: None,
            prev_cpu: Vec::new(),
            prev_procs: HashMap::new(),
            cache: HashMap::new(),
            prev_net: HashMap::new(),
            prev_disk: HashMap::new(),
            users: read_users(),
            users_loaded: Instant::now(),
            temp_path: find_cpu_temp_sensor(),
            disk_meta: HashMap::new(),
            gpu: gpu::GpuSampler::new(),
        }
    }

    fn sample(&mut self) -> Snapshot {
        let now = Instant::now();
        let dt = self.last.map(|t| now.duration_since(t).as_secs_f64()).unwrap_or(0.0);
        self.last = Some(now);

        let mut snap = Snapshot::default();
        self.sample_cpu(&mut snap);
        snap.mem = read_meminfo();
        self.sample_procs(&mut snap, dt);
        snap.gpus = self.gpu.sample(dt, &mut snap.procs, self.info.my_uid);
        self.sample_net(&mut snap, dt);
        self.sample_disks(&mut snap, dt);
        snap.filesystems = read_filesystems();
        snap.cpu_freq_mhz = read_cpu_freq(self.info.logical_cpus);
        snap.cpu_temp = self.temp_path.as_ref().and_then(read_num::<f32>).map(|t| t / 1000.0);

        if let Ok(s) = fs::read_to_string("/proc/loadavg") {
            let mut it = s.split_whitespace();
            for slot in snap.load.iter_mut() {
                *slot = it.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
            }
        }
        snap.uptime = fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| s.split_whitespace().next()?.parse().ok())
            .unwrap_or(0.0);
        snap
    }

    fn sample_cpu(&mut self, snap: &mut Snapshot) {
        let Ok(stat) = fs::read_to_string("/proc/stat") else {
            return;
        };
        let mut times = Vec::new();
        for line in stat.lines() {
            if !line.starts_with("cpu") {
                if let Some(v) = line.strip_prefix("procs_running") {
                    snap.running = v.trim().parse().unwrap_or(0);
                }
                continue;
            }
            let v: Vec<u64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
            if v.len() < 4 {
                continue;
            }
            // user nice system idle iowait irq softirq steal (guest is already in user)
            let total: u64 = v.iter().take(8).sum();
            let idle = v[3] + v.get(4).copied().unwrap_or(0);
            times.push(CpuTimes { total, idle });
        }
        let usage = |cur: CpuTimes, prev: CpuTimes| -> f32 {
            let dt = cur.total.saturating_sub(prev.total);
            if dt == 0 {
                return 0.0;
            }
            let di = cur.idle.saturating_sub(prev.idle);
            (100.0 * (1.0 - di as f64 / dt as f64)).clamp(0.0, 100.0) as f32
        };
        if self.prev_cpu.len() == times.len() && !times.is_empty() {
            snap.cpu_total = usage(times[0], self.prev_cpu[0]);
            snap.cpu_cores = times[1..]
                .iter()
                .zip(&self.prev_cpu[1..])
                .map(|(c, p)| usage(*c, *p))
                .collect();
        } else {
            snap.cpu_cores = vec![0.0; times.len().saturating_sub(1)];
        }
        self.prev_cpu = times;
    }

    fn sample_procs(&mut self, snap: &mut Snapshot, dt: f64) {
        let Ok(dir) = fs::read_dir("/proc") else {
            return;
        };
        let ncpu = self.info.logical_cpus.max(1) as f64;
        let tck = self.info.clk_tck;
        let mut next_prev = HashMap::with_capacity(self.prev_procs.len());
        let mut seen = Vec::new();
        let mut unknown_user = false;

        for entry in dir.flatten() {
            let fname = entry.file_name();
            let Some(pid) = fname.to_str().and_then(|s| s.parse::<i32>().ok()) else {
                continue;
            };
            let base = entry.path();
            let Ok(stat) = fs::read_to_string(base.join("stat")) else {
                continue;
            };
            let Some(st) = parse_stat(&stat) else {
                continue;
            };

            // Static fields, cached per (pid, start time).
            let cached = match self.cache.get(&pid) {
                Some(c) if c.start_ticks == st.start_ticks => c,
                _ => {
                    let uid = fs::metadata(&base).map(|m| m.uid()).unwrap_or(0);
                    let raw = fs::read(base.join("cmdline")).unwrap_or_default();
                    let args: Vec<String> = raw
                        .split(|b| *b == 0)
                        .filter(|a| !a.is_empty())
                        .map(|a| String::from_utf8_lossy(a).into_owned())
                        .collect();
                    let name = pick_name(&st.comm, args.first().map(String::as_str));
                    self.cache.insert(
                        pid,
                        CachedProc {
                            start_ticks: st.start_ticks,
                            name,
                            cmdline: args.join(" "),
                            uid,
                            exe: fs::read_link(base.join("exe"))
                                .map(|p| p.to_string_lossy().into_owned())
                                .unwrap_or_default(),
                            app_scope: fs::read_to_string(base.join("cgroup")).ok().and_then(|c| app_scope(&c)),
                        },
                    );
                    &self.cache[&pid]
                }
            };

            let io = read_proc_io(&base);
            let prev = self.prev_procs.get(&pid).filter(|p| p.start_ticks == st.start_ticks);
            let cpu_ticks = st.utime + st.stime;
            let cpu = match prev {
                Some(p) if dt > 0.0 => {
                    (cpu_ticks.saturating_sub(p.cpu_ticks) as f64 / tck / dt * 100.0 / ncpu).min(100.0) as f32
                }
                _ => 0.0,
            };
            let (read_rate, write_rate) = match (io, prev.and_then(|p| p.io)) {
                (Some((r, w)), Some((pr, pw))) if dt > 0.0 => (
                    Some(r.saturating_sub(pr) as f64 / dt),
                    Some(w.saturating_sub(pw) as f64 / dt),
                ),
                (Some(_), _) => (Some(0.0), Some(0.0)),
                _ => (None, None),
            };
            next_prev.insert(
                pid,
                PrevProc {
                    start_ticks: st.start_ticks,
                    cpu_ticks,
                    io,
                },
            );

            let (rss, shared) = fs::read_to_string(base.join("statm"))
                .ok()
                .map(|s| {
                    let v: Vec<u64> = s.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                    (v.get(1).copied().unwrap_or(0), v.get(2).copied().unwrap_or(0))
                })
                .unwrap_or((0, 0));

            let user = match self.users.get(&cached.uid) {
                Some(u) => u.clone(),
                None => {
                    unknown_user = true;
                    cached.uid.to_string()
                }
            };
            let kernel_thread = pid == 2 || st.ppid == 2;
            snap.threads += st.threads;
            seen.push(pid);
            snap.procs.push(ProcInfo {
                pid,
                ppid: st.ppid,
                name: if kernel_thread {
                    st.comm.clone()
                } else {
                    cached.name.clone()
                },
                cmdline: cached.cmdline.clone(),
                user,
                uid: cached.uid,
                state: st.state,
                threads: st.threads,
                nice: st.nice,
                cpu,
                mem: rss.saturating_sub(shared) * self.page_size,
                rss: rss * self.page_size,
                read_rate,
                write_rate,
                start_time: st.start_ticks as f64 / tck,
                kernel_thread,
                exe: cached.exe.clone(),
                app_scope: cached.app_scope.clone(),
                gpu: None,
                gpu_mem: None,
                gpu_engine: None,
            });
        }
        self.prev_procs = next_prev;
        let alive: std::collections::HashSet<i32> = seen.into_iter().collect();
        self.cache.retain(|pid, _| alive.contains(pid));
        if unknown_user && self.users_loaded.elapsed() > Duration::from_secs(10) {
            self.users = read_users();
            self.users_loaded = Instant::now();
        }
    }

    fn sample_net(&mut self, snap: &mut Snapshot, dt: f64) {
        let Ok(s) = fs::read_to_string("/proc/net/dev") else {
            return;
        };
        let addrs = ipv4_addrs();
        let mut next = HashMap::new();
        for line in s.lines().skip(2) {
            let Some((name, rest)) = line.split_once(':') else {
                continue;
            };
            let name = name.trim().to_string();
            if name == "lo" {
                continue;
            }
            let v: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            if v.len() < 9 {
                continue;
            }
            let (rx, tx) = (v[0], v[8]);
            let (rx_rate, tx_rate) = match self.prev_net.get(&name) {
                Some(&(prx, ptx)) if dt > 0.0 => {
                    (rx.saturating_sub(prx) as f64 / dt, tx.saturating_sub(ptx) as f64 / dt)
                }
                _ => (0.0, 0.0),
            };
            next.insert(name.clone(), (rx, tx));
            snap.nets.push(NetIf {
                ipv4: addrs.get(&name).cloned(),
                plumbing: is_plumbing_if(&name),
                name,
                rx_rate,
                tx_rate,
                rx_total: rx,
                tx_total: tx,
            });
        }
        // Physical interfaces first, then VPNs, then container plumbing.
        snap.nets
            .sort_by_key(|n| (n.plumbing, is_tunnel_if(&n.name), n.name.clone()));
        self.prev_net = next;
    }

    fn sample_disks(&mut self, snap: &mut Snapshot, dt: f64) {
        let Ok(s) = fs::read_to_string("/proc/diskstats") else {
            return;
        };
        let mut next = HashMap::new();
        for line in s.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 14 {
                continue;
            }
            let name = f[2];
            if !is_whole_disk(name) {
                continue;
            }
            let num = |i: usize| f[i].parse::<u64>().unwrap_or(0);
            let (rd, wr, ticks) = (num(5) * 512, num(9) * 512, num(12));
            let meta = self
                .disk_meta
                .entry(name.to_string())
                .or_insert_with(|| disk_meta(name));
            if meta.1 == 0 {
                continue;
            }
            let (read_rate, write_rate, busy) = match self.prev_disk.get(name) {
                Some(&(pr, pw, pt)) if dt > 0.0 => (
                    rd.saturating_sub(pr) as f64 / dt,
                    wr.saturating_sub(pw) as f64 / dt,
                    (ticks.saturating_sub(pt) as f64 / (dt * 10.0)).min(100.0) as f32,
                ),
                _ => (0.0, 0.0, 0.0),
            };
            next.insert(name.to_string(), (rd, wr, ticks));
            snap.disks.push(DiskIo {
                name: name.to_string(),
                model: meta.0.clone(),
                size: meta.1,
                read_rate,
                write_rate,
                read_total: rd,
                write_total: wr,
                busy,
            });
        }
        self.prev_disk = next;
    }
}

// ---------------------------------------------------------------------------
// Parsing helpers
// ---------------------------------------------------------------------------

struct Stat {
    comm: String,
    state: char,
    ppid: i32,
    utime: u64,
    stime: u64,
    nice: i32,
    threads: u32,
    start_ticks: u64,
}

fn parse_stat(s: &str) -> Option<Stat> {
    // comm is wrapped in parens and may itself contain spaces or parens.
    let open = s.find('(')?;
    let close = s.rfind(')')?;
    let comm = s[open + 1..close].to_string();
    let f: Vec<&str> = s[close + 1..].split_whitespace().collect();
    if f.len() < 20 {
        return None;
    }
    Some(Stat {
        comm,
        state: f[0].chars().next().unwrap_or('?'),
        ppid: f[1].parse().ok()?,
        utime: f[11].parse().ok()?,
        stime: f[12].parse().ok()?,
        nice: f[16].parse().ok()?,
        threads: f[17].parse().ok()?,
        start_ticks: f[19].parse().ok()?,
    })
}

/// `comm` is truncated to 15 bytes; prefer the executable name from argv[0] when it extends it.
fn pick_name(comm: &str, argv0: Option<&str>) -> String {
    if let Some(a) = argv0 {
        let first = a.split(' ').next().unwrap_or(a);
        let base = first.rsplit('/').next().unwrap_or(first);
        if !base.is_empty() && base.starts_with(comm) && base.len() > comm.len() {
            return base.to_string();
        }
    }
    comm.to_string()
}

fn read_proc_io(base: &Path) -> Option<(u64, u64)> {
    let s = fs::read_to_string(base.join("io")).ok()?;
    let mut r = None;
    let mut w = None;
    for line in s.lines() {
        if let Some(v) = line.strip_prefix("read_bytes:") {
            r = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("write_bytes:") {
            w = v.trim().parse().ok();
        }
    }
    Some((r?, w?))
}

pub(crate) fn read_num<T: std::str::FromStr>(p: impl AsRef<Path>) -> Option<T> {
    fs::read_to_string(p).ok()?.trim().parse().ok()
}

pub fn read_meminfo() -> MemInfo {
    let Ok(s) = fs::read_to_string("/proc/meminfo") else {
        return MemInfo::default();
    };
    let mut kv = HashMap::new();
    for line in s.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let n: u64 = v.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0);
            kv.insert(k.to_string(), n * 1024);
        }
    }
    let g = |k: &str| kv.get(k).copied().unwrap_or(0);
    let total = g("MemTotal");
    let available = g("MemAvailable");
    let shmem = g("Shmem");
    MemInfo {
        total,
        available,
        used: total.saturating_sub(available),
        free: g("MemFree"),
        cached: (g("Cached") + g("SReclaimable")).saturating_sub(shmem),
        buffers: g("Buffers"),
        shmem,
        swap_total: g("SwapTotal"),
        swap_used: g("SwapTotal").saturating_sub(g("SwapFree")),
    }
}

fn read_users() -> HashMap<u32, String> {
    let mut m = HashMap::new();
    if let Ok(s) = fs::read_to_string("/etc/passwd") {
        for line in s.lines() {
            let f: Vec<&str> = line.split(':').collect();
            if f.len() > 2
                && let Ok(uid) = f[2].parse()
            {
                m.insert(uid, f[0].to_string());
            }
        }
    }
    m
}

pub(crate) fn read_cpu_freq(n: usize) -> f32 {
    let mut sum = 0.0;
    let mut cnt = 0;
    for i in 0..n {
        if let Some(khz) = read_num::<f32>(format!("/sys/devices/system/cpu/cpu{i}/cpufreq/scaling_cur_freq")) {
            sum += khz / 1000.0;
            cnt += 1;
        }
    }
    if cnt > 0 {
        return sum / cnt as f32;
    }
    // Fallback: /proc/cpuinfo "cpu MHz".
    let Ok(s) = fs::read_to_string("/proc/cpuinfo") else {
        return 0.0;
    };
    let v: Vec<f32> = s
        .lines()
        .filter(|l| l.starts_with("cpu MHz"))
        .filter_map(|l| l.split(':').nth(1)?.trim().parse().ok())
        .collect();
    if v.is_empty() {
        0.0
    } else {
        v.iter().sum::<f32>() / v.len() as f32
    }
}

pub(crate) fn find_cpu_temp_sensor() -> Option<PathBuf> {
    if let Ok(dir) = fs::read_dir("/sys/class/hwmon") {
        let mut hw: Vec<PathBuf> = dir.flatten().map(|e| e.path()).collect();
        hw.sort();
        for p in &hw {
            let name = fs::read_to_string(p.join("name")).unwrap_or_default();
            if matches!(
                name.trim(),
                "coretemp" | "k10temp" | "zenpower" | "cpu_thermal" | "soc_thermal"
            ) {
                let t = p.join("temp1_input");
                if t.exists() {
                    return Some(t);
                }
            }
        }
    }
    if let Ok(dir) = fs::read_dir("/sys/class/thermal") {
        let mut zones: Vec<PathBuf> = dir.flatten().map(|e| e.path()).collect();
        zones.sort();
        for z in &zones {
            let ty = fs::read_to_string(z.join("type")).unwrap_or_default();
            if matches!(ty.trim(), "x86_pkg_temp" | "cpu-thermal" | "TCPU") {
                return Some(z.join("temp"));
            }
        }
    }
    None
}

fn is_whole_disk(name: &str) -> bool {
    if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram") || name.starts_with("sr") {
        return false;
    }
    Path::new("/sys/block").join(name).exists()
}

fn disk_meta(name: &str) -> (String, u64) {
    let base = Path::new("/sys/block").join(name);
    let size = read_num::<u64>(base.join("size")).unwrap_or(0) * 512;
    let model = fs::read_to_string(base.join("device/model"))
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            // device-mapper volumes (LVM, LUKS) have a friendly name.
            fs::read_to_string(base.join("dm/name"))
                .ok()
                .map(|s| s.trim().to_string())
        })
        .unwrap_or_default();
    (model, size)
}

fn is_plumbing_if(name: &str) -> bool {
    [
        "docker", "veth", "br-", "virbr", "vnet", "cni", "flannel", "cali", "lxc", "lxd",
    ]
    .iter()
    .any(|p| name.starts_with(p))
}

fn is_tunnel_if(name: &str) -> bool {
    ["tun", "tap", "wg", "zt", "tailscale", "ppp"]
        .iter()
        .any(|p| name.starts_with(p))
}

/// First IPv4 address of every interface, via getifaddrs(3).
fn ipv4_addrs() -> HashMap<String, String> {
    let mut out = HashMap::new();
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 {
            return out;
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_addr.is_null() && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET {
                let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                let ip = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                out.entry(name).or_insert_with(|| ip.to_string());
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
    }
    out
}

/// Desktop app id from a process's cgroup, when GNOME (or another launcher) started it in its
/// own scope: `…/app-gnome-org.gnome.Nautilus-1234.scope`, `app-flatpak-com.spotify.Client-9.scope`,
/// `app-gnome-google\x2dchrome-4352.scope` (systemd escapes '-' as `\x2d`).
fn app_scope(cgroup: &str) -> Option<String> {
    let line = cgroup
        .lines()
        .find(|l| l.starts_with("0::"))
        .or_else(|| cgroup.lines().next())?;
    let unit = line.rsplit('/').find(|seg| seg.starts_with("app-"))?;
    let body = unit.strip_suffix(".scope").or_else(|| unit.strip_suffix(".service"))?;
    let body = body.strip_prefix("app-")?;
    let body = ["gnome-", "flatpak-", "kde-", "dbus\x2d:", "dbus-:"]
        .iter()
        .find_map(|p| body.strip_prefix(p))
        .unwrap_or(body);
    // Trailing "-<number>" (scope) or "@<instance>" (service).
    let body = body.split('@').next().unwrap_or(body);
    let body = match body.rsplit_once('-') {
        Some((head, tail)) if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) => head,
        _ => body,
    };
    let id = unescape_systemd(body);
    if id.is_empty() { None } else { Some(id) }
}

fn unescape_systemd(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 3 < b.len()
            && b[i + 1] == b'x'
            && let Ok(v) = u8::from_str_radix(&s[i + 2..i + 4], 16)
        {
            out.push(v as char);
            i += 4;
            continue;
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

/// Decode the octal escapes (`\040` = space) used in /proc/mounts.
fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            let v = (b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0');
            out.push(v);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn read_filesystems() -> Vec<FsInfo> {
    let Ok(s) = fs::read_to_string("/proc/mounts") else {
        return Vec::new();
    };
    let mut out: Vec<FsInfo> = Vec::new();
    for line in s.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 3 {
            continue;
        }
        let (device, mount, fstype) = (unescape_mount(f[0]), unescape_mount(f[1]), f[2].to_string());
        if !device.starts_with("/dev/") || fstype == "squashfs" || device.starts_with("/dev/loop") {
            continue;
        }
        if out.iter().any(|x| x.device == device) {
            continue; // bind mount / btrfs subvolume of a device already listed
        }
        let Ok(c) = std::ffi::CString::new(mount.as_str()) else {
            continue;
        };
        let mut vfs: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut vfs) } != 0 {
            continue;
        }
        let bs = vfs.f_frsize as u64;
        let total = vfs.f_blocks as u64 * bs;
        if total == 0 {
            continue;
        }
        let free = vfs.f_bfree as u64 * bs;
        out.push(FsInfo {
            device,
            mount,
            fstype,
            total,
            used: total.saturating_sub(free),
            avail: vfs.f_bavail as u64 * bs,
        });
    }
    out
}

fn read_static_info() -> StaticInfo {
    let cpuinfo = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let mut model = String::new();
    let mut cores = std::collections::HashSet::new();
    let mut sockets = std::collections::HashSet::new();
    let mut phys = String::new();
    for line in cpuinfo.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "model name" | "Model" if model.is_empty() => model = v.to_string(),
            "physical id" => {
                phys = v.to_string();
                sockets.insert(v.to_string());
            }
            "core id" => {
                cores.insert((phys.clone(), v.to_string()));
            }
            _ => {}
        }
    }
    let stat = fs::read_to_string("/proc/stat").unwrap_or_default();
    let logical = stat
        .lines()
        .filter(|l| l.starts_with("cpu") && l.as_bytes().get(3).is_some_and(|c| c.is_ascii_digit()))
        .count()
        .max(1);
    let boot_time = stat
        .lines()
        .find_map(|l| l.strip_prefix("btime "))
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    let os_name = fs::read_to_string("/etc/os-release")
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))
        .map(|v| v.trim_matches('"').to_string())
        .unwrap_or_else(|| "Linux".into());
    StaticInfo {
        cpu_model: model,
        logical_cpus: logical,
        physical_cores: if cores.is_empty() { logical } else { cores.len() },
        sockets: sockets.len().max(1),
        cpu_max_mhz: read_num::<f32>("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq")
            .map(|k| k / 1000.0)
            .unwrap_or(0.0),
        hostname: fs::read_to_string("/proc/sys/kernel/hostname")
            .unwrap_or_default()
            .trim()
            .to_string(),
        kernel: fs::read_to_string("/proc/sys/kernel/osrelease")
            .unwrap_or_default()
            .trim()
            .to_string(),
        os_name,
        my_uid: unsafe { libc::getuid() },
        boot_time,
        clk_tck: (unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1)) as f64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_with_parens_in_comm() {
        let s = "1234 (weird) name)) S 1 1234 1234 0 -1 4194560 100 0 0 0 50 25 0 0 20 0 3 0 9999 1000 200 18446744073709551615";
        let st = parse_stat(s).unwrap();
        assert_eq!(st.comm, "weird) name)");
        assert_eq!(st.state, 'S');
        assert_eq!(st.ppid, 1);
        assert_eq!(st.utime, 50);
        assert_eq!(st.stime, 25);
        assert_eq!(st.nice, 0);
        assert_eq!(st.threads, 3);
        assert_eq!(st.start_ticks, 9999);
    }

    #[test]
    fn name_from_argv() {
        assert_eq!(
            pick_name("gnome-shell-cal", Some("/usr/libexec/gnome-shell-calendar-server")),
            "gnome-shell-calendar-server"
        );
        assert_eq!(pick_name("bash", Some("-bash")), "bash");
        assert_eq!(pick_name("kworker/0:1", None), "kworker/0:1");
    }

    #[test]
    fn scope_to_app_id() {
        let c = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-gnome-google\\x2dchrome-4352.scope\n";
        assert_eq!(app_scope(c).as_deref(), Some("google-chrome"));
        let c = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-gnome-slack_slack-5005.scope";
        assert_eq!(app_scope(c).as_deref(), Some("slack_slack"));
        let c = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-flatpak-com.spotify.Client-99.scope";
        assert_eq!(app_scope(c).as_deref(), Some("com.spotify.Client"));
        assert_eq!(app_scope("0::/system.slice/cron.service"), None);
    }

    #[test]
    fn mount_unescape() {
        assert_eq!(unescape_mount("/media/a\\040b"), "/media/a b");
    }

    #[test]
    fn sampler_runs() {
        let mut s = Sampler::new(read_static_info());
        s.sample();
        std::thread::sleep(Duration::from_millis(200));
        let snap = s.sample();
        assert!(!snap.procs.is_empty());
        assert!(snap.mem.total > 0);
        assert!(snap.procs.iter().any(|p| p.pid == std::process::id() as i32));
    }
}

#[cfg(test)]
mod gpu_probe {
    use super::*;

    /// Manual check: `cargo test --release gpu_probe -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn gpu_probe() {
        let mut s = Sampler::new(read_static_info());
        let ticks: usize = std::env::var("TICKS").ok().and_then(|v| v.parse().ok()).unwrap_or(6);
        for i in 0..ticks {
            let rs = fs::read_to_string("/sys/bus/pci/devices/0000:01:00.0/power/runtime_status").unwrap_or_default();
            println!("-- tick {i} nvidia runtime_status={}", rs.trim());
            let t = Instant::now();
            let snap = s.sample();
            let took = t.elapsed();
            for g in &snap.gpus {
                println!(
                    "tick {i} ({took:?}) GPU{} {} [{:?}] util={:?} engines={:?} mem={:?}/{:?} shared={:?} clk={:?}/{:?} temp={:?} pwr={:?}",
                    g.index,
                    g.name,
                    g.state,
                    g.util,
                    g.engines,
                    g.mem_used,
                    g.mem_total,
                    g.shared_used,
                    g.clock_mhz,
                    g.max_clock_mhz,
                    g.temp,
                    g.power_w
                );
            }
            let mut top: Vec<&ProcInfo> = snap.procs.iter().filter(|p| p.gpu.is_some()).collect();
            top.sort_by(|a, b| b.gpu.unwrap().total_cmp(&a.gpu.unwrap()));
            for p in top.iter().take(4) {
                println!(
                    "    {} {} gpu={:?} {:?} mem={:?} scope={:?}",
                    p.pid, p.name, p.gpu, p.gpu_engine, p.gpu_mem, p.app_scope
                );
            }
            std::thread::sleep(Duration::from_millis(1000));
        }
        println!(
            "nvidia runtime_status: {:?}",
            fs::read_to_string("/sys/bus/pci/devices/0000:01:00.0/power/runtime_status")
        );
    }
}

#[cfg(test)]
mod app_probe {
    use super::*;

    /// Manual check: `cargo test --release app_probe -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn app_probe() {
        let t = Instant::now();
        let idx = crate::apps::AppIndex::build();
        println!("index: {} entries in {:?}", idx.entries.len(), t.elapsed());
        let mut s = Sampler::new(read_static_info());
        let snap = s.sample();
        let mut seen = std::collections::HashSet::new();
        let (mut hit, mut total) = (0, 0);
        for p in snap.procs.iter().filter(|p| !p.kernel_thread && p.uid == s.info.my_uid) {
            if !seen.insert(p.name.clone()) {
                continue;
            }
            total += 1;
            let m = idx.match_process(&p.name, &p.exe, &p.cmdline, p.app_scope.as_deref());
            let icon = m.and_then(|e| e.icon.as_deref()).and_then(|i| idx.icon_path(i));
            if m.is_some() {
                hit += 1;
            }
            println!(
                "{:<28} -> {:<32} {}",
                p.name,
                m.map(|e| e.name.as_str()).unwrap_or("-"),
                icon.map(|p| p.display().to_string()).unwrap_or_default()
            );
        }
        println!("matched {hit}/{total} distinct own process names");
    }
}
