//! Pooled collection (E3, design v5 §7.5 and §7.8): the external journal.
//!
//! One append-only file of JSON lines, outside the run store, created once with `create_new`.
//! Its directory entry is made durable through the parent directory when the journal is created
//! (Unix; other targets claim process-crash consistency only, as the store's own primitive does).
//! Every append is written and synced before it returns; a group of records shares one sync.
//!
//! **Its role.** The journal records each slot's identity before the slot is marked complete, so a
//! remote sender is acknowledged only after its record and its identity are durable. It also holds
//! failure receipts, late and conflicting submissions, and stop evidence. It is never an
//! expectation in recovery: recovery regenerates every open batch on the learner host (§7.6).
//!
//! **Reading.** A process crash can leave a torn final line. The reader returns every complete
//! record and reports a torn tail separately; any malformed line before the last is an error.

// Remote ingest (M1b) is the production caller of the parts only tests reach today.
#![allow(dead_code)]

use serde_json::Value;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The journal's first line names its format and the run it belongs to.
pub(crate) const JOURNAL_SCHEMA_V1: &str = "mtg-kernel-pooled-journal/v1";

pub(crate) struct JournalV1 {
    path: PathBuf,
    file: File,
}

/// Syncs a directory so a new entry in it survives power loss (Unix). Other targets have no
/// portable directory sync; there the journal claims process-crash consistency only.
fn sync_directory_v1(directory: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        File::open(directory)
            .and_then(|handle| handle.sync_all())
            .map_err(|e| format!("{}: {e}", directory.display()))?;
    }
    #[cfg(not(unix))]
    {
        let _ = directory;
    }
    Ok(())
}

impl JournalV1 {
    /// Creates the journal at `path` (which must not exist), writes its header line and makes the
    /// file and its directory entry durable.
    pub(crate) fn create_v1(path: &Path, header: Value) -> Result<Self, String> {
        let parent = path.parent().ok_or("a journal needs a parent directory")?;
        let file = OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let mut journal = Self {
            path: path.to_path_buf(),
            file,
        };
        let mut first = serde_json::Map::new();
        first.insert("schema".into(), Value::from(JOURNAL_SCHEMA_V1));
        first.insert("header".into(), header);
        journal.append_all_v1(&[Value::Object(first)])?;
        sync_directory_v1(parent)?;
        Ok(journal)
    }

    /// Opens an existing journal to continue it after a restart (recovery appends a restart
    /// record; nothing earlier is rewritten).
    pub(crate) fn reopen_v1(path: &Path) -> Result<Self, String> {
        let file = OpenOptions::new()
            .append(true)
            .open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self {
            path: path.to_path_buf(),
            file,
        })
    }

    pub(crate) fn path_v1(&self) -> &Path {
        &self.path
    }

    /// Appends one record and syncs it before returning.
    pub(crate) fn append_v1(&mut self, record: &Value) -> Result<(), String> {
        self.append_all_v1(std::slice::from_ref(record))
    }

    /// Appends several records with one write and one sync (group commit).
    pub(crate) fn append_all_v1(&mut self, records: &[Value]) -> Result<(), String> {
        let mut buffer = Vec::new();
        for record in records {
            serde_json::to_writer(&mut buffer, record).map_err(|e| e.to_string())?;
            buffer.push(b'\n');
        }
        self.file
            .write_all(&buffer)
            .and_then(|_| self.file.sync_data())
            .map_err(|e| format!("{}: {e}", self.path.display()))
    }
}

/// Every complete record of a journal, its header included, and whether a torn final line (a
/// crash in the middle of an append) was dropped.
pub(crate) fn read_journal_v1(path: &Path) -> Result<(Vec<Value>, bool), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut records = Vec::new();
    let mut lines = bytes.split(|byte| *byte == b'\n').peekable();
    let mut torn = false;
    while let Some(line) = lines.next() {
        let last = lines.peek().is_none();
        if line.is_empty() {
            continue;
        }
        match serde_json::from_slice::<Value>(line) {
            Ok(record) if !last || bytes.ends_with(b"\n") => records.push(record),
            Ok(_) | Err(_) if last => torn = true,
            Ok(_) => unreachable!("only the last line can lack its newline"),
            Err(error) => {
                return Err(format!(
                    "{}: malformed record before the end: {error}",
                    path.display()
                ))
            }
        }
    }
    match records.first() {
        Some(first) if first["schema"] == JOURNAL_SCHEMA_V1 => Ok((records, torn)),
        _ => Err(format!("{}: not a pooled journal", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("pooled-journal-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn records_round_trip_and_group_commits_share_one_write() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("journal.jsonl");
        let mut journal = JournalV1::create_v1(&path, json!({"lineage": "x"})).unwrap();
        journal
            .append_v1(&json!({"kind": "identity", "slot": 3}))
            .unwrap();
        journal
            .append_all_v1(&[
                json!({"kind": "identity", "slot": 4}),
                json!({"kind": "identity", "slot": 5}),
            ])
            .unwrap();
        let (records, torn) = read_journal_v1(&path).unwrap();
        assert!(!torn);
        assert_eq!(records.len(), 4);
        assert_eq!(records[0]["header"]["lineage"], "x");
        assert_eq!(records[3]["slot"], 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_journal_is_created_once() {
        let dir = temp_dir("once");
        let path = dir.join("journal.jsonl");
        JournalV1::create_v1(&path, json!({})).unwrap();
        assert!(JournalV1::create_v1(&path, json!({})).is_err());
        let mut reopened = JournalV1::reopen_v1(&path).unwrap();
        reopened.append_v1(&json!({"kind": "restart"})).unwrap();
        assert_eq!(read_journal_v1(&path).unwrap().0.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_torn_final_line_is_dropped_and_reported_but_earlier_damage_is_an_error() {
        let dir = temp_dir("torn");
        let path = dir.join("journal.jsonl");
        let mut journal = JournalV1::create_v1(&path, json!({})).unwrap();
        journal
            .append_v1(&json!({"kind": "identity", "slot": 0}))
            .unwrap();
        drop(journal);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.extend_from_slice(b"{\"kind\":\"identity\",\"sl");
        std::fs::write(&path, &bytes).unwrap();
        let (records, torn) = read_journal_v1(&path).unwrap();
        assert!(torn);
        assert_eq!(records.len(), 2);
        // A complete final record without its newline is also a torn append.
        std::fs::write(
            &path,
            [&bytes[..bytes.len() - 22], b"{\"kind\":\"x\"}"].concat(),
        )
        .unwrap();
        assert!(read_journal_v1(&path).unwrap().1);
        // Damage before the last line is not a torn append.
        let mut damaged = std::fs::read(&path).unwrap();
        damaged.splice(0..0, b"not json\n".iter().copied());
        std::fs::write(&path, &damaged).unwrap();
        assert!(read_journal_v1(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
