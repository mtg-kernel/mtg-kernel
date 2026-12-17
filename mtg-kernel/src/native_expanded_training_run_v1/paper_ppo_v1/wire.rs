//! Private, synchronous parent/child pipe. A u32 little-endian JSON length
//! precedes each header and reply. Batch headers are followed by a packed
//! buffer of little-endian arrays. Each array starts with its u32 count.
//! One reply per round echoes the hash of that exact header and buffer.
use super::{flat::FlatEncoder, schedule::Role, seat, Entry, Game, GameReceipt, Score};
use crate::policy_surface_v5::CombatDecisionsV1 as Combat;
use crate::xmage_graph_v1::{CandidateV1, DecisionTypeV1};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

const MAX_REPLY: usize = 16 << 20;
const MAX_PACKET: usize = 128 << 20;

fn message(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub(super) fn read<T: DeserializeOwned>(input: &mut impl Read) -> Result<T, String> {
    let mut len = [0u8; 4];
    input.read_exact(&mut len).map_err(message)?;
    let n = u32::from_le_bytes(len) as usize;
    if n == 0 || n > MAX_REPLY {
        return Err("paper reply exceeds limit or is empty".into());
    }
    let mut buf = vec![0u8; n];
    input.read_exact(&mut buf).map_err(message)?;
    serde_json::from_slice(&buf).map_err(message)
}

fn send(output: &mut impl Write, header: &[u8], payload: &[u8]) -> Result<(), String> {
    if header.len() > MAX_PACKET || payload.len() > MAX_PACKET {
        return Err("paper message exceeds limit".into());
    }
    output
        .write_all(&(header.len() as u32).to_le_bytes())
        .map_err(message)?;
    output.write_all(header).map_err(message)?;
    output.write_all(payload).map_err(message)?;
    output.flush().map_err(message)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    request_sha256: String,
    scores: Vec<Score>,
}

pub(super) fn scores(
    input: &mut impl Read,
    request: &str,
    count: usize,
) -> Result<Vec<Score>, String> {
    let reply: Reply = read(input)?;
    if reply.request_sha256 != request || reply.scores.len() != count {
        return Err("stale or incomplete paper reply".into());
    }
    Ok(reply.scores)
}

#[derive(Serialize)]
struct Row {
    game: usize,
    step: u64,
    actor: u8,
    role: Role,
    physical: u64,
    substep: u32,
    count: u32,
    actions: u32,
    // None denotes FlatV4. Otherwise the historical ActionEncoder ordinal.
    head: Option<i32>,
}

#[derive(Default)]
pub(super) struct Batch {
    flat: FlatEncoder,
    bytes: Vec<u8>,
}

fn array<T: Copy, const N: usize>(
    bytes: &mut Vec<u8>,
    data: &[T],
    encode: fn(T) -> [u8; N],
) -> Result<(), String> {
    let size = data.len().saturating_mul(N).saturating_add(4);
    if size > MAX_PACKET.saturating_sub(bytes.len()) {
        return Err("paper batch exceeds 128 MiB".into());
    }
    bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
    bytes.reserve(size);
    for &v in data {
        bytes.extend_from_slice(&encode(v));
    }
    Ok(())
}

impl Batch {
    fn push(&mut self, game: &Game, entry: &Entry) -> Result<Row, String> {
        let d = game.decision()?;
        let actor = seat(d);
        let head = match entry.combat[usize::from(actor)] {
            Combat::Xmage => {
                let g = game.session.xmage_graph_v1(false).ok_or("missing graph")?;
                if g.candidates.len() != d.legal_action_count as usize {
                    return Err("wrong graph action count".into());
                }
                let boolean = g.decision_type == DecisionTypeV1::ChooseUse;
                let mut live = Vec::with_capacity(g.candidates.len());
                for candidate in g.candidates {
                    live.push(match candidate {
                        CandidateV1::UseFalse if boolean => 0,
                        CandidateV1::UseTrue if boolean => 1,
                        CandidateV1::Node(i) if !boolean && (i as usize) < g.ids.len() => i as i32,
                        _ => return Err("unresolved paper action node".into()),
                    });
                }
                for data in [
                    &g.ids,
                    &g.values,
                    &g.edge_child,
                    &g.edge_parent,
                    &g.edge_label,
                    &live,
                ] {
                    array(&mut self.bytes, data, i32::to_le_bytes)?;
                }
                Some(g.decision_type as i32)
            }
            Combat::Legacy => {
                let view = self.flat.encode(&game.session)?;
                if view.action_features.len() != d.legal_action_count as usize * 195 {
                    return Err("wrong net-8 action count".into());
                }
                for data in [
                    view.state,
                    view.object_features,
                    view.edge_features,
                    view.action_features,
                    view.action_ref_features,
                ] {
                    array(&mut self.bytes, data, f32::to_le_bytes)?;
                }
                for data in [
                    view.object_card_ids,
                    view.object_groups,
                    view.edge_source_indices,
                    view.edge_target_indices,
                    view.action_ref_action_indices,
                    view.action_ref_node_indices,
                ] {
                    array(&mut self.bytes, data, i64::to_le_bytes)?;
                }
                None
            }
        };
        Ok(Row {
            game: game.ordinal,
            step: d.step,
            actor,
            role: entry.role(actor),
            physical: d.physical_decision_id,
            substep: d.substep_index,
            count: d.substep_count,
            actions: d.legal_action_count,
            head,
        })
    }

    pub(super) fn send(
        &mut self,
        output: &mut impl Write,
        games: &[Game],
        entries: &[Entry],
        round: u64,
        selected: &[u32],
    ) -> Result<String, String> {
        self.bytes.clear();
        let rows = games
            .iter()
            .map(|g| self.push(g, &entries[g.ordinal]))
            .collect::<Result<Vec<_>, _>>()?;
        let header = serde_json::to_vec(&serde_json::json!({
            "round":round, "selected":selected, "rows":rows, "bytes":self.bytes.len()
        }))
        .map_err(message)?;
        let digest = Sha256::new()
            .chain_update(&header)
            .chain_update(&self.bytes)
            .finalize();
        send(output, &header, &self.bytes)?;
        Ok(format!("{digest:x}"))
    }
}

#[derive(Serialize)]
struct Completion<'a> {
    round: u64,
    selected: &'a [u32],
    schedule_sha256: &'a str,
    games: Vec<GameReceipt>,
    targets: Vec<[f32; 2]>,
}

pub(super) fn complete(
    output: &mut impl Write,
    round: u64,
    selected: &[u32],
    schedule_sha256: &str,
    games: Vec<GameReceipt>,
    targets: Vec<[f32; 2]>,
) -> Result<(), String> {
    let header = serde_json::to_vec(&Completion {
        round,
        selected,
        schedule_sha256,
        games,
        targets,
    })
    .map_err(message)?;
    send(output, &header, &[])
}
