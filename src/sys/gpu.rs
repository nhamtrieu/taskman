//! GPU monitoring.
//!
//! - NVIDIA: NVML, loaded at run time (`nvml-wrapper`), so machines without the driver still work.
//! - Intel / AMD (and any driver that implements it): per-client engine time from DRM `fdinfo`
//!   (`/proc/<pid>/fdinfo/<fd>`), plus sysfs for clocks, VRAM, temperature and power.
//!
//! Laptop discrete GPUs power down when idle (`power/runtime_status` = `suspended`). Any NVML
//! call wakes the GPU and keeps it awake, so the sampler never touches a sleeping GPU, and lets
//! go of NVML after a stretch of zero load so the GPU can go back to sleep.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nvml_wrapper::Nvml;
use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};
use nvml_wrapper::enums::device::UsedGpuMemory;

use super::ProcInfo;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Vendor {
    Nvidia,
    Intel,
    Amd,
    #[default]
    Other,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum GpuState {
    #[default]
    Active,
    /// Runtime-suspended by the kernel (power saving): not queried.
    Sleeping,
    /// Awake but idle; polling paused so it can power down.
    Idle,
    Error(String),
}

#[derive(Clone, Debug, Default)]
pub struct GpuInfo {
    pub index: usize,
    pub pdev: String,
    pub vendor: Vendor,
    pub name: String,
    pub driver: String,
    pub state: GpuState,
    /// Busiest engine, %.
    pub util: Option<f32>,
    /// (engine, %), e.g. ("3D", 12.0), ("Video Decode", 0.0).
    pub engines: Vec<(String, f32)>,
    /// Dedicated (VRAM) memory.
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    /// System memory used by GPU clients (integrated GPUs).
    pub shared_used: Option<u64>,
    pub temp: Option<f32>,
    pub power_w: Option<f32>,
    pub power_limit_w: Option<f32>,
    pub clock_mhz: Option<u32>,
    pub max_clock_mhz: Option<u32>,
    pub mem_clock_mhz: Option<u32>,
    pub fan: Option<u32>,
    pub driver_version: Option<String>,
}

struct Dev {
    card: PathBuf,
    sysfs: PathBuf,
    pdev: String,
    vendor: Vendor,
    driver: String,
    pci_name: String,
    nv_index: Option<u32>,
    nv_idle_ticks: u32,
    nv_backoff_until: Option<Instant>,
    nv_static: Option<(String, Option<u64>, Option<f32>)>,
}

#[derive(Default)]
struct ClientPrev {
    /// engine → (busy ns or cycles, total cycles when the driver reports cycles)
    engines: HashMap<String, (u64, Option<u64>)>,
}

pub struct GpuSampler {
    devs: Vec<Dev>,
    nvml: Option<Nvml>,
    nvml_error: Option<String>,
    nv_last_ts: u64,
    drm_fds: HashMap<i32, Vec<u32>>,
    last_scan: Option<Instant>,
    prev_clients: HashMap<(String, u64), ClientPrev>,
    root: bool,
}

/// Polls with zero load before NVML is released, and how long to stay away afterwards.
const NV_IDLE_TICKS: u32 = 10;
const NV_BACKOFF: Duration = Duration::from_secs(30);

impl GpuSampler {
    pub fn new() -> Self {
        GpuSampler {
            devs: discover(),
            nvml: None,
            nvml_error: None,
            nv_last_ts: 0,
            drm_fds: HashMap::new(),
            last_scan: None,
            prev_clients: HashMap::new(),
            root: unsafe { libc::geteuid() } == 0,
        }
    }

    /// One reading of every GPU. Also fills `gpu`, `gpu_mem` and `gpu_engine` of `procs`.
    pub fn sample(&mut self, dt: f64, procs: &mut [ProcInfo], my_uid: u32) -> Vec<GpuInfo> {
        if self.devs.is_empty() {
            return Vec::new();
        }
        let by_pid: HashMap<i32, usize> = procs.iter().enumerate().map(|(i, p)| (p.pid, i)).collect();
        let fd = self.sample_fdinfo(dt, procs, &by_pid, my_uid);

        let mut out = Vec::with_capacity(self.devs.len());
        for i in 0..self.devs.len() {
            let mut g = GpuInfo {
                index: i,
                pdev: self.devs[i].pdev.clone(),
                vendor: self.devs[i].vendor,
                name: self.devs[i].pci_name.clone(),
                driver: self.devs[i].driver.clone(),
                // Out-of-tree drivers (nvidia) publish their version here; reading it never wakes the GPU.
                driver_version: fs::read_to_string(format!("/sys/module/{}/version", self.devs[i].driver))
                    .ok()
                    .map(|v| v.trim().to_string()),
                ..Default::default()
            };
            let asleep = runtime_suspended(&self.devs[i].sysfs);
            // DRM fdinfo engines (Intel, AMD, …): reading them never wakes the GPU.
            if let Some(f) = fd.per_dev.get(&g.pdev) {
                let mut engines: Vec<(String, f32)> =
                    f.engines.iter().map(|(k, v)| (k.clone(), v.min(100.0))).collect();
                engines.sort_by_key(|(k, _)| engine_order(k));
                g.util = engines.iter().map(|e| e.1).reduce(f32::max);
                g.engines = engines;
                if f.dedicated > 0 {
                    g.mem_used = Some(f.dedicated);
                }
                if f.shared > 0 {
                    g.shared_used = Some(f.shared);
                }
            }
            match g.vendor {
                Vendor::Nvidia => self.sample_nvidia(i, &mut g, asleep, procs, &by_pid),
                _ if asleep => {
                    g.state = GpuState::Sleeping;
                    g.util = Some(0.0);
                }
                Vendor::Intel => sample_intel(&self.devs[i], &mut g),
                Vendor::Amd => sample_amd(&self.devs[i], &mut g),
                Vendor::Other => {}
            }
            if g.vendor != Vendor::Nvidia && g.state == GpuState::Active {
                sample_hwmon(&self.devs[i].sysfs, &mut g);
                if g.util.is_none() {
                    g.engines.clear();
                }
            }
            out.push(g);
        }

        // Per-process: the engine label names the GPU, like Windows' "GPU 0 - 3D".
        for (pid, (util, dev, engine)) in fd.per_pid {
            if let Some(&i) = by_pid.get(&pid) {
                let p = &mut procs[i];
                if p.gpu.is_none_or(|g| util > g) {
                    p.gpu = Some(util);
                    let idx = self.devs.iter().position(|d| d.pdev == dev).unwrap_or(0);
                    p.gpu_engine = Some(format!("GPU {idx} - {}", engine_label(&engine)));
                }
            }
        }
        out
    }

    fn sample_fdinfo(&mut self, dt: f64, procs: &[ProcInfo], by_pid: &HashMap<i32, usize>, my_uid: u32) -> FdTotals {
        // Which fds point at /dev/dri/*: rescanning every fd of every process is the costly
        // part, so it runs every few seconds; reading the known fds' fdinfo is cheap.
        let rescan = self.last_scan.is_none_or(|t| t.elapsed() > Duration::from_secs(4));
        if rescan {
            self.last_scan = Some(Instant::now());
            self.drm_fds.clear();
            for p in procs {
                if p.kernel_thread || (!self.root && p.uid != my_uid) {
                    continue;
                }
                let Ok(dir) = fs::read_dir(format!("/proc/{}/fd", p.pid)) else {
                    continue;
                };
                let mut fds = Vec::new();
                for e in dir.flatten() {
                    if let Ok(t) = fs::read_link(e.path())
                        && t.as_os_str().as_encoded_bytes().starts_with(b"/dev/dri/")
                        && let Some(n) = e.file_name().to_str().and_then(|s| s.parse().ok())
                    {
                        fds.push(n);
                    }
                }
                if !fds.is_empty() {
                    self.drm_fds.insert(p.pid, fds);
                }
            }
        }

        let mut totals = FdTotals::default();
        let mut seen: HashSet<(String, u64)> = HashSet::new();
        let mut next_prev: HashMap<(String, u64), ClientPrev> = HashMap::new();
        for (&pid, fds) in &self.drm_fds {
            if !by_pid.contains_key(&pid) {
                continue;
            }
            for &fd in fds {
                let Ok(text) = fs::read_to_string(format!("/proc/{pid}/fdinfo/{fd}")) else {
                    continue;
                };
                let Some(c) = parse_fdinfo(&text) else { continue };
                let key = (c.pdev.clone(), c.client_id);
                if !seen.insert(key.clone()) {
                    continue; // same client through another fd
                }
                let dev = totals.per_dev.entry(c.pdev.clone()).or_default();
                dev.dedicated += c.dedicated;
                dev.shared += c.shared;
                let prev = self.prev_clients.remove(&key);
                let mut cur = ClientPrev::default();
                for (engine, e) in &c.engines {
                    cur.engines.insert(engine.clone(), (e.busy, e.total));
                    let util = match prev.as_ref().and_then(|p| p.engines.get(engine)) {
                        Some(&(pb, pt)) if dt > 0.0 => {
                            let d = e.busy.saturating_sub(pb) as f64;
                            let pct = match (e.total, pt) {
                                (Some(t), Some(pt)) if t > pt => d / (t - pt) as f64 * 100.0,
                                (Some(_), _) => 0.0,
                                (None, _) => d / (dt * 1e9) * 100.0,
                            };
                            (pct / e.capacity.max(1) as f64).clamp(0.0, 100.0) as f32
                        }
                        _ => 0.0,
                    };
                    *dev.engines.entry(engine.clone()).or_default() += util;
                    let slot = totals
                        .per_pid
                        .entry(pid)
                        .or_insert((0.0, c.pdev.clone(), engine.clone()));
                    if util > slot.0 {
                        *slot = (util, c.pdev.clone(), engine.clone());
                    }
                }
                next_prev.insert(key, cur);
            }
        }
        self.prev_clients = next_prev;
        totals
    }

    fn sample_nvidia(
        &mut self,
        i: usize,
        g: &mut GpuInfo,
        asleep: bool,
        procs: &mut [ProcInfo],
        by_pid: &HashMap<i32, usize>,
    ) {
        let dev = &mut self.devs[i];
        if let Some((name, mem_total, limit)) = &dev.nv_static {
            g.name = name.clone();
            g.mem_total = *mem_total;
            g.power_limit_w = *limit;
        }
        if asleep {
            g.state = GpuState::Sleeping;
            g.util = Some(0.0);
            dev.nv_idle_ticks = 0;
            // Holding NVML open would keep it from sleeping again after it wakes up.
            self.nvml = None;
            return;
        }
        if dev.nv_backoff_until.is_some_and(|t| Instant::now() < t) {
            g.state = GpuState::Idle;
            g.util = Some(0.0);
            return;
        }
        dev.nv_backoff_until = None;
        if self.nvml.is_none() {
            match Nvml::init() {
                Ok(n) => {
                    self.nvml = Some(n);
                    self.nvml_error = None;
                }
                Err(e) => {
                    self.nvml_error = Some(format!("NVML unavailable: {e}"));
                }
            }
        }
        let Some(nvml) = &self.nvml else {
            g.state = GpuState::Error(self.nvml_error.clone().unwrap_or_default());
            return;
        };
        if dev.nv_index.is_none() {
            let n = nvml.device_count().unwrap_or(0);
            dev.nv_index = (0..n).find(|&k| {
                nvml.device_by_index(k)
                    .and_then(|d| d.pci_info())
                    .is_ok_and(|p| p.bus_id.to_lowercase().ends_with(&dev.pdev.to_lowercase()))
            });
        }
        let Some(d) = dev.nv_index.and_then(|k| nvml.device_by_index(k).ok()) else {
            g.state = GpuState::Error("GPU not found through NVML".into());
            return;
        };

        if dev.nv_static.is_none() {
            let name = d.name().unwrap_or_else(|_| dev.pci_name.clone());
            let total = d.memory_info().ok().map(|m| m.total);
            let limit = d.enforced_power_limit().ok().map(|mw| mw as f32 / 1000.0);
            dev.nv_static = Some((name.clone(), total, limit));
            g.name = name;
            g.mem_total = total;
            g.power_limit_w = limit;
        }
        let u = d.utilization_rates().ok();
        let enc = d.encoder_utilization().ok().map(|x| x.utilization as f32);
        let dec = d.decoder_utilization().ok().map(|x| x.utilization as f32);
        g.util = u.as_ref().map(|u| u.gpu as f32);
        g.engines = vec![
            ("3D / Compute".into(), u.as_ref().map_or(0.0, |u| u.gpu as f32)),
            ("Memory".into(), u.as_ref().map_or(0.0, |u| u.memory as f32)),
            ("Video Encode".into(), enc.unwrap_or(0.0)),
            ("Video Decode".into(), dec.unwrap_or(0.0)),
        ];
        if let Ok(m) = d.memory_info() {
            g.mem_used = Some(m.used);
            g.mem_total = Some(m.total);
        }
        g.temp = d.temperature(TemperatureSensor::Gpu).ok().map(|t| t as f32);
        // Some laptop drivers report nonsense power figures; drop readings far above the limit.
        g.power_w = d
            .power_usage()
            .ok()
            .map(|mw| mw as f32 / 1000.0)
            .filter(|w| g.power_limit_w.is_none_or(|l| *w <= l * 1.5));
        g.clock_mhz = d.clock_info(Clock::Graphics).ok();
        g.max_clock_mhz = d.max_clock_info(Clock::Graphics).ok();
        g.mem_clock_mhz = d.clock_info(Clock::Memory).ok();
        g.fan = d.fan_speed(0).ok();
        if g.driver_version.is_none() {
            g.driver_version = nvml.sys_driver_version().ok();
        }

        // Per process: VRAM from the process lists, load from utilisation samples.
        let mut busy_proc = false;
        let mut mem: HashMap<u32, u64> = HashMap::new();
        for list in [d.running_graphics_processes(), d.running_compute_processes()]
            .into_iter()
            .flatten()
        {
            for p in list {
                if let UsedGpuMemory::Used(b) = p.used_gpu_memory {
                    *mem.entry(p.pid).or_default() += b;
                } else {
                    mem.entry(p.pid).or_default();
                }
            }
        }
        let mut util: HashMap<u32, u32> = HashMap::new();
        if let Ok(samples) = d.process_utilization_stats(self.nv_last_ts) {
            for s in samples {
                self.nv_last_ts = self.nv_last_ts.max(s.timestamp);
                let v = s.sm_util.max(s.enc_util).max(s.dec_util);
                let e = util.entry(s.pid).or_default();
                *e = (*e).max(v);
            }
        }
        for (pid, bytes) in &mem {
            if let Some(&k) = by_pid.get(&(*pid as i32)) {
                procs[k].gpu_mem = Some(procs[k].gpu_mem.unwrap_or(0) + bytes);
            }
        }
        for (pid, v) in &util {
            if *v > 0 {
                busy_proc = true;
            }
            if let Some(&k) = by_pid.get(&(*pid as i32)) {
                let p = &mut procs[k];
                let v = *v as f32;
                if p.gpu.is_none_or(|g| v > g) {
                    p.gpu = Some(v);
                    p.gpu_engine = Some(format!("GPU {i} - 3D / Compute"));
                }
            }
        }

        let busy = g.util.is_some_and(|u| u > 0.0) || busy_proc;
        dev.nv_idle_ticks = if busy { 0 } else { dev.nv_idle_ticks + 1 };
        if dev.nv_idle_ticks >= NV_IDLE_TICKS {
            dev.nv_idle_ticks = 0;
            dev.nv_backoff_until = Some(Instant::now() + NV_BACKOFF);
            self.nvml = None;
        }
    }
}

#[derive(Default)]
struct DevTotals {
    engines: HashMap<String, f32>,
    dedicated: u64,
    shared: u64,
}

#[derive(Default)]
struct FdTotals {
    per_dev: HashMap<String, DevTotals>,
    /// pid → (busiest engine %, pdev, engine)
    per_pid: HashMap<i32, (f32, String, String)>,
}

struct EngineSample {
    busy: u64,
    total: Option<u64>,
    capacity: u32,
}

struct Client {
    pdev: String,
    client_id: u64,
    engines: HashMap<String, EngineSample>,
    dedicated: u64,
    shared: u64,
}

fn parse_fdinfo(text: &str) -> Option<Client> {
    let mut pdev = None;
    let mut id = None;
    let mut busy: HashMap<String, u64> = HashMap::new();
    let mut total: HashMap<String, u64> = HashMap::new();
    let mut cap: HashMap<String, u32> = HashMap::new();
    let (mut dedicated, mut shared) = (0u64, 0u64);
    let num = |v: &str| v.split_whitespace().next().and_then(|x| x.parse::<u64>().ok());
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        if k == "drm-pdev" {
            pdev = Some(v.to_string());
        } else if k == "drm-client-id" {
            id = num(v);
        } else if let Some(e) = k.strip_prefix("drm-engine-capacity-") {
            cap.insert(e.to_string(), num(v).unwrap_or(1) as u32);
        } else if let Some(e) = k.strip_prefix("drm-engine-") {
            busy.insert(e.to_string(), num(v)?);
        } else if let Some(e) = k.strip_prefix("drm-total-cycles-") {
            total.insert(e.to_string(), num(v)?);
        } else if let Some(e) = k.strip_prefix("drm-cycles-") {
            busy.insert(e.to_string(), num(v)?);
        } else if let Some(region) = k.strip_prefix("drm-resident-") {
            let kib = num(v).unwrap_or(0);
            let bytes = if v.ends_with("MiB") {
                kib * 1024 * 1024
            } else if v.ends_with("KiB") {
                kib * 1024
            } else {
                kib
            };
            if region.contains("local") || region.contains("vram") {
                dedicated += bytes;
            } else if !region.contains("stolen") {
                shared += bytes;
            }
        }
    }
    let engines = busy
        .into_iter()
        .map(|(e, b)| {
            let s = EngineSample {
                busy: b,
                total: total.get(&e).copied(),
                capacity: cap.get(&e).copied().unwrap_or(1),
            };
            (e, s)
        })
        .collect();
    Some(Client {
        pdev: pdev?,
        client_id: id?,
        engines,
        dedicated,
        shared,
    })
}

fn engine_label(e: &str) -> String {
    match e {
        "render" | "gfx" | "rcs" | "ccs" => "3D".into(),
        "video" | "dec" | "vcs" => "Video Decode".into(),
        "video-enhance" | "vecs" => "Video Processing".into(),
        "enc" => "Video Encode".into(),
        "copy" | "bcs" | "dma" => "Copy".into(),
        "compute" => "Compute".into(),
        other => {
            let mut c = other.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        }
    }
}

fn engine_order(e: &str) -> (u8, String) {
    let rank = match e {
        "3D" | "3D / Compute" => 0,
        "Compute" => 1,
        "Copy" => 2,
        "Video Decode" => 3,
        "Video Encode" => 4,
        "Video Processing" => 5,
        _ => 6,
    };
    (rank, e.to_string())
}

fn runtime_suspended(sysfs: &Path) -> bool {
    fs::read_to_string(sysfs.join("power/runtime_status")).is_ok_and(|s| s.trim() == "suspended")
}

fn read_u64(p: impl AsRef<Path>) -> Option<u64> {
    fs::read_to_string(p).ok()?.trim().parse().ok()
}

fn sample_intel(dev: &Dev, g: &mut GpuInfo) {
    // Rename raw fdinfo engine keys to friendly labels.
    rename_engines(g);
    // i915 exposes frequencies on the card node, xe under tile0/gt0/freq0.
    let card = &dev.card;
    g.clock_mhz = read_u64(card.join("gt_act_freq_mhz"))
        .or_else(|| read_u64(dev.sysfs.join("tile0/gt0/freq0/act_freq")))
        .map(|v| v as u32);
    g.max_clock_mhz = read_u64(card.join("gt_max_freq_mhz"))
        .or_else(|| read_u64(dev.sysfs.join("tile0/gt0/freq0/max_freq")))
        .map(|v| v as u32);
    if g.util.is_none() {
        g.util = Some(0.0);
    }
}

fn sample_amd(dev: &Dev, g: &mut GpuInfo) {
    rename_engines(g);
    let s = &dev.sysfs;
    if let Some(b) = read_u64(s.join("gpu_busy_percent")) {
        g.util = Some(g.util.unwrap_or(0.0).max(b as f32));
    }
    if let (Some(u), Some(t)) = (
        read_u64(s.join("mem_info_vram_used")),
        read_u64(s.join("mem_info_vram_total")),
    ) {
        g.mem_used = Some(u);
        g.mem_total = Some(t);
    }
    if let Some(u) = read_u64(s.join("mem_info_gtt_used")) {
        g.shared_used = Some(u);
    }
    // Current shader clock is the line marked with '*', e.g. "1: 1800Mhz *".
    if let Ok(t) = fs::read_to_string(s.join("pp_dpm_sclk")) {
        let mhz = |l: &str| {
            l.split_whitespace()
                .nth(1)
                .and_then(|v| v.trim_end_matches("Mhz").parse::<u32>().ok())
        };
        g.clock_mhz = t.lines().find(|l| l.contains('*')).and_then(mhz);
        g.max_clock_mhz = t.lines().filter_map(mhz).max();
    }
}

fn rename_engines(g: &mut GpuInfo) {
    let mut merged: HashMap<String, f32> = HashMap::new();
    for (k, v) in g.engines.drain(..) {
        let e = merged.entry(engine_label(&k)).or_default();
        *e = (*e).max(v);
    }
    let mut v: Vec<(String, f32)> = merged.into_iter().collect();
    v.sort_by_key(|(k, _)| engine_order(k));
    g.engines = v;
}

fn sample_hwmon(sysfs: &Path, g: &mut GpuInfo) {
    let Ok(dir) = fs::read_dir(sysfs.join("hwmon")) else {
        return;
    };
    for h in dir.flatten() {
        let p = h.path();
        if g.temp.is_none() {
            g.temp = read_u64(p.join("temp1_input")).map(|v| v as f32 / 1000.0);
        }
        if g.power_w.is_none() {
            g.power_w = read_u64(p.join("power1_average"))
                .or_else(|| read_u64(p.join("power1_input")))
                .map(|uw| uw as f32 / 1e6);
        }
    }
}

fn discover() -> Vec<Dev> {
    let Ok(dir) = fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let mut cards: Vec<(u32, PathBuf)> = dir
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_str()?.strip_prefix("card")?.parse::<u32>().ok()?;
            Some((n, e.path()))
        })
        .collect();
    cards.sort_by_key(|c| c.0);
    let pci = PciIds::load();
    let mut out: Vec<Dev> = Vec::new();
    for (_, card) in cards {
        let sysfs = card.join("device");
        let Ok(real) = fs::canonicalize(&sysfs) else { continue };
        let pdev = real
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if out.iter().any(|d| d.pdev == pdev) {
            continue;
        }
        let hex = |f: &str| {
            fs::read_to_string(sysfs.join(f))
                .ok()
                .and_then(|s| u16::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok())
        };
        let (Some(vid), Some(did)) = (hex("vendor"), hex("device")) else {
            continue;
        };
        let vendor = match vid {
            0x10de => Vendor::Nvidia,
            0x8086 => Vendor::Intel,
            0x1002 => Vendor::Amd,
            _ => Vendor::Other,
        };
        let driver = fs::read_link(sysfs.join("driver"))
            .ok()
            .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_default();
        // Skip display-only devices with no render capability (e.g. simpledrm).
        if driver == "simple-framebuffer" || driver == "simpledrm" {
            continue;
        }
        let pci_name = pci.name(vid, did).unwrap_or_else(|| {
            match vendor {
                Vendor::Nvidia => "NVIDIA GPU",
                Vendor::Intel => "Intel Graphics",
                Vendor::Amd => "AMD Radeon",
                Vendor::Other => "GPU",
            }
            .to_string()
        });
        out.push(Dev {
            card,
            sysfs,
            pdev,
            vendor,
            driver,
            pci_name,
            nv_index: None,
            nv_idle_ticks: 0,
            nv_backoff_until: None,
            nv_static: None,
        });
    }
    out
}

/// Device names from the system's `pci.ids` (hwdata / pciutils).
struct PciIds(String);

impl PciIds {
    fn load() -> Self {
        let text = [
            "/usr/share/misc/pci.ids",
            "/usr/share/hwdata/pci.ids",
            "/usr/share/pci.ids",
        ]
        .iter()
        .find_map(|p| fs::read_to_string(p).ok())
        .unwrap_or_default();
        PciIds(text)
    }

    fn name(&self, vendor: u16, device: u16) -> Option<String> {
        let v = format!("{vendor:04x}");
        let d = format!("\t{device:04x}");
        let mut in_vendor = false;
        let mut vendor_name = "";
        for line in self.0.lines() {
            if line.starts_with('#') || line.is_empty() {
                continue;
            }
            if !line.starts_with('\t') {
                if in_vendor {
                    return None;
                }
                if let Some(rest) = line.strip_prefix(&v) {
                    in_vendor = true;
                    vendor_name = rest.trim();
                }
            } else if in_vendor && line.starts_with(&d) && !line.starts_with("\t\t") {
                let dev = line[d.len()..].trim();
                return Some(pretty_name(vendor_name, dev));
            }
        }
        None
    }
}

/// "Raptor Lake-P [Iris Xe Graphics]" → "Intel Iris Xe Graphics".
fn pretty_name(vendor: &str, device: &str) -> String {
    let short_vendor = if vendor.contains("NVIDIA") {
        "NVIDIA"
    } else if vendor.contains("Intel") {
        "Intel"
    } else if vendor.contains("AMD") || vendor.contains("ATI") {
        "AMD"
    } else {
        vendor
    };
    let inner = match (device.find('['), device.rfind(']')) {
        (Some(a), Some(b)) if b > a => &device[a + 1..b],
        _ => device,
    };
    format!("{short_vendor} {inner}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fdinfo_i915() {
        let t = "pos:\t0\nflags:\t02100002\ndrm-driver:\ti915\ndrm-client-id:\t42\ndrm-pdev:\t0000:00:02.0\n\
                 drm-total-system0:\t687772 KiB\ndrm-resident-system0:\t576072 KiB\ndrm-resident-stolen-system0:\t0\n\
                 drm-engine-render:\t1466175192092 ns\ndrm-engine-copy:\t0 ns\ndrm-engine-video:\t5 ns\n\
                 drm-engine-capacity-video:\t2\n";
        let c = parse_fdinfo(t).unwrap();
        assert_eq!(c.pdev, "0000:00:02.0");
        assert_eq!(c.client_id, 42);
        assert_eq!(c.engines["render"].busy, 1466175192092);
        assert_eq!(c.engines["video"].capacity, 2);
        assert_eq!(c.shared, 576072 * 1024);
        assert_eq!(c.dedicated, 0);
    }

    #[test]
    fn fdinfo_xe_cycles() {
        let t = "drm-client-id:\t7\ndrm-pdev:\t0000:03:00.0\ndrm-cycles-rcs:\t100\ndrm-total-cycles-rcs:\t1000\ndrm-resident-vram0:\t2048 KiB\n";
        let c = parse_fdinfo(t).unwrap();
        assert_eq!(c.engines["rcs"].total, Some(1000));
        assert_eq!(c.dedicated, 2 * 1024 * 1024);
    }

    #[test]
    fn names() {
        assert_eq!(
            pretty_name("Intel Corporation", "Raptor Lake-P [Iris Xe Graphics]"),
            "Intel Iris Xe Graphics"
        );
        assert_eq!(engine_label("render"), "3D");
        assert_eq!(engine_label("video"), "Video Decode");
    }
}
