//! Throwaway comparison for #1693, red on purpose. Every card that creates a token through the
//! shared function copies every permanent below. One row names each new token and what it shows,
//! as created and again after saving and loading. The same file runs on `main` and on #1693.

use super::*;
use mtg_kernel::card_def::{Keywords, Subtype};

const FABLE: &str = "Fable of the Mirror-Breaker";
const COUNCIL: &str = "Council of Reeds";
const AURA: &str = "Rancor";

const ORIGINALS: [&str; 17] = [
    "Llanowar Elves",
    "Llanowar Elves by Metamorph",
    "Llanowar Elves by Saheeli",
    "Masked Vandal",
    "Masked Vandal by Metamorph",
    "Masked Vandal by Saheeli",
    "Kappa Cannoneer",
    "Baloth Prime",
    "Baloth Prime by Metamorph",
    "prototyped Golem",
    "prototyped Golem by Metamorph",
    "prototyped Golem by Saheeli",
    "back face",
    "back face by Metamorph",
    "Tyrant's token",
    "Reflection's token",
    "Aura",
];

/// Council of Reeds copies only itself.
const COUNCILS: [&str; 3] = [
    "Council of Reeds",
    "Council of Reeds by Metamorph",
    "Council of Reeds by Saheeli",
];

// ---- What a permanent shows --------------------------------------------------------

fn subtypes(state: &GameState, object: ObjectId) -> String {
    let mut shown = engine::effective_subtype_ids(state, object);
    let every: Vec<u16> = Subtype::CREATURE_TYPES
        .iter()
        .map(|subtype| subtype.stable_id())
        .collect();
    let mut names = Vec::new();
    if every.iter().all(|subtype| shown.contains(subtype)) {
        names.push("every creature type".to_owned());
        shown.retain(|subtype| !every.contains(subtype));
    }
    shown.sort_unstable();
    for subtype in shown {
        let named = Subtype::CREATURE_TYPES
            .iter()
            .find(|known| known.stable_id() == subtype);
        names.push(named.map_or_else(|| format!("#{subtype}"), |known| format!("{known:?}")));
    }
    names.join(" ")
}

fn keywords(state: &GameState, object: ObjectId) -> String {
    [
        ("flying", Keywords::FLYING),
        ("reach", Keywords::REACH),
        ("haste", Keywords::HASTE),
        ("vigilance", Keywords::VIGILANCE),
        ("trample", Keywords::TRAMPLE),
        ("first strike", Keywords::FIRST_STRIKE),
        ("double strike", Keywords::DOUBLE_STRIKE),
        ("deathtouch", Keywords::DEATHTOUCH),
        ("menace", Keywords::MENACE),
        ("defender", Keywords::DEFENDER),
        ("lifelink", Keywords::LIFELINK),
        ("hexproof", Keywords::HEXPROOF),
        ("indestructible", Keywords::INDESTRUCTIBLE),
        ("flash", Keywords::FLASH),
        ("unblockable", Keywords::CANT_BE_BLOCKED),
        ("shroud", Keywords::SHROUD),
        ("infect", Keywords::INFECT),
    ]
    .into_iter()
    .filter(|&(_, keyword)| engine::has_effective_keyword(state, object, keyword))
    .map(|(name, _)| name)
    .collect::<Vec<_>>()
    .join(" ")
}

/// What copy effects added, by the names in the save.
fn additions(state: &GameState, object: ObjectId) -> String {
    let save = serde_json::to_value(state).unwrap();
    let Some(rows) = save["eternal_v1"]["c8b"]["copy_mods"].as_array() else {
        return String::new();
    };
    let mut names = Vec::new();
    for row in rows {
        if row[0]["object"].as_u64() == Some(u64::from(object.0)) {
            for (name, value) in row[1].as_object().unwrap() {
                if value != &Value::Bool(false) && !value.is_null() {
                    names.push(name.clone());
                }
            }
        }
    }
    names.sort();
    names.join(" ")
}

fn describe(state: &GameState, object: ObjectId) -> String {
    let live = state.objects.get(object);
    let types: Vec<String> = CardType::ALL
        .into_iter()
        .filter(|&card_type| has_type(state, object, card_type))
        .map(|card_type| format!("{card_type:?}"))
        .collect();
    let counters = serde_json::to_string(&live.counters).unwrap();
    [
        format!("name={}", engine::effective_name(state, object)),
        format!("face={}", live.v4.face_index),
        format!("types={}", types.join(" ")),
        format!("super={:?}", engine::effective_supertypes(state, object)),
        format!("subtypes={}", subtypes(state, object)),
        format!("colors={}", engine::object_color_mask(state, object)),
        format!("value={}", engine::object_mana_value(state, object)),
        format!(
            "size={}/{}",
            engine::effective_power(state, object),
            engine::effective_toughness(state, object)
        ),
        format!("keywords={}", keywords(state, object)),
        format!("ward={}", live.v4.ward_generic),
        format!("tapped={}", live.tapped),
        format!("counters={}", counters.replace(['{', '}', '"'], "")),
        format!("added={}", additions(state, object)),
    ]
    .join("; ")
}

// ---- The originals -----------------------------------------------------------------

/// The permanent that is copied, under `holder` in their main phase.
fn original(state: &mut GameState, holder: PlayerId, kind: &str) -> ObjectId {
    if let Some(kind) = kind.strip_suffix(" by Metamorph") {
        let model = original(state, holder.opponent(), kind);
        return metamorph_returns_as(state, holder, model);
    }
    if let Some(kind) = kind.strip_suffix(" by Saheeli") {
        let model = original(state, holder, kind);
        let stone = put(state, holder, "Mind Stone", Zone::Battlefield);
        saheeli_copies(state, holder, false, stone, model);
        return stone;
    }
    match kind {
        "prototyped Golem" => {
            // Only the active player can cast it.
            let caster = state.active_player;
            prototyped_golem(state, caster)
        }
        "back face" => {
            let fable = put(state, holder, FABLE, Zone::Battlefield);
            event::propose_and_commit(state, ProposedEvent::transform_in_place(fable, 1));
            settle_first(state);
            fable
        }
        "Tyrant's token" => {
            let tyrant = put(state, holder, TYRANT, Zone::Battlefield);
            leaves(state, tyrant);
            newest_token(state, id(TYRANT))
        }
        "Reflection's token" => {
            let elves = put(state, holder, ELVES, Zone::Battlefield);
            reflection(state, holder, elves);
            newest_token(state, id(ELVES))
        }
        "Aura" => {
            let elves = put(state, holder, ELVES, Zone::Battlefield);
            let aura = put(state, holder, AURA, Zone::Hand);
            pool(state, holder, &[ManaColor::G], 0);
            cast(state, aura, &[elves]);
            settle_first(state);
            assert_eq!(zone(state, aura), Zone::Battlefield, "no Aura");
            aura
        }
        name => put(state, holder, name, Zone::Battlefield),
    }
}

// ---- The copiers -------------------------------------------------------------------

fn reflection(state: &mut GameState, actor: PlayerId, model: ObjectId) {
    let fable = put(state, actor, FABLE, Zone::Battlefield);
    event::propose_and_commit(state, ProposedEvent::transform_in_place(fable, 1));
    settle_first(state);
    pool(state, actor, &[], 1);
    activate(state, fable, 0, &[model]);
    settle_first(state);
}

fn twilight(state: &mut GameState, actor: PlayerId, model: ObjectId) {
    let spell = put(state, actor, "Blue Sun's Twilight", Zone::Hand);
    pool(state, actor, &[ManaColor::U; 2], 9);
    cast(state, spell, &[model]);
    match next(state) {
        // The last one is the largest X.
        Decision::ChooseEffectOption { option_count, .. } => {
            act(state, Action::ChooseEffectOption(option_count - 1))
        }
        other => panic!("no X: {other:?}"),
    }
    settle_first(state);
}

/// The opponent of the permanent's controller gets the token.
fn fractured(state: &mut GameState, caster: PlayerId, model: ObjectId) {
    let spell = put(state, caster, "Fractured Identity", Zone::Hand);
    pool(state, caster, &[ManaColor::W, ManaColor::U], 3);
    cast(state, spell, &[model]);
    settle_first(state);
}

fn size(state: &GameState) -> u32 {
    state.objects.iter().count() as u32
}

/// The tokens on the battlefield that were created after the first `before` objects.
fn new_tokens(state: &GameState, before: u32) -> Vec<ObjectId> {
    state
        .objects
        .iter()
        .filter(|(object, live)| {
            object.0 >= before && live.v4.is_token && live.zone == Zone::Battlefield
        })
        .map(|(object, _)| object)
        .collect()
}

/// Plays the copy. Returns the game, what the original showed, and the new tokens.
fn copied(
    actor: PlayerId,
    copier: &str,
    kind: &str,
    maze: bool,
) -> (GameState, String, Vec<ObjectId>) {
    at("setup");
    let opponent = actor.opponent();
    let enter_maze = |state: &mut GameState| {
        if maze {
            put(state, opponent, "Root Maze", Zone::Battlefield);
        }
    };
    // Esika's Chariot attacks in the turn after the opponent made the token.
    let first = if copier == "Chariot" { opponent } else { actor };
    let holder = if (copier, kind) == ("Ocelot Pride", "Aura") {
        opponent
    } else {
        first
    };
    let mut state = main_phase_of(first);
    let model = if holder == first {
        original(&mut state, holder, kind)
    } else {
        // It is not the holder's turn, and an Aura is cast in their own.
        state = main_phase_of(holder);
        let aura = original(&mut state, holder, kind);
        to_main_of(&mut state, first);
        aura
    };
    let mut shown = describe(&state, model);
    let before;
    match copier {
        "Chariot" => {
            let earlier = size(&state);
            fractured(&mut state, opponent, model);
            let token = new_tokens(&state, earlier)[0];
            to_main_of(&mut state, actor);
            let chariot = put(&mut state, actor, "Esika's Chariot", Zone::Battlefield);
            let crew = put(&mut state, actor, ENFORCER, Zone::Battlefield);
            activate(&mut state, chariot, 0, &[]);
            settle_choosing(&mut state, crew);
            enter_maze(&mut state);
            shown = describe(&state, token);
            before = size(&state);
            at("copy");
            pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
            act(&mut state, Action::DeclareAttackers(vec![chariot]));
            settle_choosing(&mut state, token);
        }
        "Ocelot Pride" => {
            let earlier = size(&state);
            if kind == "Aura" {
                fractured(&mut state, actor, model);
            } else {
                twilight(&mut state, actor, model);
            }
            let token = new_tokens(&state, earlier)[0];
            put(&mut state, actor, "Ocelot Pride", Zone::Battlefield);
            for _ in 0..10 {
                put(&mut state, actor, "Island", Zone::Battlefield);
            }
            event::propose_and_commit(&mut state, ProposedEvent::life_gain(actor, 1));
            enter_maze(&mut state);
            shown = describe(&state, token);
            before = size(&state);
            at("copy");
            pass_until(&mut state, |state| state.active_player == opponent);
        }
        "Council" => {
            enter_maze(&mut state);
            let key = put(&mut state, actor, "Voltaic Key", Zone::Hand);
            pool(&mut state, actor, &[], 1);
            cast(&mut state, key, &[]);
            settle_first(&mut state);
            before = size(&state);
            at("copy");
            pass_until(&mut state, |state| state.step == Step::Main2);
        }
        _ => {
            enter_maze(&mut state);
            before = size(&state);
            at("copy");
            match copier {
                "Reflection" => reflection(&mut state, actor, model),
                "Twilight" => twilight(&mut state, actor, model),
                "Fractured Identity" => fractured(&mut state, actor, model),
                "Springheart" => {
                    springheart_token(&mut state, actor, false, model);
                }
                "Three Steps Ahead" => {
                    let steps = put(&mut state, actor, copier, Zone::Hand);
                    pool(&mut state, actor, &[ManaColor::U], 3);
                    cast(&mut state, steps, &[]);
                    match next(&mut state) {
                        Decision::ChooseSpellMode { legal_modes, .. }
                            if legal_modes.contains(&1) =>
                        {
                            act(&mut state, Action::ChooseSpellMode(1))
                        }
                        other => panic!("no copy mode: {other:?}"),
                    }
                    choose_target(&mut state, model);
                    settle_first(&mut state);
                }
                other => panic!("unknown copier {other}"),
            }
        }
    }
    let tokens = new_tokens(&state, before);
    (state, shown, tokens)
}

fn shows(actor: PlayerId, copier: &str, kind: &str, maze: bool) -> String {
    let result = caught(|| {
        let (mut state, shown, tokens) = copied(actor, copier, kind, maze);
        at("copied");
        goes_on(&mut state);
        let loaded = reload(&state);
        let mut texts = Vec::new();
        for token in tokens {
            let text = describe(&state, token);
            let again = if describe(&loaded, token) == text {
                ""
            } else {
                " DIFFERS AFTER LOADING"
            };
            texts.push(format!("{text}{again}"));
        }
        at("next turn");
        to_next_main(&mut state, actor);
        goes_on(&mut state);
        (shown, texts)
    });
    match result {
        Ok((shown, texts)) => format!("original: {shown} => {}", texts.join(" & ")),
        Err(text) => text,
    }
}

fn compare_tokens(copier: &str, originals: &[&str]) {
    std::panic::set_hook(Box::new(|_| {}));
    for kind in originals {
        for maze in [false, true] {
            let other = if maze { "Root Maze" } else { "" };
            let seats = [P0, P1].map(|actor| shows(actor, copier, kind, maze));
            if seats[0] == seats[1] {
                println!("TOKEN|{copier}|{kind}|{other}|both|{}", seats[0]);
            } else {
                println!("TOKEN|{copier}|{kind}|{other}|P0|{}", seats[0]);
                println!("TOKEN|{copier}|{kind}|{other}|P1|{}", seats[1]);
            }
        }
    }
    panic!("red on purpose, so that the log keeps the rows");
}

#[test]
fn copy_token_probe_reflection() {
    compare_tokens("Reflection", &ORIGINALS);
}

#[test]
fn copy_token_probe_twilight() {
    compare_tokens("Twilight", &ORIGINALS);
}

#[test]
fn copy_token_probe_fractured_identity() {
    compare_tokens("Fractured Identity", &ORIGINALS);
}

#[test]
fn copy_token_probe_chariot() {
    compare_tokens("Chariot", &ORIGINALS);
}

#[test]
fn copy_token_probe_ocelot_pride() {
    compare_tokens("Ocelot Pride", &ORIGINALS);
}

#[test]
fn copy_token_probe_springheart() {
    compare_tokens("Springheart", &ORIGINALS);
}

#[test]
fn copy_token_probe_council() {
    compare_tokens("Council", &COUNCILS);
}

#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn copy_token_probe_three_steps_ahead() {
    compare_tokens("Three Steps Ahead", &ORIGINALS);
}
