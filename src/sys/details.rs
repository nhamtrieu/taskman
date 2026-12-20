//! On-demand detail for one process (read only while its window is open).

use std::fs;

#[derive(Clone, Debug, Default)]
pub struct ProcDetails {
    pub exe: Option<String>,
    pub cwd: Option<String>,
    pub cmdline: Vec<String>,
    /// key → value from /proc/<pid>/status (VmRSS, VmSwap, Threads …).
    pub status: Vec<(String, String)>,
    pub fd_count: Option<usize>,
    pub open_files: Vec<(i32, String)>,
    pub environ: Vec<String>,
    pub cgroup: Option<String>,
    pub start_epoch: Option<i64>,
    pub alive: bool,
}

const STATUS_KEYS: &[&str] = &[
    "State",
    "PPid",
    "Uid",
    "Gid",
    "Threads",
    "VmPeak",
    "VmSize",
    "VmRSS",
    "RssAnon",
    "RssFile",
    "RssShmem",
    "VmSwap",
    "VmData",
    "VmStk",
    "VmExe",
    "VmLib",
    "voluntary_ctxt_switches",
    "nonvoluntary_ctxt_switches",
    "Cpus_allowed_list",
];

pub fn read(pid: i32, boot_time: u64, clk_tck: f64) -> ProcDetails {
    let base = format!("/proc/{pid}");
    let Ok(status) = fs::read_to_string(format!("{base}/status")) else {
        return ProcDetails::default();
    };
    let link = |name: &str| {
        fs::read_link(format!("{base}/{name}"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    };

    let mut d = ProcDetails {
        alive: true,
        exe: link("exe"),
        cwd: link("cwd"),
        ..Default::default()
    };
    for line in status.lines() {
        if let Some((k, v)) = line.split_once(':')
            && STATUS_KEYS.contains(&k)
        {
            d.status
                .push((k.to_string(), v.split_whitespace().collect::<Vec<_>>().join(" ")));
        }
    }
    d.cmdline = fs::read(format!("{base}/cmdline"))
        .unwrap_or_default()
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    d.environ = fs::read(format!("{base}/environ"))
        .unwrap_or_default()
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    d.cgroup = fs::read_to_string(format!("{base}/cgroup")).ok().and_then(|s| {
        s.lines()
            .next()
            .map(|l| l.splitn(3, ':').nth(2).unwrap_or(l).to_string())
    });
    if let Ok(dir) = fs::read_dir(format!("{base}/fd")) {
        let mut files: Vec<(i32, String)> = dir
            .flatten()
            .filter_map(|e| {
                let fd = e.file_name().to_str()?.parse().ok()?;
                let target = fs::read_link(e.path()).ok()?.to_string_lossy().into_owned();
                Some((fd, target))
            })
            .collect();
        files.sort_by_key(|f| f.0);
        d.fd_count = Some(files.len());
        d.open_files = files;
    }
    if let Ok(stat) = fs::read_to_string(format!("{base}/stat"))
        && let Some(close) = stat.rfind(')')
        && let Some(ticks) = stat[close + 1..]
            .split_whitespace()
            .nth(19)
            .and_then(|v| v.parse::<u64>().ok())
    {
        d.start_epoch = Some(boot_time as i64 + (ticks as f64 / clk_tck) as i64);
    }
    d
}
