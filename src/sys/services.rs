//! systemd services through `systemctl`.

use std::collections::HashMap;
use std::process::Command;

#[derive(Clone, Debug)]
pub struct Service {
    pub unit: String,
    pub description: String,
    pub load: String,
    pub active: String,
    pub sub: String,
    /// enabled / disabled / static / masked … ("" when unknown).
    pub file_state: String,
}

fn systemctl(user: bool, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("systemctl");
    if user {
        cmd.arg("--user");
    }
    cmd.args(args);
    let out = cmd.output().map_err(|e| format!("cannot run systemctl: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() {
            format!("systemctl exited with {}", out.status)
        } else {
            err
        })
    }
}

pub fn list(user: bool) -> Result<Vec<Service>, String> {
    let units = systemctl(
        user,
        &[
            "list-units",
            "--type=service",
            "--all",
            "--no-legend",
            "--no-pager",
            "--plain",
        ],
    )?;
    let files = systemctl(
        user,
        &[
            "list-unit-files",
            "--type=service",
            "--no-legend",
            "--no-pager",
            "--plain",
        ],
    )
    .unwrap_or_default();

    let mut file_state: HashMap<String, String> = HashMap::new();
    for line in files.lines() {
        let mut it = line.split_whitespace();
        if let (Some(u), Some(s)) = (it.next(), it.next()) {
            file_state.insert(u.to_string(), s.to_string());
        }
    }

    let mut out = Vec::new();
    for line in units.lines() {
        let line = line.trim_start_matches(['●', '*', ' ']);
        let mut it = line.split_whitespace();
        let (Some(unit), Some(load), Some(active), Some(sub)) = (it.next(), it.next(), it.next(), it.next()) else {
            continue;
        };
        if load == "not-found" {
            continue; // referenced by another unit but not installed
        }
        let description = it.collect::<Vec<_>>().join(" ");
        out.push(Service {
            unit: unit.to_string(),
            file_state: file_state.remove(unit).unwrap_or_default(),
            description,
            load: load.to_string(),
            active: active.to_string(),
            sub: sub.to_string(),
        });
    }
    // Installed but never loaded (usually disabled) units.
    for (unit, state) in file_state {
        if unit.contains("@.") {
            continue; // templates cannot be started without an instance name
        }
        out.push(Service {
            unit,
            description: String::new(),
            load: "not-loaded".into(),
            active: "inactive".into(),
            sub: "dead".into(),
            file_state: state,
        });
    }
    out.sort_by(|a, b| a.unit.cmp(&b.unit));
    Ok(out)
}

/// start / stop / restart / reload / enable / disable. System units ask polkit for
/// authentication through the desktop's agent, so run this on a worker thread.
pub fn control(user: bool, verb: &str, unit: &str) -> Result<(), String> {
    systemctl(user, &[verb, unit]).map(|_| ())
}

pub fn status(user: bool, unit: &str) -> String {
    let mut cmd = Command::new("systemctl");
    if user {
        cmd.arg("--user");
    }
    cmd.args(["status", "--no-pager", "-n", "30", "--", unit]);
    cmd.env("SYSTEMD_COLORS", "0");
    match cmd.output() {
        // `status` exits non-zero for inactive units; its output is still useful.
        Ok(o) => {
            let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
            if s.trim().is_empty() {
                s = String::from_utf8_lossy(&o.stderr).into_owned();
            }
            s
        }
        Err(e) => format!("cannot run systemctl: {e}"),
    }
}
