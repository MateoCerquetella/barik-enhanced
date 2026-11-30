//! Running external CLIs (yabai, aerospace, omniwmctl, ps, wg, ...).
//!
//! Output is drained while the process runs, so a large reply can never fill
//! the pipe and deadlock the child, and every call has a hard timeout.

use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

#[derive(Debug)]
pub struct Output {
    pub status: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.status == 0
    }

    pub fn stdout_str(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

#[derive(Debug)]
pub enum CmdError {
    Spawn(io::Error),
    Timeout,
    Wait(io::Error),
}

impl std::fmt::Display for CmdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CmdError::Spawn(e) => write!(f, "spawn failed: {e}"),
            CmdError::Timeout => write!(f, "timed out"),
            CmdError::Wait(e) => write!(f, "wait failed: {e}"),
        }
    }
}

pub fn run(program: &str, args: &[&str], timeout: Duration) -> Result<Output, CmdError> {
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Own process group, so a timeout also kills grandchildren (sudo -> wg,
        // wrapper scripts) that would otherwise keep the pipes open forever.
        .process_group(0)
        .spawn()
        .map_err(CmdError::Spawn)?;
    let pid = child.id() as libc::pid_t;
    let (tx, rx) = mpsc::channel();
    // wait_with_output reads stdout and stderr concurrently until EOF.
    std::thread::Builder::new()
        .name("barik-cmd".into())
        .stack_size(128 * 1024)
        .spawn(move || {
            let _ = tx.send(child.wait_with_output());
        })
        .map_err(CmdError::Spawn)?;
    match rx.recv_timeout(timeout) {
        Ok(Ok(out)) => Ok(Output { status: out.status.code().unwrap_or(-1), stdout: out.stdout, stderr: out.stderr }),
        Ok(Err(e)) => Err(CmdError::Wait(e)),
        Err(_) => {
            // SIGTERM is not enough for a CLI blocked on a dead socket.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
            let _ = rx.recv_timeout(Duration::from_secs(1));
            Err(CmdError::Timeout)
        }
    }
}

/// Stdout of a successful run, `None` on any failure.
pub fn stdout(program: &str, args: &[&str], timeout: Duration) -> Option<Vec<u8>> {
    let shown: String = args.join(" ").chars().take(120).collect();
    match run(program, args, timeout) {
        Ok(o) if o.ok() => Some(o.stdout),
        Ok(o) => {
            eprintln!("barik: {program} {shown} exited {}: {}", o.status, String::from_utf8_lossy(&o.stderr).trim());
            None
        }
        Err(e) => {
            eprintln!("barik: {program} {shown}: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn captures_stdout_and_status() {
        let o = run("/bin/sh", &["-c", "echo hi; echo err >&2; exit 3"], Duration::from_secs(5)).unwrap();
        assert_eq!(o.stdout, b"hi\n");
        assert_eq!(o.stderr, b"err\n");
        assert_eq!(o.status, 3);
    }

    #[test]
    fn large_output_does_not_deadlock() {
        let o = run("/bin/sh", &["-c", "head -c 1000000 /dev/zero"], Duration::from_secs(5)).unwrap();
        assert_eq!(o.stdout.len(), 1_000_000);
    }

    #[test]
    fn hung_process_is_killed_at_timeout() {
        let start = Instant::now();
        let r = run("/bin/sleep", &["30"], Duration::from_millis(200));
        assert!(matches!(r, Err(CmdError::Timeout)));
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn timeout_kills_grandchildren_holding_the_pipe() {
        let start = Instant::now();
        let r = run("/bin/sh", &["-c", "sleep 30 & wait"], Duration::from_millis(200));
        assert!(matches!(r, Err(CmdError::Timeout)));
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn missing_binary_is_spawn_error() {
        assert!(matches!(run("/nonexistent/bin", &[], Duration::from_secs(1)), Err(CmdError::Spawn(_))));
    }
}
