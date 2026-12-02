//! Pooled collection (E3, design v5 §6.1; build plan ruling 1): the carrier seam.
//!
//! A carrier opens one byte stream to one actor: the actor's stdin and stdout, as frames. The
//! protocol above it does not know how the stream was made, so a carrier is cheap to swap.
//! - [`ProcessCarrierV1`] spawns the actor directly (loopback, M1b).
//! - [`SshCarrierV1`] runs the actor through Linux OpenSSH with a persistent multiplexed master
//!   (M2's hosts). It exists only on Linux targets, so no Windows OpenSSH can carry a record or a
//!   version (ruling 1).
//!
//! A stream ends its child through the child's own handle (its exact PID), never by pattern.

// The receiver (M1b) is the production caller.
#![allow(dead_code)]

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// One open stream to an actor.
pub(crate) struct CarrierStreamV1 {
    pub(crate) reader: Box<dyn Read + Send>,
    pub(crate) writer: Box<dyn Write + Send>,
    child: Option<Child>,
}

impl CarrierStreamV1 {
    /// A stream over existing halves, with no child (tests and in-process pipes).
    pub(crate) fn from_parts_v1(
        reader: Box<dyn Read + Send>,
        writer: Box<dyn Write + Send>,
    ) -> Self {
        Self {
            reader,
            writer,
            child: None,
        }
    }

    /// Splits the stream into its halves and the guard that ends the child.
    pub(crate) fn into_parts_v1(
        mut self,
    ) -> (Box<dyn Read + Send>, Box<dyn Write + Send>, ChildGuardV1) {
        let guard = ChildGuardV1 {
            child: self.child.take(),
        };
        let reader = std::mem::replace(&mut self.reader, Box::new(std::io::empty()));
        let writer = std::mem::replace(&mut self.writer, Box::new(std::io::sink()));
        (reader, writer, guard)
    }
}

impl Drop for CarrierStreamV1 {
    fn drop(&mut self) {
        end_child_v1(self.child.take(), Duration::ZERO);
    }
}

/// Ends a carrier's child when dropped: after a grace period for it to exit on its own (its
/// stdin has closed), by its own handle.
pub(crate) struct ChildGuardV1 {
    child: Option<Child>,
}

impl ChildGuardV1 {
    /// Waits up to `grace` for the child to exit, then ends it. Returns its exit status, if any.
    pub(crate) fn finish_v1(mut self, grace: Duration) -> Option<std::process::ExitStatus> {
        end_child_v1(self.child.take(), grace)
    }

    /// The child's process id, for the run's evidence.
    pub(crate) fn pid_v1(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }
}

impl Drop for ChildGuardV1 {
    fn drop(&mut self) {
        end_child_v1(self.child.take(), Duration::ZERO);
    }
}

fn end_child_v1(child: Option<Child>, grace: Duration) -> Option<std::process::ExitStatus> {
    let mut child = child?;
    let deadline = Instant::now() + grace;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => break,
        }
    }
    let _ = child.kill();
    child.wait().ok()
}

/// Opens streams to one actor.
pub(crate) trait CarrierV1: Send + Sync {
    fn open_v1(&self) -> Result<CarrierStreamV1, String>;
    /// What the launch receipt records about the carrier.
    fn describe_v1(&self) -> Value;
}

fn spawn_v1(program: &str, args: &[String]) -> Result<CarrierStreamV1, String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("{program}: {e}"))?;
    let writer = child.stdin.take().ok_or("the actor has no stdin")?;
    let reader = child.stdout.take().ok_or("the actor has no stdout")?;
    Ok(CarrierStreamV1 {
        reader: Box::new(reader),
        writer: Box::new(writer),
        child: Some(child),
    })
}

/// Loopback: the actor, spawned directly on the learner's host.
pub(crate) struct ProcessCarrierV1 {
    pub(crate) program: PathBuf,
    pub(crate) args: Vec<String>,
}

impl CarrierV1 for ProcessCarrierV1 {
    fn open_v1(&self) -> Result<CarrierStreamV1, String> {
        spawn_v1(&self.program.to_string_lossy(), &self.args)
    }

    fn describe_v1(&self) -> Value {
        json!({"kind": "process", "program": self.program, "args": self.args})
    }
}

/// Linux OpenSSH to a host's actor, through a persistent multiplexed master (§6.1).
#[cfg(any(target_os = "linux", test))]
pub(crate) struct SshCarrierV1 {
    pub(crate) host: String,
    pub(crate) control_path: PathBuf,
    pub(crate) control_persist_seconds: u64,
    pub(crate) remote_command: Vec<String>,
}

#[cfg(any(target_os = "linux", test))]
impl SshCarrierV1 {
    /// The argument vector after `ssh`: batch mode, the master's options, the host, then the
    /// remote command after `--`.
    pub(crate) fn argv_v1(&self) -> Vec<String> {
        let mut argv = vec![
            "-o".to_string(),
            "BatchMode=yes".to_string(),
            "-o".to_string(),
            "ControlMaster=auto".to_string(),
            "-o".to_string(),
            format!("ControlPath={}", self.control_path.display()),
            "-o".to_string(),
            format!("ControlPersist={}", self.control_persist_seconds),
            self.host.clone(),
            "--".to_string(),
        ];
        argv.extend(self.remote_command.iter().cloned());
        argv
    }
}

#[cfg(target_os = "linux")]
impl CarrierV1 for SshCarrierV1 {
    fn open_v1(&self) -> Result<CarrierStreamV1, String> {
        spawn_v1("ssh", &self.argv_v1())
    }

    fn describe_v1(&self) -> Value {
        json!({"kind": "ssh", "host": self.host, "control_path": self.control_path,
            "control_persist_seconds": self.control_persist_seconds,
            "remote_command": self.remote_command})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ssh_carrier_runs_the_actor_after_its_master_options() {
        let carrier = SshCarrierV1 {
            host: "peer".into(),
            control_path: PathBuf::from("/run/e3/master.sock"),
            control_persist_seconds: 600,
            remote_command: vec!["/opt/e3/actor".into(), "--pooled-actor-v1".into()],
        };
        assert_eq!(
            carrier.argv_v1(),
            [
                "-o",
                "BatchMode=yes",
                "-o",
                "ControlMaster=auto",
                "-o",
                "ControlPath=/run/e3/master.sock",
                "-o",
                "ControlPersist=600",
                "peer",
                "--",
                "/opt/e3/actor",
                "--pooled-actor-v1",
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_process_stream_carries_bytes_both_ways_and_ends_its_child() {
        let carrier = ProcessCarrierV1 {
            program: PathBuf::from("/bin/cat"),
            args: Vec::new(),
        };
        let (mut reader, mut writer, guard) = carrier.open_v1().unwrap().into_parts_v1();
        assert!(guard.pid_v1().is_some());
        writer.write_all(b"E3F2 loopback").unwrap();
        writer.flush().unwrap();
        drop(writer);
        let mut echoed = Vec::new();
        reader.read_to_end(&mut echoed).unwrap();
        assert_eq!(echoed, b"E3F2 loopback");
        let status = guard.finish_v1(Duration::from_secs(5)).unwrap();
        assert!(status.success(), "cat exits once its stdin closes");
    }

    #[cfg(unix)]
    #[test]
    fn a_dropped_stream_ends_a_child_that_would_not_exit() {
        let carrier = ProcessCarrierV1 {
            program: PathBuf::from("/bin/sleep"),
            args: vec!["600".into()],
        };
        let stream = carrier.open_v1().unwrap();
        let started = Instant::now();
        drop(stream);
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
