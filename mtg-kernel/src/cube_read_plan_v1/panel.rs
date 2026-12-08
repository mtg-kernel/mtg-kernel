//! PR4 round A4 item B: a dose panel's provenance. `panel.json` is assembled
//! from the bound, accepted prep-panel execution of its run, exactly as
//! `tools/cube_v1/read_plans.py`'s `assemble_panel` assembles a dose panel
//! (layout c: per seat, one common opponent C(P) dealt from the pool minus the
//! seat's 45 cards, and its four games, each on both arms), with the dealer it
//! needs (`deal.py`'s pool, constants and ordered draws, and
//! `deal_common.py`'s C(P)). The pin is the digest of those canonical bytes:
//! derived once where prep-panel's execution is accepted, and every use of
//! the pin rebuilds the bytes and compares them whole.

use super::*;

/// `deal_common.COMMON_KEY`: the dealer rule of C(P).
pub const COMMON_DEAL_KEY: &str = "cube_deal_common_v1";
const COLORS: [&str; 5] = ["W", "U", "B", "R", "G"];
const COMMON_GAMES: u64 = 4;
const MAX_CARD_ID: u64 = 65_535;
/// PR4 round A4: the largest deck a constants document may ask for, in both
/// dealers (`deal.MAX_DECK_SIZE`), so a pinned document never asks for an
/// unbounded deck.
pub const MAX_DECK_SIZE: u64 = 65_535;
const BASIC_SPLIT: &str = "even_first_colour_extra";
const CONSTANT_KEYS: [&str; 6] = [
    "deck_size",
    "colours_per_seat",
    "nonland_spells",
    "nonbasic_lands",
    "basic_split",
    "pairs_per_update",
];

#[derive(Debug, Clone)]
struct DealerCard {
    id: u64,
    colors: Vec<String>,
}

/// `deal.validate_pool`'s result: the active pool's spells and nonbasic lands,
/// in file order, and the basic land of each colour.
#[derive(Debug, Clone)]
pub struct DealerPool {
    spells: Vec<DealerCard>,
    nonbasic_lands: Vec<DealerCard>,
    basic_id_by_color: BTreeMap<String, u64>,
}

/// `deal.validate_constants`' result (the keys the dose dealer reads).
#[derive(Debug, Clone)]
pub struct DealConstants {
    deck_size: u64,
    colours_per_seat: u64,
    nonland_spells: u64,
    nonbasic_lands: u64,
}

fn dealer_err(message: impl Into<String>) -> PodRunnerError {
    plan_err(message)
}

/// A JSON integer as Python's `type(value) is int` reads it, within u64.
fn json_u64(value: &Value) -> Option<u64> {
    value.as_u64()
}

/// `deal.validate_pool` (PR4 round A4 item B).
pub fn validate_dealer_pool(doc: &Value) -> Result<DealerPool, PodRunnerError> {
    let doc = doc
        .as_object()
        .ok_or_else(|| dealer_err("pool must be a JSON object"))?;
    for key in ["kernel_carddb_hash", "spells", "nonbasic_lands", "basics"] {
        if !doc.contains_key(key) {
            return Err(dealer_err(format!("pool lacks required key {key:?}")));
        }
    }
    if doc["kernel_carddb_hash"]
        .as_str()
        .is_none_or(|hash| hash.trim().is_empty())
    {
        return Err(dealer_err(
            "pool lacks a non-empty string 'kernel_carddb_hash'",
        ));
    }
    let mut fenced = BTreeSet::new();
    if let Some(list) = doc.get("fenced") {
        let list = list
            .as_array()
            .ok_or_else(|| dealer_err("pool 'fenced' must be a list"))?;
        for entry in list {
            let name = entry
                .as_object()
                .and_then(|entry| entry.get("name"))
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    dealer_err("pool 'fenced' entry must be an object with string 'name'")
                })?;
            fenced.insert(name.to_owned());
        }
    }
    let mut seen = BTreeSet::new();
    let mut check_cards = |label: &str,
                           expected_land: bool|
     -> Result<Vec<(DealerCard, Option<Value>)>, PodRunnerError> {
        let cards = doc[label]
            .as_array()
            .ok_or_else(|| dealer_err(format!("pool {label:?} must be a list")))?;
        let mut out = Vec::with_capacity(cards.len());
        for (index, card) in cards.iter().enumerate() {
            let card = card
                .as_object()
                .ok_or_else(|| dealer_err(format!("pool {label}[{index}] must be an object")))?;
            let id = card
                .get("card_id")
                .and_then(json_u64)
                .filter(|id| *id <= MAX_CARD_ID)
                .ok_or_else(|| dealer_err(format!("pool {label}[{index}] has invalid card_id")))?;
            let name = card
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.trim().is_empty())
                .ok_or_else(|| dealer_err(format!("pool {label}[{index}] has invalid name")))?;
            if fenced.contains(name) {
                return Err(dealer_err(format!(
                    "pool {label} contains fenced card {name:?}"
                )));
            }
            let colors = card
                .get("colors")
                .and_then(Value::as_array)
                .and_then(|colors| {
                    colors
                        .iter()
                        .map(|color| {
                            color
                                .as_str()
                                .filter(|c| COLORS.contains(c))
                                .map(str::to_owned)
                        })
                        .collect::<Option<Vec<String>>>()
                })
                .ok_or_else(|| dealer_err(format!("pool {label}[{index}] has invalid colors")))?;
            if card.get("is_land").and_then(Value::as_bool) != Some(expected_land) {
                return Err(dealer_err(format!(
                    "pool {label}[{index}] has is_land other than {expected_land}"
                )));
            }
            if !seen.insert(id) {
                return Err(dealer_err(format!("pool contains duplicate card_id {id}")));
            }
            out.push((DealerCard { id, colors }, card.get("color").cloned()));
        }
        Ok(out)
    };
    let spells = check_cards("spells", false)?;
    let nonbasic_lands = check_cards("nonbasic_lands", true)?;
    let basics = check_cards("basics", true)?;
    let mut basic_id_by_color = BTreeMap::new();
    for (basic, color) in basics {
        let color = color
            .as_ref()
            .and_then(Value::as_str)
            .filter(|color| COLORS.contains(color))
            .ok_or_else(|| dealer_err("a basic land lacks a valid 'color'"))?;
        if basic_id_by_color
            .insert(color.to_owned(), basic.id)
            .is_some()
        {
            return Err(dealer_err(format!(
                "pool lists duplicate basic land for color {color:?}"
            )));
        }
    }
    if COLORS
        .iter()
        .any(|color| !basic_id_by_color.contains_key(*color))
    {
        return Err(dealer_err("pool lacks a basic land for a colour"));
    }
    Ok(DealerPool {
        spells: spells.into_iter().map(|(card, _)| card).collect(),
        nonbasic_lands: nonbasic_lands.into_iter().map(|(card, _)| card).collect(),
        basic_id_by_color,
    })
}

/// `deal.validate_constants` (PR4 round A4 item B): exactly its six keys,
/// each integer a u64, the deck at most [`MAX_DECK_SIZE`] cards.
pub fn validate_deal_constants(doc: &Value) -> Result<DealConstants, PodRunnerError> {
    let doc = doc
        .as_object()
        .ok_or_else(|| dealer_err("constants must be a JSON object"))?;
    if doc.len() != CONSTANT_KEYS.len() || CONSTANT_KEYS.iter().any(|key| !doc.contains_key(*key)) {
        return Err(dealer_err("constants hold exactly their six keys"));
    }
    let int = |key: &str| {
        json_u64(&doc[key]).ok_or_else(|| dealer_err(format!("constants {key} must be a u64")))
    };
    let deck_size = int("deck_size")?;
    let colours_per_seat = int("colours_per_seat")?;
    let nonland_spells = int("nonland_spells")?;
    let nonbasic_lands = int("nonbasic_lands")?;
    let pairs_per_update = int("pairs_per_update")?;
    if !(1..=MAX_DECK_SIZE).contains(&deck_size) {
        return Err(dealer_err(format!(
            "deck_size must be an integer in [1, {MAX_DECK_SIZE}]"
        )));
    }
    if !(1..=COLORS.len() as u64).contains(&colours_per_seat) {
        return Err(dealer_err("colours_per_seat must be an integer in [1, 5]"));
    }
    if nonland_spells
        .checked_add(nonbasic_lands)
        .is_none_or(|sum| sum > deck_size)
    {
        return Err(dealer_err(
            "nonland_spells + nonbasic_lands exceeds deck_size",
        ));
    }
    if doc["basic_split"].as_str() != Some(BASIC_SPLIT) {
        return Err(dealer_err(format!("basic_split must be {BASIC_SPLIT:?}")));
    }
    if pairs_per_update == 0 || !pairs_per_update.is_multiple_of(2) {
        return Err(dealer_err("pairs_per_update must be an even integer >= 1"));
    }
    Ok(DealConstants {
        deck_size,
        colours_per_seat,
        nonland_spells,
        nonbasic_lands,
    })
}

/// `deal_common.extract_card_ids`: the card ids of a pinned card index or cube
/// table document (a list of ids or of objects with `card_id`, an object with
/// `cards` whose entries may carry `card_id`, or one with `card_ids`).
pub fn extract_card_ids(source: &Value, label: &str) -> Result<BTreeSet<i128>, PodRunnerError> {
    let id_of = |value: &Value| -> Option<i128> {
        value
            .as_i64()
            .map(i128::from)
            .or_else(|| value.as_u64().map(i128::from))
    };
    let list = |items: &[Value]| -> Result<BTreeSet<i128>, PodRunnerError> {
        items
            .iter()
            .map(|item| {
                id_of(item)
                    .or_else(|| {
                        item.as_object()
                            .and_then(|item| item.get("card_id"))
                            .and_then(id_of)
                    })
                    .ok_or_else(|| dealer_err(format!("{label}: unsupported card entry")))
            })
            .collect()
    };
    match source {
        Value::Array(items) => list(items),
        Value::Object(fields) => {
            if let Some(Value::Array(cards)) = fields.get("cards") {
                let mut ids = BTreeSet::new();
                for entry in cards {
                    let entry = entry.as_object().ok_or_else(|| {
                        dealer_err(format!("{label}: cards entry must be an object"))
                    })?;
                    match entry.get("card_id") {
                        None | Some(Value::Null) => {}
                        Some(id) => {
                            ids.insert(id_of(id).ok_or_else(|| {
                                dealer_err(format!("{label}: card_id must be an integer"))
                            })?);
                        }
                    }
                }
                return Ok(ids);
            }
            if let Some(Value::Array(ids)) = fields.get("card_ids") {
                return list(ids);
            }
            Err(dealer_err(format!("{label}: cannot extract card ids")))
        }
        _ => Err(dealer_err(format!("{label}: cannot extract card ids"))),
    }
}

/// A rank key part: a colour letter or a card id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum RankKey {
    Text(String),
    Id(u64),
}

impl RankKey {
    fn value(&self) -> Value {
        match self {
            Self::Text(text) => Value::from(text.as_str()),
            Self::Id(id) => Value::from(*id),
        }
    }
}

/// `deal._draw_ordered`: `count` distinct items in the order of their SHA-256
/// rank keys (`key_prefix + [item key]` as compact JSON), ties by item key.
fn draw_ordered<T: Clone>(
    items: &[T],
    count: u64,
    key_prefix: &[Value],
    key: impl Fn(&T) -> RankKey,
) -> Result<Vec<T>, PodRunnerError> {
    let count = usize::try_from(count)
        .ok()
        .filter(|count| *count <= items.len())
        .ok_or_else(|| dealer_err(format!("cannot draw {count} items from {}", items.len())))?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let mut ranked: Vec<([u8; 32], RankKey, &T)> = items
        .iter()
        .map(|item| {
            let item_key = key(item);
            let mut parts = key_prefix.to_vec();
            parts.push(item_key.value());
            let text = serde_json::to_string(&parts).expect("a rank key is JSON");
            (Sha256::digest(text.as_bytes()).into(), item_key, item)
        })
        .collect();
    ranked.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    Ok(ranked
        .into_iter()
        .take(count)
        .map(|(_, _, item)| item.clone())
        .collect())
}

/// `deal_common.validate_pool_cards`: P is the seat's 45 card ids, each a card
/// of the active pool or a basic land, no nonbasic twice.
fn validate_pool_cards(pool: &DealerPool, cards: &[u16]) -> Result<(), PodRunnerError> {
    if cards.len() != POOL_CARDS {
        return Err(dealer_err(format!(
            "a seat's pool must be a list of {POOL_CARDS} card ids"
        )));
    }
    let known: BTreeSet<u64> = pool
        .spells
        .iter()
        .chain(&pool.nonbasic_lands)
        .map(|card| card.id)
        .collect();
    let basics: BTreeSet<u64> = pool.basic_id_by_color.values().copied().collect();
    let mut nonbasic = BTreeSet::new();
    for &id in cards {
        let id = u64::from(id);
        if !known.contains(&id) && !basics.contains(&id) {
            return Err(dealer_err(format!(
                "pool card id {id} is neither a card of the active pool nor a basic land"
            )));
        }
        if !basics.contains(&id) && !nonbasic.insert(id) {
            return Err(dealer_err("a seat's pool holds a nonbasic card twice"));
        }
    }
    Ok(())
}

/// The pinned sources every dealt nonbasic card must have a row in.
#[derive(Debug, Clone, Copy, Default)]
pub struct DealSources<'a> {
    pub card_index: Option<&'a BTreeSet<i128>>,
    pub cube_table: Option<&'a BTreeSet<i128>>,
}

/// `deal_common.deal_common_opponent`'s mainboard: C(P) for the seat's pool
/// `cards` at `(namespace, draft, seat, opponent)`.
#[allow(clippy::too_many_arguments)]
fn deal_common_opponent(
    pool: &DealerPool,
    constants: &DealConstants,
    cards: &[u16],
    namespace: &str,
    draft: u64,
    seat: u64,
    opponent: u64,
    sources: DealSources<'_>,
) -> Result<Vec<u16>, PodRunnerError> {
    validate_pool_cards(pool, cards)?;
    let basics: BTreeSet<u64> = pool.basic_id_by_color.values().copied().collect();
    let excluded: BTreeSet<u64> = cards
        .iter()
        .map(|id| u64::from(*id))
        .filter(|id| !basics.contains(id))
        .collect();
    let prefix = [
        Value::from(COMMON_DEAL_KEY),
        Value::from(namespace),
        Value::from(draft),
        Value::from(seat),
        Value::from(opponent),
    ];
    let keyed = |label: &str| {
        let mut key = prefix.to_vec();
        key.push(Value::from(label));
        key
    };
    let colors = draw_ordered(
        &COLORS.map(str::to_owned),
        constants.colours_per_seat,
        &keyed("colors"),
        |color| RankKey::Text(color.clone()),
    )?;
    let eligible: Vec<&DealerCard> = pool
        .spells
        .iter()
        .filter(|card| {
            !excluded.contains(&card.id) && card.colors.iter().all(|color| colors.contains(color))
        })
        .collect();
    if (eligible.len() as u64) < constants.nonland_spells {
        return Err(dealer_err(format!(
            "common opponent draft {draft} seat {seat} opponent {opponent}: need {} eligible spells, only {} remain",
            constants.nonland_spells,
            eligible.len()
        )));
    }
    let spells = draw_ordered(
        &eligible,
        constants.nonland_spells,
        &keyed("spells"),
        |card| RankKey::Id(card.id),
    )?;
    let lands: Vec<&DealerCard> = pool
        .nonbasic_lands
        .iter()
        .filter(|card| !excluded.contains(&card.id))
        .collect();
    if (lands.len() as u64) < constants.nonbasic_lands {
        return Err(dealer_err(format!(
            "common opponent draft {draft} seat {seat} opponent {opponent}: need {} nonbasic lands, only {} remain",
            constants.nonbasic_lands,
            lands.len()
        )));
    }
    let lands = draw_ordered(
        &lands,
        constants.nonbasic_lands,
        &keyed("nonbasic_lands"),
        |card| RankKey::Id(card.id),
    )?;
    let dealt: Vec<u64> = spells.iter().chain(&lands).map(|card| card.id).collect();
    for &id in &dealt {
        let row = i128::from(id);
        if sources.card_index.is_some_and(|ids| !ids.contains(&row)) {
            return Err(dealer_err(format!(
                "common opponent dealt nonbasic {id} has no row in pinned card_index"
            )));
        }
        if sources.cube_table.is_some_and(|ids| !ids.contains(&row)) {
            return Err(dealer_err(format!(
                "common opponent dealt nonbasic {id} has no row in pinned cube_table"
            )));
        }
    }
    // `deal._split_basics`, even_first_colour_extra.
    let basic_count = constants.deck_size - constants.nonland_spells - constants.nonbasic_lands;
    let (base, extra) = (
        basic_count / colors.len() as u64,
        basic_count % colors.len() as u64,
    );
    let mut mainboard = dealt;
    for (index, color) in colors.iter().enumerate() {
        let copies = base + u64::from((index as u64) < extra);
        let id = pool.basic_id_by_color[color];
        mainboard.extend(std::iter::repeat_n(id, copies as usize));
    }
    mainboard.sort_unstable();
    mainboard
        .into_iter()
        .map(|id| u16::try_from(id).map_err(|_| dealer_err("a dealt card id exceeds u16")))
        .collect()
}

/// `read_plans._focal`: the focal deck is player 0 at even slots.
fn focal(slot: u64, focal: u32, opponent: u32, chair: u8) -> ([u32; 2], [Option<u8>; 2]) {
    if slot.is_multiple_of(2) {
        ([focal, opponent], [Some(chair), None])
    } else {
        ([opponent, focal], [None, Some(chair)])
    }
}

/// The dealer documents a dose panel is assembled from, with their digests
/// (the panel's `inputs`) and the pinned sources its dealt cards must be in.
#[derive(Debug, Clone, Copy)]
pub struct PanelDealer<'a> {
    pub pool: &'a Value,
    pub pool_sha256: &'a str,
    pub constants: &'a Value,
    pub constants_sha256: &'a str,
    pub sources: DealSources<'a>,
}

/// One unit's panel entry: its seeds, the seats' pools, the dealt common
/// opponents (decks 3s + 2) and the 64 games of layout c.
fn dose_panel_draft(
    namespace: &str,
    run: &str,
    unit: u64,
    pools: &[Vec<u16>],
    pool: &DealerPool,
    constants: &DealConstants,
    sources: DealSources<'_>,
) -> Result<PanelDraftEntry, PodRunnerError> {
    let seeds = PodSeeds {
        draft_seed: Some(seed(&[
            SeedPart::Str(namespace),
            SeedPart::Str("draft"),
            SeedPart::Str(run),
            SeedPart::Int(unit),
        ])?),
        pod_seed: Some(seed(&[
            SeedPart::Str(namespace),
            SeedPart::Str("pod"),
            SeedPart::Str(run),
            SeedPart::Int(unit),
        ])?),
        league_seed: None,
        draft_seed_namespace: Some(namespace.to_owned()),
        pod_seed_namespace: Some(namespace.to_owned()),
    };
    let mut opponents = Vec::with_capacity(SEATS);
    let mut games = Vec::new();
    for s in 0..SEATS {
        let cards = pools
            .get(s)
            .ok_or_else(|| dealer_err(format!("unit {unit} has no pool for seat {s}")))?;
        let seat = s as u64;
        let mainboard =
            deal_common_opponent(pool, constants, cards, namespace, unit, seat, 0, sources)?;
        let origin = DealtOrigin {
            function: COMMON_DEAL_KEY.to_owned(),
            key: serde_json::json!([COMMON_DEAL_KEY, namespace, unit, seat, 0]),
        };
        let opponent = 3 * s as u32 + 2;
        opponents.push(PlanDeck {
            deck: opponent,
            source: DeckSource::Dealt,
            chair: None,
            build: None,
            builder: BuilderRef {
                kind: BuilderKind::Dealt,
                pin: Some(BuilderPin::Dealt(origin.clone())),
            },
            cards: Some(mainboard),
            dealt: Some(origin),
            row: DeckRow::Opponent,
        });
        for j in 0..COMMON_GAMES {
            let game_seed = seed(&[
                SeedPart::Str(namespace),
                SeedPart::Str("game"),
                SeedPart::Str(run),
                SeedPart::Int(unit),
                SeedPart::Int(seat),
                SeedPart::Int(0),
                SeedPart::Int(j),
            ])?;
            for arm in 0..2u32 {
                let (decks, chairs) = focal(j, 3 * s as u32 + arm, opponent, s as u8);
                games.push(PlanGame {
                    game: (8 * seat + 2 * j) as u32 + arm,
                    group: (4 * seat + j) as u32,
                    role: GameRole::Common,
                    pairing: None,
                    decks,
                    chairs,
                    seat_rule: SeatRule::Schedule,
                    game_seed,
                    episode: j,
                });
            }
        }
    }
    Ok(PanelDraftEntry {
        unit,
        seeds,
        pools: pools.to_vec(),
        opponents,
        games,
        built: None,
    })
}

/// PR4 round A4 item B: one unit's dose panel entry from the seats' pools and
/// the dealer's documents, as `read_plans.assemble_panel` builds it: the
/// conformance suite compares it with `read_plans.py`'s, byte for byte.
pub fn dose_panel_draft_entry(
    namespace: &str,
    run: &str,
    unit: u64,
    pools: &[Vec<u16>],
    dealer: &PanelDealer<'_>,
) -> Result<PanelDraftEntry, PodRunnerError> {
    let pool = validate_dealer_pool(dealer.pool)?;
    let constants = validate_deal_constants(dealer.constants)?;
    dose_panel_draft(
        namespace,
        run,
        unit,
        pools,
        &pool,
        &constants,
        dealer.sources,
    )
}

/// The stage-1 prep-panel set of the dose run in `run_dir`
/// (`<root>/<namespace>/<run>`): its manifest, which must name that folder's
/// namespace and run, the set `prep-panel`, the dose family and no panel.
fn prep_panel_manifest(run_dir: &Path) -> Result<SetManifest, PodRunnerError> {
    let named = |path: Option<&Path>| {
        path.and_then(Path::file_name)
            .and_then(std::ffi::OsStr::to_str)
            .map(str::to_owned)
    };
    let prep_dir = run_dir.join("prep-panel");
    let manifest = read_set_manifest(&prep_dir)?;
    if manifest.kind != ManifestKind::Prep
        || named(Some(run_dir)).as_deref() != Some(manifest.run.as_str())
        || named(run_dir.parent()).as_deref() != Some(manifest.namespace.as_str())
        || manifest.set != "prep-panel"
        || manifest.family != "dose"
        || manifest.panel_sha256.is_some()
    {
        return Err(plan_err(format!(
            "{} is not the stage-1 dose prep-panel set of its run",
            prep_dir.display()
        )));
    }
    Ok(manifest)
}

/// One unit's accepted prep output, as a dose panel binds it: its digest
/// and its seats' pools.
#[derive(Debug, Clone, Copy)]
pub struct PanelUnitOutput<'a> {
    pub unit: u64,
    pub sha256: &'a str,
    pub pools: &'a [Vec<u16>],
}

/// The accepted prep-panel execution a dose panel is assembled from: its
/// namespace, run and units, its plan set, its execution and each unit's
/// output.
#[derive(Debug, Clone)]
pub struct PanelPrepEvidence<'a> {
    pub namespace: &'a str,
    pub run: &'a str,
    pub units: [u64; 2],
    pub prep_set_sha256: &'a str,
    pub prep_execution: u64,
    pub outputs: Vec<PanelUnitOutput<'a>>,
}

/// PR4 part B (the lead's cross-language panel check, 2026-12-08 15:36Z):
/// the canonical `panel.json` of `evidence`, as `read_plans.assemble_panel`
/// builds it for the dose family, with `pins` (each a sha256) and the
/// dealer's documents. [`assemble_dose_panel`] reads the evidence from the
/// accepted prep-panel execution; a test builds it from a fixed input.
pub fn assemble_dose_panel_from(
    evidence: &PanelPrepEvidence<'_>,
    pins: &PodPins,
    dealer: &PanelDealer<'_>,
) -> Result<(PanelDocument, String), PodRunnerError> {
    for pin in [
        &pins.binary,
        &pins.cube_list,
        &pins.fence_record,
        &pins.card_index,
        &pins.cube_table,
    ] {
        if !pin.as_deref().is_some_and(is_sha256_hex) {
            return Err(plan_err("every panel pin is a non-null sha256"));
        }
    }
    if !is_sha256_hex(dealer.pool_sha256) || !is_sha256_hex(dealer.constants_sha256) {
        return Err(plan_err("the dealer documents' digests are sha256s"));
    }
    let pool = validate_dealer_pool(dealer.pool)?;
    let constants = validate_deal_constants(dealer.constants)?;
    let [first, end] = evidence.units;
    let mut drafts = Vec::new();
    let mut prep_outputs = Vec::new();
    for unit in first..end {
        let output = evidence
            .outputs
            .iter()
            .find(|output| output.unit == unit)
            .ok_or_else(|| plan_err(format!("prep-panel unit {unit} has no accepted output")))?;
        drafts.push(dose_panel_draft(
            evidence.namespace,
            evidence.run,
            unit,
            output.pools,
            &pool,
            &constants,
            dealer.sources,
        )?);
        prep_outputs.push(PanelPrepOutput {
            unit,
            sha256: output.sha256.to_owned(),
        });
    }
    let panel = PanelDocument {
        schema: READ_PLAN_SCHEMA.to_owned(),
        kind: "panel".to_owned(),
        namespace: evidence.namespace.to_owned(),
        run: evidence.run.to_owned(),
        units: evidence.units,
        inputs: PlanInputs {
            pool_sha256: Some(dealer.pool_sha256.to_owned()),
            constants_sha256: Some(dealer.constants_sha256.to_owned()),
        },
        pins: pins.clone(),
        prep_set_sha256: evidence.prep_set_sha256.to_owned(),
        prep_execution: evidence.prep_execution,
        prep_outputs,
        drafts,
    };
    let text = to_canonical_pretty_json(&panel)?;
    Ok((panel, text))
}

/// PR4 round A4 item B: the canonical `panel.json` of the dose run in
/// `run_dir`, assembled from its accepted prep-panel execution alone
/// (`read_plans.assemble_panel`, family dose), with `pins` (each a sha256)
/// and the dealer's documents. Returns the panel and its exact bytes.
pub fn assemble_dose_panel(
    run_dir: &Path,
    pins: &PodPins,
    dealer: &PanelDealer<'_>,
) -> Result<(PanelDocument, String), PodRunnerError> {
    let manifest = prep_panel_manifest(run_dir)?;
    let accepted = accept_prep_execution(&run_dir.join("prep-panel"))?;
    let mut results = Vec::new();
    for output in &accepted.receipt.outputs {
        let bytes = accepted
            .output_bytes_by_unit
            .get(&output.unit)
            .ok_or_else(|| {
                plan_err(format!(
                    "prep-panel unit {} has no accepted bytes",
                    output.unit
                ))
            })?;
        let text = std::str::from_utf8(bytes)
            .map_err(|error| plan_err(format!("prep-panel unit {}: {error}", output.unit)))?;
        results.push((output, parse_and_validate_prep_result_json(text)?));
    }
    let evidence = PanelPrepEvidence {
        namespace: &manifest.namespace,
        run: &manifest.run,
        units: manifest.units,
        prep_set_sha256: &manifest.plan_set_sha256,
        prep_execution: accepted.execution,
        outputs: results
            .iter()
            .map(|(output, result)| PanelUnitOutput {
                unit: output.unit,
                sha256: &output.sha256,
                pools: &result.draft.pools,
            })
            .collect(),
    };
    assemble_dose_panel_from(&evidence, pins, dealer)
}

/// PR4 round A4 item B: Gate 4's panel pin of the dose run in `run_dir`
/// stands only on the panel its accepted prep-panel execution assembles:
/// `panel/panel.json` is a regular file hashing to `digest`, and its bytes are
/// exactly the panel [`assemble_dose_panel`] rebuilds from that execution with
/// the panel's own pins and the given dealer documents (`read_sets.py`'s
/// `verify_panel`). A pin taken before prep-panel completed, or on a panel
/// with other drafts, opponents or games, is refused.
pub fn verify_dose_panel(
    run_dir: &Path,
    digest: &str,
    dealer: &PanelDealer<'_>,
) -> Result<PanelDocument, PodRunnerError> {
    let panel_path = run_dir.join("panel").join("panel.json");
    require_regular_file(&panel_path)?;
    let raw = fs::read(&panel_path)
        .map_err(|error| PodRunnerError::Io(format!("{}: {error}", panel_path.display())))?;
    if sha256_hex(&raw) != digest {
        return Err(plan_err(format!(
            "{} does not hash to the m5_panel pin {digest}",
            panel_path.display()
        )));
    }
    let text = std::str::from_utf8(&raw)
        .map_err(|error| plan_err(format!("panel.json is not valid UTF-8: {error}")))?;
    let panel = parse_and_validate_panel_json(text)?;
    let (_, rebuilt) = assemble_dose_panel(run_dir, &panel.pins, dealer)?;
    if rebuilt.as_bytes() != raw.as_slice() {
        return Err(plan_err(format!(
            "{} differs from its rebuild from the accepted prep-panel execution",
            panel_path.display()
        )));
    }
    Ok(panel)
}
