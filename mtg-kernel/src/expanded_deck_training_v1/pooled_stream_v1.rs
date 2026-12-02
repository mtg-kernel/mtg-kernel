//! Pooled collection (E3, design v5 §4): the backend's selection and configuration.
//!
//! The backend is chosen by a process option (`--pooled-stream-v1 ABS_TRANSPORT.json`), never by
//! a run-config member, so `run.json`, every command and every receipt keep the in-process run's
//! bytes. The option's transport file, the build and the power-loss claim go to the external
//! journal's header, which is the launch receipt; the journal lives outside the run store.

use super::pooled_journal_v1::JournalV1;
use super::*;
use std::sync::{Arc, Mutex, OnceLock};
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
}

/// The transport file of `--pooled-stream-v1`. Peers come with the transport (M1b); without them
/// every slot is played by the learner host's own workers.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TransportFileV1 {
    pub(crate) schema: String,
    pub(crate) lineage: String,
    /// Absolute directory for the external journal; it must lie outside the run store.
    pub(crate) journal_directory: PathBuf,
    #[serde(default = "default_lease_term_ms")]
    pub(crate) lease_term_ms: u64,
}

fn default_lease_term_ms() -> u64 {
    600_000
}

static CONFIGURED: OnceLock<PooledConfigV1> = OnceLock::new();

/// The backend for this process, when `--pooled-stream-v1` selected it.
pub(crate) fn configured_v1() -> Option<&'static PooledConfigV1> {
    CONFIGURED.get()
}

/// The power-loss claim in force (§7.7): ext4 on Unix targets; elsewhere process-crash
/// consistency only.
pub(crate) fn power_loss_claim_v1() -> &'static str {
    if cfg!(unix) {
        "unix: directory entries synced through their parents (ext4 data mounts and the Linux guest)"
    } else {
        "process-crash consistency only: no portable directory sync on this target"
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
    let bytes =
        fs::read(transport_path).map_err(|e| format!("{}: {e}", transport_path.display()))?;
    let transport: TransportFileV1 = serde_json::from_slice(&bytes).map_err(err)?;
    ensure(
        transport.schema == TRANSPORT_SCHEMA_V1,
        "unknown pooled transport schema",
    )?;
    ensure(
        transport.journal_directory.is_absolute(),
        "the journal directory must be absolute",
    )?;
    ensure(
        !transport.journal_directory.starts_with(run_output_root),
        "the pooled journal must lie outside the run store",
    )?;
    fs::create_dir_all(&transport.journal_directory).map_err(err)?;
    let path = transport.journal_directory.join("pooled-journal.jsonl");
    let receipt = json!({
        "option": "--pooled-stream-v1", "transport_sha256": hex(&Sha256::digest(&bytes)),
        "transport": transport, "build": build, "power_loss_claim": power_loss_claim_v1(),
        "run_output_root": run_output_root,
    });
    let journal = if path.exists() {
        let mut journal = JournalV1::reopen_v1(&path)?;
        journal.append_v1(&json!({"kind": "restart", "launch_receipt": receipt}))?;
        journal
    } else {
        JournalV1::create_v1(&path, receipt)?
    };
    let config = PooledConfigV1 {
        lineage: transport.lineage,
        lease_term: Duration::from_millis(transport.lease_term_ms),
        journal: Arc::new(Mutex::new(journal)),
    };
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
