//! Pooled collection (E3, design v5 §6.1; M1b design revision 3 §1): the carrier seam.
//!
//! A carrier opens one byte stream to one actor: the actor's stdin and stdout, as frames. The
//! protocol above it does not know how the stream was made, so a carrier is cheap to swap.
//! - [`LearnerExecutableCarrierV1`] runs the learner's own executable in actor mode (loopback,
//!   M1b). It takes no program from the transport file, and it launches only after the file's
//!   SHA-256 is found equal to the learner's build digest.
//! - [`SshCarrierV1`] runs the actor through Linux OpenSSH with a persistent multiplexed master
//!   (M2's hosts). It exists only on Linux targets and checks its client at runtime: an absolute
//!   path outside `/mnt`, whose `-V` reports OpenSSH and not OpenSSH for Windows. So no Windows
//!   OpenSSH can carry a record or a version (ruling 1).
//!
//! A stream ends its child through the child's own handle (its exact PID), never by pattern.

// The receiver (M1b) is the production caller.
#![allow(dead_code)]

use super::pooled_actor_v1::{file_sha256_v1, own_build_v1, ACTOR_FLAG_V1, MAX_WORKERS_V1};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// One open stream to an actor.
pub(crate) struct CarrierStreamV1 {
    /// The actor's stdout: the frames it sends.
    pub(crate) reader: Box<dyn Read + Send>,
    /// The actor's stdin: the frames it receives.
    pub(crate) writer: Box<dyn Write + Send>,
    /// The carrier's child, ended through its own handle.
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
    /// Ends a child whose stream was never split.
    fn drop(&mut self) {
        end_child_v1(self.child.take(), Duration::ZERO);
    }
}

/// Ends a carrier's child when dropped: after a grace period for it to exit on its own (its
/// stdin has closed), by its own handle.
pub(crate) struct ChildGuardV1 {
    /// The child, until it is ended.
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
    /// Ends the child at once if it was not finished.
    fn drop(&mut self) {
        end_child_v1(self.child.take(), Duration::ZERO);
    }
}

/// Waits up to `grace` for `child` to exit, then kills it through its own handle and reaps it.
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
    /// Launches the actor and returns its stream, or why the launch was refused.
    fn open_v1(&self) -> Result<CarrierStreamV1, String>;
    /// What the launch receipt records about the carrier.
    fn describe_v1(&self) -> Value;
}

/// Spawns `program` with `args`: its stdin and stdout are the stream, and its stderr is
/// inherited for its diagnostics. A child whose pipes are missing is ended at once.
fn spawn_v1(program: &Path, args: &[String]) -> Result<CarrierStreamV1, String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("{}: {e}", program.display()))?;
    match (child.stdin.take(), child.stdout.take()) {
        (Some(writer), Some(reader)) => Ok(CarrierStreamV1 {
            reader: Box::new(reader),
            writer: Box::new(writer),
            child: Some(child),
        }),
        _ => {
            end_child_v1(Some(child), Duration::ZERO);
            Err(format!(
                "{}: the actor has no piped stdin or stdout",
                program.display()
            ))
        }
    }
}

/// Loopback (M1b design revision 3 §1): the learner's own executable, launched in actor mode
/// (`--pooled-actor-v1 WORKERS`). No program comes from the transport file, and the launch is
/// refused unless the executable file's SHA-256 equals the learner's build digest. HELLO
/// admission then checks the running actor's own digest again.
pub(crate) struct LearnerExecutableCarrierV1 {
    /// Workers the actor runs, 1 to `MAX_WORKERS_V1`.
    pub(crate) workers: usize,
}

/// The learner's executable, refused unless its file's SHA-256 is still the learner's build
/// digest (it differs when the file was replaced after the learner started, for example).
fn learner_executable_v1() -> Result<PathBuf, String> {
    let build = own_build_v1()?;
    let program = std::env::current_exe().map_err(|e| format!("the learner's executable: {e}"))?;
    let digest = file_sha256_v1(&program)?;
    if digest != build {
        return Err(format!(
            "{}: its SHA-256 {digest} is not the learner's build {build}, so it is not launched \
             as an actor",
            program.display()
        ));
    }
    Ok(program)
}

impl CarrierV1 for LearnerExecutableCarrierV1 {
    fn open_v1(&self) -> Result<CarrierStreamV1, String> {
        if !(1..=MAX_WORKERS_V1).contains(&self.workers) {
            return Err(format!(
                "an actor runs 1 to {MAX_WORKERS_V1} workers, not {}",
                self.workers
            ));
        }
        let program = learner_executable_v1()?;
        spawn_v1(
            &program,
            &[ACTOR_FLAG_V1.to_string(), self.workers.to_string()],
        )
    }

    fn describe_v1(&self) -> Value {
        json!({"kind": "learner_executable", "workers": self.workers,
            "executable_sha256": own_build_v1().ok()})
    }
}

/// A program spawned directly, for this file's stream and child-guard tests.
#[cfg(test)]
pub(crate) struct ProcessCarrierV1 {
    /// The program to spawn.
    pub(crate) program: PathBuf,
    /// Its arguments.
    pub(crate) args: Vec<String>,
}

#[cfg(test)]
impl CarrierV1 for ProcessCarrierV1 {
    fn open_v1(&self) -> Result<CarrierStreamV1, String> {
        spawn_v1(&self.program, &self.args)
    }

    fn describe_v1(&self) -> Value {
        json!({"kind": "process", "program": self.program, "args": self.args})
    }
}

/// The SSH client a carrier runs when its configuration names none.
pub(crate) const DEFAULT_SSH_CLIENT_V1: &str = "/usr/bin/ssh";

/// `DEFAULT_SSH_CLIENT_V1` as a path, for a configuration's default.
pub(crate) fn default_ssh_client_v1() -> PathBuf {
    PathBuf::from(DEFAULT_SSH_CLIENT_V1)
}

/// Linux OpenSSH to a host's actor, through a persistent multiplexed master (§6.1).
#[cfg(any(target_os = "linux", test))]
pub(crate) struct SshCarrierV1 {
    /// The OpenSSH client: an absolute Linux path outside `/mnt`, by default `/usr/bin/ssh`.
    pub(crate) client: PathBuf,
    /// The actor's host, as the client names it.
    pub(crate) host: String,
    /// The multiplexed master's control socket.
    pub(crate) control_path: PathBuf,
    /// How long the master outlives its last stream, in seconds.
    pub(crate) control_persist_seconds: u64,
    /// The actor's command on the host, one word per argument.
    pub(crate) remote_command: Vec<String>,
}

#[cfg(any(target_os = "linux", test))]
impl SshCarrierV1 {
    /// The argument vector after the client: batch mode, the master's options, the host, then
    /// the remote command after `--`, each of its words single-quoted for the remote shell.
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
        argv.extend(self.remote_command.iter().map(|word| shell_quote_v1(word)));
        argv
    }

    /// Checks the client at runtime (ruling 1) and returns the version it reports. It is
    /// refused unless this is Linux, the client is an absolute path outside `/mnt` (also once
    /// its links are resolved), and `<client> -V` reports OpenSSH and not OpenSSH for Windows.
    pub(crate) fn check_client_v1(&self) -> Result<String, String> {
        if std::env::consts::OS != "linux" {
            return Err(format!(
                "the SSH carrier is Linux OpenSSH only, and this is {}",
                std::env::consts::OS
            ));
        }
        check_client_path_v1(&self.client)?;
        let resolved = std::fs::canonicalize(&self.client)
            .map_err(|e| format!("the SSH client {}: {e}", self.client.display()))?;
        check_client_path_v1(&resolved)?;
        let output = Command::new(&self.client)
            .arg("-V")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("the SSH client {} -V: {e}", self.client.display()))?;
        if !output.status.success() {
            return Err(format!(
                "the SSH client {} -V exited with {}",
                self.client.display(),
                output.status
            ));
        }
        // OpenSSH prints its version on stderr.
        let printed = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        openssh_version_v1(&printed)
    }
}

/// One remote-command word, single-quoted for the remote shell, with each `'` written as
/// `'\''`: OpenSSH joins the words after the host with spaces into one command line for that
/// shell, so each word must reach it as exactly one literal word.
#[cfg(any(target_os = "linux", test))]
fn shell_quote_v1(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

/// The client path rule (ruling 1): an absolute path outside `/mnt`, where WSL mounts the
/// Windows drives and with them Windows OpenSSH.
#[cfg(any(target_os = "linux", test))]
fn check_client_path_v1(client: &Path) -> Result<(), String> {
    if !client.is_absolute() {
        return Err(format!(
            "the SSH client {} is not an absolute path",
            client.display()
        ));
    }
    if client.starts_with("/mnt") {
        return Err(format!(
            "the SSH client {} lies under /mnt/, where the Windows drives are mounted",
            client.display()
        ));
    }
    Ok(())
}

/// The version line of what `ssh -V` printed, refused unless the output names OpenSSH and does
/// not name OpenSSH for Windows.
#[cfg(any(target_os = "linux", test))]
fn openssh_version_v1(printed: &str) -> Result<String, String> {
    if printed.contains("OpenSSH_for_Windows") {
        return Err(format!(
            "the SSH client is OpenSSH for Windows: {}",
            printed.trim()
        ));
    }
    printed
        .lines()
        .map(str::trim)
        .find(|line| line.contains("OpenSSH"))
        .map(str::to_string)
        .ok_or_else(|| format!("the SSH client is not OpenSSH: {:?}", printed.trim()))
}

#[cfg(target_os = "linux")]
impl CarrierV1 for SshCarrierV1 {
    fn open_v1(&self) -> Result<CarrierStreamV1, String> {
        self.check_client_v1()?;
        spawn_v1(&self.client, &self.argv_v1())
    }

    fn describe_v1(&self) -> Value {
        json!({"kind": "ssh", "client": self.client, "host": self.host,
            "control_path": self.control_path,
            "control_persist_seconds": self.control_persist_seconds,
            "remote_command": self.remote_command})
    }
}

/// Unit tests for the carriers' launch rules and the child guard.
#[cfg(test)]
mod tests {
    use super::*;

    /// An SSH carrier with the default client for `remote_command`.
    fn ssh_v1(remote_command: &[&str]) -> SshCarrierV1 {
        SshCarrierV1 {
            client: default_ssh_client_v1(),
            host: "peer".into(),
            control_path: PathBuf::from("/run/e3/master.sock"),
            control_persist_seconds: 600,
            remote_command: remote_command.iter().map(|word| word.to_string()).collect(),
        }
    }

    /// The master's options come first, then the host, then the quoted remote command.
    #[test]
    fn the_ssh_carrier_runs_the_actor_after_its_master_options() {
        let carrier = ssh_v1(&["/opt/e3/actor", "--pooled-actor-v1"]);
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
                "'/opt/e3/actor'",
                "'--pooled-actor-v1'",
            ]
        );
    }

    /// A word with a space and a quote, and an empty word, each reach the remote shell as one
    /// literal word.
    #[test]
    fn a_remote_word_with_a_space_and_a_quote_stays_one_literal_word() {
        let carrier = ssh_v1(&["/opt/e3/actor", "it's a b", ""]);
        let argv = carrier.argv_v1();
        assert_eq!(
            argv[argv.len() - 3..].to_vec(),
            ["'/opt/e3/actor'", r"'it'\''s a b'", "''"]
        );
    }

    /// Only OpenSSH that is not its Windows port passes the version rule.
    #[test]
    fn only_openssh_that_is_not_the_windows_port_passes() {
        assert_eq!(
            openssh_version_v1("OpenSSH_9.6p1 Ubuntu-3ubuntu13.5, OpenSSL 3.0.13 30 Jan 2024\n"),
            Ok("OpenSSH_9.6p1 Ubuntu-3ubuntu13.5, OpenSSL 3.0.13 30 Jan 2024".to_string())
        );
        for refused in [
            "OpenSSH_for_Windows_9.5p1, LibreSSL 3.8.2\r\n",
            "Dropbear v2022.83\n",
            "",
        ] {
            assert!(openssh_version_v1(refused).is_err(), "{refused:?}");
        }
    }

    /// The client is an absolute path outside `/mnt`, by whole components.
    #[cfg(unix)]
    #[test]
    fn the_client_is_an_absolute_path_outside_mnt() {
        for accepted in ["/usr/bin/ssh", "/mntx/ssh"] {
            assert!(
                check_client_path_v1(Path::new(accepted)).is_ok(),
                "{accepted}"
            );
        }
        for refused in [
            "ssh",
            "bin/ssh",
            "/mnt/c/Windows/System32/OpenSSH/ssh.exe",
            "//mnt/c/ssh.exe",
        ] {
            assert!(
                check_client_path_v1(Path::new(refused)).is_err(),
                "{refused}"
            );
        }
    }

    /// The runtime check refuses every platform but Linux, and on Linux a client outside the
    /// path rule before it is run.
    #[test]
    fn the_client_check_refuses_off_linux_and_outside_the_path_rule() {
        let mut carrier = ssh_v1(&["/opt/e3/actor"]);
        if std::env::consts::OS != "linux" {
            let refused = carrier.check_client_v1().err();
            assert!(refused.is_some_and(|error| error.contains("Linux")));
            return;
        }
        for client in ["/mnt/c/Windows/System32/OpenSSH/ssh.exe", "ssh"] {
            carrier.client = PathBuf::from(client);
            assert!(carrier.check_client_v1().is_err(), "{client}");
        }
    }

    /// The loopback carrier verifies the learner's own executable, describes its digest and
    /// refuses a worker count outside the actor's range before launching anything.
    #[test]
    fn the_learner_executable_carrier_launches_only_its_own_build() {
        // A test binary is its own build: its file's digest is the learner's build digest.
        assert_eq!(
            learner_executable_v1().unwrap(),
            std::env::current_exe().unwrap()
        );
        let carrier = LearnerExecutableCarrierV1 { workers: 2 };
        assert_eq!(
            carrier.describe_v1(),
            json!({"kind": "learner_executable", "workers": 2,
                "executable_sha256": own_build_v1().unwrap()})
        );
        for workers in [0, MAX_WORKERS_V1 + 1] {
            let refused = LearnerExecutableCarrierV1 { workers }.open_v1().err();
            assert!(
                refused.is_some_and(|error| error.contains("workers")),
                "{workers}"
            );
        }
    }

    /// A stream carries bytes both ways, and its child exits once its stdin closes.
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

    /// A dropped stream ends a child that would not exit on its own.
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
