//! Pooled collection (E3, design v5 §4): the backend's selection and configuration.
//!
//! The backend is chosen by a process option (`--pooled-stream-v1 ABS_TRANSPORT.json`), never by
//! a run-config member, so `run.json`, every command and every receipt keep the in-process run's
//! bytes. The option's transport file, the build and the power-loss claim go to the external
//! journal's header, which is the launch receipt; the journal lives outside the run store.

use super::pooled_carrier_v1::{CarrierV1, LearnerExecutableCarrierV1};
use super::pooled_commit_v1::{BatchCommitterV1, RunStopV1};
use super::pooled_journal_v1::JournalV1;
use super::pooled_receiver_v1::{PeerSessionV1, ReceiverHooksV1, ReceiverSettingsV1, ReceiverV1};
use super::*;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

pub(crate) const TRANSPORT_SCHEMA_V1: &str = "mtg-kernel-pooled-transport/v1";

/// What the pooled backend needs for every collection of the run.
#[derive(Clone)]
pub(crate) struct PooledConfigV1 {
    /// Lineage digest for the batch audit slot (§9).
    pub(crate) lineage: String,
    /// How long a lease lasts before its slot may be reissued (§7.1).
    pub(crate) lease_term: Duration,
    /// The run's external journal, shared by every batch.
    pub(crate) journal: Arc<Mutex<JournalV1>>,
    /// Batches this process sealed that wait for their commit gate, by iteration.
    pub(super) sealed: Arc<Mutex<BTreeMap<u64, Arc<BatchCommitterV1>>>>,
    /// The receiver and its admitted peers, when the transport names any (M1b).
    pub(super) remote: Option<RemotePlayV1>,
    /// The run-wide stop (amendment A1), shared by every committer and the receiver.
    pub(super) run_stop: Arc<RunStopV1>,
    /// How long the commit gate waits for received frames to be judged.
    pub(super) gate_wait: Duration,
}

/// Remote play for a run: the receiver, its sessions and whether local workers also play.
#[derive(Clone)]
pub(crate) struct RemotePlayV1 {
    pub(crate) receiver: Arc<ReceiverV1>,
    pub(crate) peers: Vec<Arc<PeerSessionV1>>,
    /// Off: local workers play only while no peer is alive, and otherwise run the cross-checks
    /// (the 100% remote case).
    pub(crate) local_play: bool,
}

impl PooledConfigV1 {
    pub(crate) fn new_v1(
        lineage: String,
        lease_term: Duration,
        journal: Arc<Mutex<JournalV1>>,
    ) -> Self {
        Self {
            lineage,
            lease_term,
            journal,
            sealed: Arc::default(),
            remote: None,
            run_stop: Arc::default(),
            gate_wait: Duration::from_secs(600),
        }
    }

    /// The same configuration with remote play; the receiver shares the run's stop.
    pub(crate) fn with_remote_v1(mut self, remote: RemotePlayV1) -> Self {
        self.run_stop = remote.receiver.run_stop_v1();
        self.remote = Some(remote);
        self
    }

    /// Holds a sealed batch for its iteration's commit gate.
    pub(super) fn hold_sealed_v1(&self, committer: Arc<BatchCommitterV1>) {
        self.sealed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(committer.batch_v1(), committer);
    }

    /// The commit gate for iteration `batch` (§7.3): `publish` writes its `complete.json` only if
    /// this process sealed the batch and nothing has stopped it since. A batch sealed by an
    /// earlier process waits for pooled recovery (M1c), so the gate refuses it.
    pub(super) fn publish_complete_v1<T>(
        &self,
        batch: u64,
        publish: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let committer = self
            .sealed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&batch)
            .ok_or_else(|| {
                format!(
                    "pooled batch {batch} was not sealed by this process; its complete.json is \
                     not written without pooled recovery"
                )
            })?;
        let published = committer.commit_with_v1(self.gate_wait, publish)?;
        // Committed: the batch's identities are retained for the learner epoch (revision 2
        // §4.1), so every late frame is still judged.
        if let Some(remote) = &self.remote {
            remote.receiver.retire_batch_v1(batch);
        }
        Ok(published)
    }
}

/// Publishes iteration `batch`'s `complete.json` through `publish`: through the commit gate when
/// `--pooled-stream-v1` selected the pooled backend, directly otherwise.
pub(crate) fn publish_iteration_complete_v1<T>(
    batch: u64,
    publish: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    match configured_v1() {
        Some(config) => config.publish_complete_v1(batch, publish),
        None => publish(),
    }
}

/// The transport file of `--pooled-stream-v1`. Without peers every slot is played by the learner
/// host's own workers.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TransportFileV1 {
    pub(crate) schema: String,
    pub(crate) lineage: String,
    /// Absolute directory for the external journal; it must lie outside the run store.
    pub(crate) journal_directory: PathBuf,
    #[serde(default = "default_lease_term_ms")]
    pub(crate) lease_term_ms: u64,
    #[serde(default)]
    pub(crate) peers: Vec<PeerConfigV1>,
    #[serde(default = "default_local_play")]
    pub(crate) local_play: bool,
    #[serde(default)]
    pub(crate) receiver: ReceiverSettingsV1,
}

fn default_lease_term_ms() -> u64 {
    600_000
}

fn default_local_play() -> bool {
    true
}

/// One actor of the transport file.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PeerConfigV1 {
    pub(crate) name: String,
    pub(crate) carrier: CarrierConfigV1,
    /// Leases the actor holds at a time (its workers).
    pub(crate) workers: usize,
}

/// How the learner reaches an actor (M1b design revision 6 §1): the learner's own executable as
/// a local process, or Linux OpenSSH.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum CarrierConfigV1 {
    LearnerExecutable {},
    Ssh {
        host: String,
        control_path: PathBuf,
        control_persist_seconds: u64,
        remote_command: Vec<String>,
        #[serde(default = "super::pooled_carrier_v1::default_ssh_client_v1")]
        client: PathBuf,
    },
}

impl CarrierConfigV1 {
    fn carrier_v1(&self, workers: usize) -> Result<Box<dyn CarrierV1>, String> {
        match self {
            Self::LearnerExecutable {} => Ok(Box::new(LearnerExecutableCarrierV1 { workers })),
            #[cfg(target_os = "linux")]
            Self::Ssh {
                host,
                control_path,
                control_persist_seconds,
                remote_command,
                client,
            } => Ok(Box::new(super::pooled_carrier_v1::SshCarrierV1 {
                host: host.clone(),
                control_path: control_path.clone(),
                control_persist_seconds: *control_persist_seconds,
                remote_command: remote_command.clone(),
                client: client.clone(),
            })),
            #[cfg(not(target_os = "linux"))]
            Self::Ssh { .. } => Err(
                "the SSH carrier is Linux OpenSSH only: no other OpenSSH carries records".into(),
            ),
        }
    }
}

/// Opens every peer of the transport: a session per actor, admitted only with this build. Each
/// batch's pinned command is written under the journal directory, outside the store.
fn open_remote_v1(
    transport: &TransportFileV1,
    journal: &Arc<Mutex<JournalV1>>,
) -> Result<Option<RemotePlayV1>, String> {
    if transport.peers.is_empty() {
        return Ok(None);
    }
    let receiver = ReceiverV1::new_v1(
        transport.receiver.clone(),
        transport.lineage.clone(),
        Arc::clone(journal),
        transport.journal_directory.join("commands"),
        Duration::from_millis(transport.lease_term_ms),
        ReceiverHooksV1::default(),
    )?;
    let peers = transport
        .peers
        .iter()
        .map(|peer| {
            let stream = peer.carrier.carrier_v1(peer.workers)?.open_v1()?;
            // A carrier stream ends through its child's handle, which the session owns.
            receiver.open_session_v1(&peer.name, peer.workers, stream, None)
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Some(RemotePlayV1 {
        receiver,
        peers,
        local_play: transport.local_play,
    }))
}

static CONFIGURED: OnceLock<PooledConfigV1> = OnceLock::new();

/// Selects the pooled backend for the rest of this test process with `config`, as
/// [`configure_v1`] does from a transport file. The trainer's §5.2 exit runs it in a child test
/// process, with actors in the process, since the backend is chosen once per process.
#[cfg(test)]
pub(crate) fn configure_for_test_v1(config: PooledConfigV1) -> Result<(), String> {
    CONFIGURED
        .set(config)
        .map_err(|_| "the pooled backend was already configured".to_string())
}

/// The backend for this process, when `--pooled-stream-v1` selected it.
pub(crate) fn configured_v1() -> Option<&'static PooledConfigV1> {
    CONFIGURED.get()
}

/// The filesystem class of `path` (§7.7): on Linux, the type of the mount holding its nearest
/// existing ancestor, from `/proc/self/mountinfo`; `unknown` elsewhere or when unreadable.
pub(crate) fn filesystem_class_v1(path: &Path) -> String {
    #[cfg(target_os = "linux")]
    {
        let existing = path
            .ancestors()
            .find_map(|ancestor| fs::canonicalize(ancestor).ok());
        if let (Some(existing), Ok(table)) = (existing, fs::read_to_string("/proc/self/mountinfo"))
        {
            if let Some(class) = filesystem_class_in_v1(&table, &existing) {
                return class;
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = path;
    "unknown".into()
}

/// The filesystem type in a mountinfo `table` of the mount whose mount point is the longest one
/// containing `path`. A later line at the same mount point shadows an earlier one.
#[cfg(any(target_os = "linux", test))]
fn filesystem_class_in_v1(table: &str, path: &Path) -> Option<String> {
    let mut best: Option<(usize, String)> = None;
    for line in table.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let Some(separator) = fields.iter().position(|field| *field == "-") else {
            continue;
        };
        let (Some(mount_point), Some(class)) = (fields.get(4), fields.get(separator + 1)) else {
            continue;
        };
        let mount_point = unescape_mountinfo_v1(mount_point);
        let mount_point = Path::new(&mount_point);
        if path.starts_with(mount_point) {
            let depth = mount_point.components().count();
            if best.as_ref().is_none_or(|(deepest, _)| depth >= *deepest) {
                best = Some((depth, (*class).to_string()));
            }
        }
    }
    best.map(|(_, class)| class)
}

/// Undoes mountinfo's octal escapes (`\040` for a space, and so on).
#[cfg(any(target_os = "linux", test))]
fn unescape_mountinfo_v1(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escape = bytes.get(index + 1..index + 4).filter(|digits| {
            bytes[index] == b'\\' && digits.iter().all(|digit| (b'0'..=b'7').contains(digit))
        });
        match escape {
            Some(digits) => {
                out.push(
                    digits
                        .iter()
                        .fold(0u8, |value, digit| value.wrapping_mul(8) + (digit - b'0')),
                );
                index += 4;
            }
            None => {
                out.push(bytes[index]);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The power-loss claim in force (§7.7): survival through the durability boundary only on ext4
/// under Linux (in the WSL guest, also assuming the host honors guest flushes); everywhere else,
/// process-crash consistency only.
pub(crate) fn power_loss_claim_v1(filesystem_class: &str) -> &'static str {
    let guest = cfg!(target_os = "linux")
        && fs::read_to_string("/proc/sys/kernel/osrelease")
            .is_ok_and(|release| release.to_ascii_lowercase().contains("microsoft"));
    match (
        cfg!(target_os = "linux") && filesystem_class == "ext4",
        guest,
    ) {
        (true, false) => "power loss: every new entry synced through its parent, on ext4",
        (true, true) => {
            "power loss: every new entry synced through its parent, on ext4 in the WSL guest, \
             assuming the host honors guest flushes (untested)"
        }
        (false, _) => "process-crash consistency only",
    }
}

/// Selects the pooled backend for the rest of the process: reads the transport file, refuses a
/// journal inside the run store, opens the run's journal and writes the launch receipt as its
/// header (or a restart record when the journal already exists).
pub(crate) fn configure_v1(
    transport_path: &Path,
    run_output_root: &Path,
    build: Value,
) -> Result<(), String> {
    ensure(
        transport_path.is_absolute(),
        "--pooled-stream-v1 needs an absolute transport path",
    )?;
    // Absolute, so the journal-outside-the-store check below compares like with like.
    let run_output_root = &std::path::absolute(run_output_root).map_err(err)?;
    let bytes =
        fs::read(transport_path).map_err(|e| format!("{}: {e}", transport_path.display()))?;
    let transport: TransportFileV1 = serde_json::from_slice(&bytes).map_err(err)?;
    ensure(
        transport.schema == TRANSPORT_SCHEMA_V1,
        "unknown pooled transport schema",
    )?;
    transport.receiver.check_typed_workspace_v1()?;
    ensure(
        transport.journal_directory.is_absolute(),
        "the journal directory must be absolute",
    )?;
    ensure(
        !transport.journal_directory.starts_with(run_output_root),
        "the pooled journal must lie outside the run store",
    )?;
    // Every new level synced through its parent (§7.5 item 4), before the journal's own entry.
    super::pooled_commit_v1::create_durable_directories_v1(&transport.journal_directory)?;
    let path = transport.journal_directory.join("pooled-journal.jsonl");
    let filesystem_class = filesystem_class_v1(run_output_root);
    let receipt = json!({
        "option": "--pooled-stream-v1", "transport_sha256": hex(&Sha256::digest(&bytes)),
        "transport": transport, "build": build, "filesystem_class": filesystem_class,
        "power_loss_claim": power_loss_claim_v1(&filesystem_class),
        "run_output_root": run_output_root,
    });
    let journal = Arc::new(Mutex::new(if path.exists() {
        let mut journal = JournalV1::reopen_v1(&path)?;
        journal.append_v1(&json!({"kind": "restart", "launch_receipt": receipt}))?;
        journal
    } else {
        JournalV1::create_v1(&path, receipt)?
    }));
    // Sessions open at launch; their epoch and admitted actors are part of the receipt.
    let remote = open_remote_v1(&transport, &journal)?;
    if let Some(remote) = &remote {
        let peers: Vec<Value> = remote
            .peers
            .iter()
            .map(|peer| json!({"name": peer.name}))
            .collect();
        journal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .append_v1(&json!({"kind": "sessions",
                "epoch": remote.receiver.epoch_v1(), "peers": peers}))?;
    }
    let mut config = PooledConfigV1::new_v1(
        transport.lineage,
        Duration::from_millis(transport.lease_term_ms),
        journal,
    );
    if let Some(remote) = remote {
        config = config.with_remote_v1(remote);
    }
    CONFIGURED
        .set(config)
        .map_err(|_| "the pooled backend was already configured".to_string())
}

/// The batch index of a collect directory `.../iterations/<j>/attempt-<k>/collect` (0 when the
/// path has another shape, as in unit tests).
pub(crate) fn batch_of_collect_dir_v1(collect: &Path) -> u64 {
    collect
        .parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .and_then(|name| name.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filesystem_class_is_the_deepest_mount_holding_the_path() {
        let table = "\
22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw
30 22 0:26 / /srv rw,relatime shared:2 - xfs /dev/sdb1 rw
31 30 0:27 / /srv/work rw,relatime shared:3 - ext4 /dev/sdc1 rw
32 22 0:28 / /mnt/with\\040space rw - tmpfs tmpfs rw
33 31 0:29 / /srv/work rw,relatime shared:4 - btrfs /dev/sdd1 rw
";
        let class = |path: &str| filesystem_class_in_v1(table, Path::new(path));
        assert_eq!(class("/home/run").as_deref(), Some("ext4"));
        assert_eq!(class("/srv/other").as_deref(), Some("xfs"));
        assert_eq!(
            class("/srv/work/run").as_deref(),
            Some("btrfs"),
            "a later mount shadows"
        );
        assert_eq!(
            class("/srv/workshop").as_deref(),
            Some("xfs"),
            "whole components only"
        );
        assert_eq!(class("/mnt/with space/run").as_deref(), Some("tmpfs"));
        assert_eq!(filesystem_class_in_v1("", Path::new("/x")), None);
    }

    #[test]
    fn power_loss_is_claimed_only_on_linux_ext4() {
        assert_eq!(power_loss_claim_v1("xfs"), "process-crash consistency only");
        assert_eq!(
            power_loss_claim_v1("unknown"),
            "process-crash consistency only"
        );
        assert_eq!(
            power_loss_claim_v1("ext4").starts_with("power loss"),
            cfg!(target_os = "linux")
        );
    }

    #[test]
    fn a_collect_directory_names_its_batch() {
        assert_eq!(
            batch_of_collect_dir_v1(Path::new("/run/iterations/000017/attempt-000000/collect")),
            17
        );
        assert_eq!(batch_of_collect_dir_v1(Path::new("/tmp/collect")), 0);
    }
}
