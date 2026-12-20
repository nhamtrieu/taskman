//! Actions on processes: signals and priority.

use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sig {
    Term,
    Kill,
    Stop,
    Cont,
    Hup,
    Int,
}

impl Sig {
    pub fn raw(self) -> i32 {
        match self {
            Sig::Term => libc::SIGTERM,
            Sig::Kill => libc::SIGKILL,
            Sig::Stop => libc::SIGSTOP,
            Sig::Cont => libc::SIGCONT,
            Sig::Hup => libc::SIGHUP,
            Sig::Int => libc::SIGINT,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Sig::Term => "TERM",
            Sig::Kill => "KILL",
            Sig::Stop => "STOP",
            Sig::Cont => "CONT",
            Sig::Hup => "HUP",
            Sig::Int => "INT",
        }
    }

    pub fn verb(self) -> &'static str {
        match self {
            Sig::Term => "End",
            Sig::Kill => "Kill",
            Sig::Stop => "Suspend",
            Sig::Cont => "Resume",
            Sig::Hup => "Hang up",
            Sig::Int => "Interrupt",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Action {
    Signal(Vec<i32>, Sig),
    Nice(Vec<i32>, i32),
}

impl Action {
    pub fn describe(&self) -> String {
        match self {
            Action::Signal(p, s) => format!("{} {}", s.verb(), pids_text(p)),
            Action::Nice(p, n) => format!("Set nice {n} on {}", pids_text(p)),
        }
    }
}

fn pids_text(p: &[i32]) -> String {
    if p.len() == 1 {
        format!("PID {}", p[0])
    } else {
        format!("{} processes", p.len())
    }
}

pub enum Outcome {
    Ok,
    /// Some targets need root; retry through pkexec.
    PermissionDenied,
    Err(String),
}

/// Apply the action directly with the current user's rights.
pub fn apply(action: &Action) -> Outcome {
    let mut denied = false;
    let mut errors = Vec::new();
    match action {
        Action::Signal(pids, sig) => {
            for &pid in pids {
                if unsafe { libc::kill(pid, sig.raw()) } != 0 {
                    let e = std::io::Error::last_os_error();
                    match e.raw_os_error() {
                        Some(libc::EPERM) => denied = true,
                        Some(libc::ESRCH) => {} // already gone
                        _ => errors.push(format!("PID {pid}: {e}")),
                    }
                }
            }
        }
        Action::Nice(pids, nice) => {
            for &pid in pids {
                if unsafe { libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, *nice) } != 0 {
                    let e = std::io::Error::last_os_error();
                    match e.raw_os_error() {
                        Some(libc::EPERM) | Some(libc::EACCES) => denied = true,
                        Some(libc::ESRCH) => {}
                        _ => errors.push(format!("PID {pid}: {e}")),
                    }
                }
            }
        }
    }
    if !errors.is_empty() {
        Outcome::Err(errors.join("; "))
    } else if denied {
        Outcome::PermissionDenied
    } else {
        Outcome::Ok
    }
}

/// Run the action as root through polkit (`pkexec`). Blocks until the user answers the
/// authentication dialog, so call it from a worker thread.
pub fn apply_elevated(action: &Action) -> Result<(), String> {
    let mut cmd = Command::new("pkexec");
    match action {
        Action::Signal(pids, sig) => {
            cmd.arg("kill").arg("-s").arg(sig.name());
            cmd.args(pids.iter().map(|p| p.to_string()));
        }
        Action::Nice(pids, nice) => {
            cmd.arg("renice").arg("-n").arg(nice.to_string()).arg("-p");
            cmd.args(pids.iter().map(|p| p.to_string()));
        }
    }
    let out = cmd.output().map_err(|e| format!("cannot run pkexec: {e}"))?;
    match out.status.code() {
        Some(0) => Ok(()),
        Some(126) | Some(127) => Err("authentication cancelled or failed".into()),
        _ => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_and_nice_on_own_child() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id() as i32;
        assert!(matches!(apply(&Action::Nice(vec![pid], 5)), Outcome::Ok));
        let nice = unsafe { libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t) };
        assert_eq!(nice, 5);
        assert!(matches!(apply(&Action::Signal(vec![pid], Sig::Term)), Outcome::Ok));
        let status = child.wait().unwrap();
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(libc::SIGTERM));
    }

    #[test]
    fn other_users_process_needs_root() {
        if unsafe { libc::getuid() } == 0 {
            return;
        }
        // Signal 0 checks permission without delivering anything; init belongs to root.
        let r = unsafe { libc::kill(1, 0) };
        assert_eq!(r, -1);
        assert!(matches!(apply(&Action::Nice(vec![1], 0)), Outcome::PermissionDenied));
    }
}
