//! The signed file that admits a by-name census. It is a page for people with
//! exactly one form for programs. The caller brings its SHA-256, so the file
//! can't vouch for itself. A file that is wrong in any way is an error. It
//! never counts as "no file".
//!
//! `program` holds what this program can know, and each value has to be the
//! one of the run. `starter` holds the rest. It goes into the run record as it
//! stands, and nothing in it is checked here.

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::ops::Range;

/// A longer file is refused.
pub const MAX_BYTES: usize = 64 * 1024;
const SCHEMA: &str = "census-authorization/v1";
/// The one scope whose games may count.
const CENSUS: &str = "confirming-census";
/// A trial of a signed run has this in front of its scope and of its
/// namespace, and no other run has it in front of either.
const REHEARSAL: &str = "rehearsal-";
/// `byte-check` compares two machines. It and both rehearsals go the same way
/// as the census and never count.
const SCOPES: [&str; 4] = [
    CENSUS,
    "byte-check",
    "rehearsal-confirming-census",
    "rehearsal-byte-check",
];

/// A signed file that fits its run.
pub(super) struct Signed {
    pub sha256: String,
    pub scope: &'static str,
    /// The signed entry that is the run, and the block that holds it.
    pub range: Value,
    pub starter: Map<String, Value>,
}

impl Signed {
    /// `here` holds this run's own values under the names of `program`. Only
    /// `blocks` and `parts` are missing there: the file alone says how the
    /// schedule's `count` games are divided, and `games` has to be one entry.
    pub fn read(
        file: &[u8],
        sha256: &str,
        here: &Map<String, Value>,
        games: &Range<u64>,
        count: u64,
    ) -> Result<Self, String> {
        if file.len() > MAX_BYTES {
            return Err(format!("the signed file is longer than {MAX_BYTES} bytes"));
        }
        let found = format!("{:x}", Sha256::digest(file));
        if found != sha256 {
            return Err(format!("the signed file has SHA-256 {found}, not {sha256}"));
        }
        let text = std::str::from_utf8(file).map_err(|e| format!("signed file: {e}"))?;
        // This parser refuses a name that stands twice, at any depth.
        let form = crate::rl::parse_strict_json_value(form_text(text)?)
            .map_err(|e| format!("signed form: {e}"))?;
        let mut form = object("the signed form", form)?;
        let mut take = |name: &str| form.remove(name).ok_or(format!("{name} isn't signed"));
        let (schema, scope) = (take("schema")?, take("scope")?);
        let mut program = object("program", take("program")?)?;
        let starter = object("starter", take("starter")?)?;
        if let Some(name) = form.keys().next() {
            return Err(format!("the signed form has the unknown name {name:?}"));
        }
        if schema != SCHEMA {
            return Err(format!("schema {schema} isn't {SCHEMA:?}"));
        }
        let scope = SCOPES
            .into_iter()
            .find(|&known| scope == known)
            .ok_or(format!("unknown scope {scope}"))?;
        let range = signed_range(&mut program, games, count)?;
        same_values(&program, here)?;
        // The name is the run's own by now.
        let name = &program["namespace"];
        let rehearsed = |text: &str| text.starts_with(REHEARSAL);
        if rehearsed(scope) != name.as_str().is_some_and(rehearsed) {
            return Err(format!("namespace {name} doesn't go with scope {scope:?}"));
        }
        Ok(Self {
            sha256: found,
            scope,
            range,
            starter,
        })
    }

    pub fn qualifies(&self) -> bool {
        self.scope == CENSUS
    }
}

fn object(what: &str, value: Value) -> Result<Map<String, Value>, String> {
    match value {
        Value::Object(map) => Ok(map),
        other => Err(format!("{what} has to be an object, not {other}")),
    }
}

/// The text between the only line "```json" and the next line "```".
fn form_text(text: &str) -> Result<&str, String> {
    if text.contains('\r') {
        return Err("the signed file has CR line ends".into());
    }
    let (mut at, mut start, mut found) = (0, None, None);
    for line in text.split('\n') {
        let next = at + line.len() + 1;
        match (line, start) {
            ("```json", None) if found.is_none() => start = Some(next),
            ("```json", _) => return Err("the signed file has two forms".into()),
            ("```", Some(from)) => {
                found = Some(&text[from..at]);
                start = None;
            }
            _ => {}
        }
        at = next;
    }
    if start.is_some() {
        return Err("the signed form has no end".into());
    }
    found.ok_or("the signed file has no form".into())
}

/// Takes `blocks` and `parts` out of `program` and finds the run there. It
/// has to be exactly one entry. The blocks follow each other from game 0 to
/// the end of the schedule. The parts are what is left of a block after a
/// confirmed hang.
fn signed_range(
    program: &mut Map<String, Value>,
    games: &Range<u64>,
    count: u64,
) -> Result<Value, String> {
    let mut take = |name: &str| -> Result<Vec<[u64; 2]>, String> {
        let list = program.remove(name).ok_or(format!("{name} isn't signed"))?;
        serde_json::from_value(list).map_err(|e| format!("{name}: {e}"))
    };
    let (blocks, parts) = (take("blocks")?, take("parts")?);
    let mut next = 0;
    for &[start, end] in &blocks {
        if start != next || end <= start {
            return Err(format!(
                "blocks: [{start}, {end}) doesn't follow game {next}"
            ));
        }
        next = end;
    }
    if next != count {
        return Err(format!("blocks end at {next}, the schedule at {count}"));
    }
    let block_of = |[start, end]: [u64; 2]| {
        let mut blocks = blocks.iter();
        blocks.find(|block| block[0] <= start && end <= block[1])
    };
    let mut next = 0;
    for &[start, end] in &parts {
        let whole = blocks.contains(&[start, end]);
        if start < next || end <= start || whole || block_of([start, end]).is_none() {
            return Err(format!(
                "parts: [{start}, {end}) isn't the next part of one block"
            ));
        }
        next = end;
    }
    let entry = [games.start, games.end];
    let list = match (blocks.contains(&entry), parts.contains(&entry)) {
        (true, _) => "blocks",
        (_, true) => "parts",
        _ => return Err(format!("games {entry:?} are no entry of blocks or parts")),
    };
    Ok(json!({"list": list, "entry": entry, "block": block_of(entry)}))
}

/// Every name on either side has the same value on the other one. A value
/// that this run doesn't have can't be signed.
fn same_values(signed: &Map<String, Value>, here: &Map<String, Value>) -> Result<(), String> {
    let say = |value: Option<&Value>| value.map_or("nothing".into(), Value::to_string);
    for name in signed.keys().chain(here.keys()) {
        let (signed, here) = (signed.get(name), here.get(name));
        if signed != here || here == Some(&Value::Null) {
            return Err(format!(
                "{name}: the file says {}, this run {}",
                say(signed),
                say(here)
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run with this name against a file with this scope. The rest of the
    /// signed values is tested with whole runs, in the example.
    fn read(name: &str, scope: &str) -> Result<Signed, String> {
        let here = json!({"namespace": name});
        let form = json!({
            "schema": SCHEMA, "scope": scope, "starter": {},
            "program": {"namespace": name, "blocks": [[0, 2]], "parts": []},
        });
        let page = format!("```json\n{form}\n```\n");
        let sha256 = format!("{:x}", Sha256::digest(&page));
        Signed::read(
            page.as_bytes(),
            &sha256,
            here.as_object().unwrap(),
            &(0..2),
            2,
        )
    }

    #[test]
    fn issue1342_a_rehearsal_needs_its_own_name_and_never_counts() {
        let [census, byte_check, rehearsals @ ..] = SCOPES;
        for name in [
            // The two signed runs and other real names.
            "census-dealt-r4",
            "byte-check-r4",
            "census-dealt-r5",
            "invented",
            // Almost the mark.
            "rehearsal",
            "Rehearsal-1",
            " rehearsal-1",
            "census-rehearsal-1",
        ] {
            for scope in rehearsals {
                let error = read(name, scope).err().unwrap();
                assert!(error.contains(name) && error.contains(scope), "{error}");
            }
            assert!(read(name, census).unwrap().qualifies(), "{name}");
            assert!(!read(name, byte_check).unwrap().qualifies(), "{name}");
        }
        for name in ["rehearsal-1", "rehearsal-census-dealt-r4", "rehearsal-"] {
            for scope in [census, byte_check] {
                let error = read(name, scope).err().unwrap();
                assert!(error.contains(name) && error.contains(scope), "{error}");
            }
            for scope in rehearsals {
                let signed = read(name, scope).unwrap();
                assert_eq!(signed.scope, scope);
                assert!(!signed.qualifies(), "{scope}");
            }
        }
        // No other scope, whatever the name is.
        for scope in [
            "rehearsal",
            "rehearsal-",
            "rehearsal-census",
            "rehearsal-rehearsal-byte-check",
            "rehearsal-confirming-census ",
        ] {
            for name in ["rehearsal-1", "invented"] {
                let error = read(name, scope).err().unwrap();
                assert!(error.contains("unknown scope"), "{scope}: {error}");
            }
        }
    }
}
