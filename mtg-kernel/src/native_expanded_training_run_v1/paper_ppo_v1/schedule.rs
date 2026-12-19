//! Independent reconstruction of the Python schedule, including the physical
//! seats. No deck, alternate start, policy path or retry seed comes from stdin.

use crate::expanded_deck_training_v1::{ExpandedDeckListV1, ExpandedEpisodeV1};
use crate::policy_surface_v5::CombatDecisionsV1 as Combat;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const DOMAIN: &str = "kernel-paper-rl06-draft-v1";
const LABELS: [&str; 9] = [
    "Wildfire/c19a76864de9",
    "Rally/1e349fa4fa7a",
    "Affinity/84a9eab1c406",
    "Elves/0643b1494373",
    "Spy/4d47f8a74557",
    "Burn/767fd2c27db3",
    "Terror/9f78b1c320c4",
    "CawGates/e20cd1d12a56",
    "Faeries/a8c6f236b1b4",
];

pub(super) const SCHEMA: &str = "kernel-paper-ppo/v1";
pub(super) const GAMES: usize = 1620;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Arm {
    Entities,
    Net8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Role {
    Current,
    Previous,
    G115,
    Basilisk1,
    Basilisk2,
}

impl Role {
    pub(super) fn combat(self, arm: Arm) -> Combat {
        match (arm, self) {
            (Arm::Entities, Self::Current | Self::Previous) => Combat::Xmage,
            _ => Combat::Legacy,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Job {
    Training { training_seed: u64, block: u8 },
    Development { opponent: Role, seat: u8 },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    pub schema: String,
    pub arm: Arm,
    pub job: Job,
    pub width: usize,
    pub schedule_sha256: String,
}

pub(super) struct Entry {
    pub episode: ExpandedEpisodeV1,
    pub opponent: Role,
    pub combat: [Combat; 2],
}

impl Entry {
    pub(super) fn role(&self, seat: u8) -> Role {
        if seat == self.episode.learner_seat {
            Role::Current
        } else {
            self.opponent
        }
    }
}

fn seed(key: impl Serialize) -> u64 {
    let bytes = Sha256::digest(serde_json::to_vec(&key).expect("a fixed tuple"));
    u64::from_be_bytes(bytes[..8].try_into().unwrap()) >> 11
}

fn decks() -> Result<Vec<ExpandedDeckListV1>, String> {
    let mut decks = Vec::new();
    for label in LABELS {
        let (name, _) = label.split_once('/').unwrap();
        let registered = crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(name)
            .map_err(|e| format!("invalid paper registration {name}: {e:?}"))?;
        let cards = registered.registered_configuration();
        decks.push(ExpandedDeckListV1 {
            label: label.to_owned(),
            mainboard: cards.mainboard().to_vec(),
            sideboard: cards.sideboard().to_vec(),
        });
    }
    // Independently verified in opening_receipt_v1 with the Python registrations.
    if format!("{:x}", Sha256::digest(serde_json::to_vec(&decks).unwrap()))
        != "d404e66d8a3ce3d3d48c8e5a61cc094923be0a5523f0be8206b8c6dca954746c"
    {
        return Err("paper deck identities changed".into());
    }
    Ok(decks)
}

fn entry(
    id: String,
    seed: u64,
    starting_player: u8,
    learner_seat: u8,
    decks: [&ExpandedDeckListV1; 2],
    opponent: Role,
    arm: Arm,
) -> Entry {
    let mut registered = decks.map(Clone::clone);
    let mut combat = [Role::Current.combat(arm), opponent.combat(arm)];
    if learner_seat == 1 {
        registered.swap(0, 1);
        combat.swap(0, 1);
    }
    Entry {
        episode: ExpandedEpisodeV1 {
            id,
            seed,
            starting_player,
            learner_seat,
            selected: registered.clone(),
            registered,
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 200_000,
            opponent: None,
            opponent_search: None,
            opponent_kind: None,
            cube_flat_action_contract: false,
            hand_knowledge_by_name_v2: false,
            flat_v9: false,
            max_stack_objects: None,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            priority_windows: None,
            london_keep_offset: None,
            deck_format: None,
        },
        opponent,
        combat,
    }
}

fn training(
    arm: Arm,
    training_seed: u64,
    block: u8,
    decks: &[ExpandedDeckListV1],
) -> Result<Vec<Entry>, String> {
    if !(1..=50).contains(&block) || !(0..9).any(|i| seed((DOMAIN, "train", i)) == training_seed) {
        return Err("unknown training seed or block".into());
    }
    let mut units = Vec::with_capacity(GAMES / 2);
    for a in 0..9 {
        for b in 0..9 {
            for repeat in 0..10 {
                let stream = |name| seed((DOMAIN, name, training_seed, block, a, b, repeat));
                let opponent = match repeat {
                    0..=2 => Role::Current,
                    3..=7 => Role::Previous,
                    _ => Role::G115,
                };
                units.push((
                    stream("order"),
                    a,
                    b,
                    stream("training_deal"),
                    ((a + b + repeat) % 2) as u8,
                    opponent,
                ));
            }
        }
    }
    units.sort_by_key(|u| u.0);
    let mut games = Vec::with_capacity(GAMES);
    for (i, (_, a, b, deal, first, opponent)) in units.into_iter().enumerate() {
        for seat in 0..=1 {
            let id = format!("rl06-t{training_seed}-b{block:02}-u{i:03}-s{seat}");
            games.push(entry(
                id,
                deal,
                first,
                seat,
                [&decks[a], &decks[b]],
                opponent,
                arm,
            ));
        }
    }
    Ok(games)
}

fn development(
    arm: Arm,
    opponent: Role,
    seat: u8,
    decks: &[ExpandedDeckListV1],
) -> Result<Vec<Entry>, String> {
    let name = match opponent {
        Role::G115 => "g115",
        Role::Basilisk1 => "basilisk1",
        Role::Basilisk2 => "basilisk2",
        _ => return Err("development requires a fixed opponent".into()),
    };
    if seat > 1 {
        return Err("bad development seat".into());
    }
    let mut games = Vec::with_capacity(972);
    for (a, own) in decks.iter().enumerate() {
        for (b, other) in decks.iter().enumerate() {
            let names = [own, other].map(|d| d.label.split_once('/').unwrap().0);
            for repeat in 0..12 {
                let deal = seed((DOMAIN, "development", names[0], names[1], repeat));
                let first = ((a + b + repeat) % 2) as u8;
                let index = games.len() * 2 + usize::from(seat);
                let id = format!("rl06-dev-{name}-{index:04}");
                games.push(entry(id, deal, first, seat, [own, other], opponent, arm));
            }
        }
    }
    Ok(games)
}

pub(super) fn digest(entries: &[Entry]) -> String {
    let mut hash = Sha256::new();
    for game in entries {
        let e = &game.episode;
        let row = (
            &e.id,
            e.seed,
            e.starting_player,
            e.learner_seat,
            e.registered.each_ref().map(|d| &d.label),
            game.opponent,
            game.combat,
        );
        hash.update(serde_json::to_vec(&row).unwrap());
        hash.update(b"\n");
    }
    format!("{hash:x}", hash = hash.finalize())
}

impl Config {
    pub(super) fn checked(&self) -> Result<Vec<Entry>, String> {
        if self.schema != SCHEMA
            || !(1..=256).contains(&self.width)
            || crate::card_def::KERNEL_CARDDB_HASH != 0x0777_a480_28de_38d7
        {
            return Err("expected Pauper v34, paper schema and width in 1..=256".into());
        }
        let decks = decks()?;
        let entries = match self.job {
            Job::Training {
                training_seed,
                block,
            } => training(self.arm, training_seed, block, &decks)?,
            Job::Development { opponent, seat } => development(self.arm, opponent, seat, &decks)?,
        };
        if digest(&entries) != self.schedule_sha256 {
            return Err("native paper schedule and caller disagree".into());
        }
        Ok(entries)
    }
}
