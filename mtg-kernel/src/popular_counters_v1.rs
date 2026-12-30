//! Additional named counters for the December catalog. Each row is tied to
//! one battlefield incarnation. Retain the old row for last known information
//! and transfers, without granting it to the next incarnation.
use crate::card_def::Keywords;
use crate::eternal_legacy_e9a_v1::live_link;
use crate::ids::{ObjectId, PlayerId};
use crate::state::{GameState, ObjectLinkV4, Zone};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StateV1(Vec<CounterRow>);

impl StateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::hash::Hash for StateV1 {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if !self.is_empty() {
            b"popular-counters/v1".hash(state);
            self.0.hash(state);
        }
    }
}

fn write_state(state: &mut GameState) -> &mut StateV1 {
    &mut state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .popular_counters
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CounterV1 {
    Flying,
    Deathtouch,
    Indestructible,
    Quest,
}

impl CounterV1 {
    pub const ALL: [Self; 4] = [
        Self::Flying,
        Self::Deathtouch,
        Self::Indestructible,
        Self::Quest,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Flying => "flying",
            Self::Deathtouch => "deathtouch",
            Self::Indestructible => "indestructible",
            Self::Quest => "quest",
        }
    }

    fn keyword(self) -> Keywords {
        match self {
            Self::Flying => Keywords::FLYING,
            Self::Deathtouch => Keywords::DEATHTOUCH,
            Self::Indestructible => Keywords::INDESTRUCTIBLE,
            Self::Quest => Keywords::NONE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
struct CounterRow {
    host: ObjectLinkV4,
    kind: CounterV1,
    amount: i32,
    timestamp: u64,
}

fn counter_rows(state: &GameState, host: ObjectLinkV4) -> impl Iterator<Item = &CounterRow> {
    state
        .eternal_v1
        .as_ref()
        .into_iter()
        .flat_map(|s| &s.popular_counters.0)
        .filter(move |row| row.host == host && row.amount > 0)
}

pub fn counter_count(state: &GameState, object: ObjectId, kind: CounterV1) -> i32 {
    counter_count_at(state, live_link(state, object), kind)
}

pub(crate) fn counter_count_at(state: &GameState, host: ObjectLinkV4, kind: CounterV1) -> i32 {
    counter_rows(state, host)
        .find(|r| r.kind == kind)
        .map_or(0, |r| r.amount)
}

pub(crate) fn remove_counter(state: &mut GameState, object: ObjectId, kind: CounterV1) {
    let host = live_link(state, object);
    if let Some(row) = write_state(state)
        .0
        .iter_mut()
        .find(|r| r.host == host && r.kind == kind && r.amount > 0)
    {
        row.amount -= 1;
    }
}

pub(crate) fn counter_keywords(state: &GameState, object: ObjectId) -> Keywords {
    if state.objects.get(object).zone != Zone::Battlefield {
        return Keywords::NONE;
    }
    counter_rows(state, live_link(state, object))
        .filter(|row| {
            row.kind != CounterV1::Quest
                && crate::continuous_characteristics_v1::grant_survives(
                    state,
                    object,
                    row.timestamp,
                )
        })
        .fold(Keywords::NONE, |keys, row| keys | row.kind.keyword())
}

pub(crate) fn add_counter(
    state: &mut GameState,
    target: ObjectId,
    player: PlayerId,
    kind: CounterV1,
    n: i32,
) -> Result<(), String> {
    let amount = crate::doubling_season_v48::counter_amount(
        state,
        target,
        player,
        crate::doubling_season_v48::CounterOriginV48::Effect,
        n,
    )?;
    if amount == 0 {
        return Ok(());
    }
    let host = live_link(state, target);
    let timestamp = if kind == CounterV1::Quest {
        0
    } else {
        crate::engine::next_timestamp(state)
    };
    let rows = &mut write_state(state).0;
    if let Some(row) = rows.iter_mut().find(|r| r.host == host && r.kind == kind) {
        row.amount = row
            .amount
            .checked_add(amount)
            .ok_or("named counter overflow")?;
        row.timestamp = timestamp;
    } else {
        rows.push(CounterRow {
            host,
            kind,
            amount,
            timestamp,
        });
    }
    Ok(())
}

/// Older rows are retained as last known information for Essence transfer.
/// The host generation keeps them off a returned permanent.
pub(crate) fn transfer_counters(
    state: &mut GameState,
    source: ObjectLinkV4,
    target: ObjectId,
    player: PlayerId,
) -> Result<(), String> {
    let rows = counter_rows(state, source).copied().collect::<Vec<_>>();
    for row in rows {
        add_counter(state, target, player, row.kind, row.amount)?;
    }
    Ok(())
}

/// One visible permanent in schema 5. The link identifies its public row
/// without revealing a face-down printing or retaining an old incarnation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicCountersV1 {
    pub host: ObjectLinkV4,
    pub counts: Vec<(CounterV1, i32)>,
}

/// Follow public battlefield order and then the public phasing record.
/// Never expose the internal row order, timestamps or last known information.
pub(crate) fn public_counts(state: &GameState) -> Vec<PublicCountersV1> {
    if state
        .eternal_v1
        .as_ref()
        .is_none_or(|s| s.popular_counters.is_empty())
    {
        return Vec::new();
    }
    let battlefield =
        crate::eternal_legacy_e9a_v1::battlefield(state).map(|object| live_link(state, object));
    let phased = crate::eternal_e5a_v1::phasing::records(state)
        .into_iter()
        .map(|record| record.object);
    battlefield
        .chain(phased)
        .filter_map(|host| {
            let counts: Vec<_> = CounterV1::ALL
                .into_iter()
                .filter_map(|kind| {
                    let n = counter_count_at(state, host, kind);
                    (n > 0).then_some((kind, n))
                })
                .collect();
            (!counts.is_empty()).then_some(PublicCountersV1 { host, counts })
        })
        .collect()
}
