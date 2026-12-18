//! Bounded exploration of real CubeV1 sessions. This is a wording and
//! integration regression test. Exhaustiveness belongs to Renderer::label.
use super::*;
use crate::card_def::{self, CardDef, CardType};
use crate::engine::{self, Action};
use crate::human_bo3_v1::{HumanActionRequestV1, HumanDecisionProjectorV1 as Projector};
use crate::ids::{ObjectId, PlayerId};
use crate::policy_observation_v6::tests::put;
use crate::rl_session::human_opening_v1::cube_client_state_for;
use crate::rl_session::{
    FastActorDecisionV1 as Decision, FastActorResponseV1 as Response, FastActorSessionV1 as Session,
};
use crate::state::{GameState, Step};
use std::collections::{HashSet, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};

const HUMAN: PlayerId = PlayerId::P0;
const OTHER: PlayerId = PlayerId::P1;
const DEPTH: usize = 15;
const BRANCHES: usize = 48;
const MAX_SUFFIX_PROMPTS: usize = 0;
const MAX_NUMBER_ONLY_ROWS: usize = 405;
const MAX_CLIPPED: usize = 30;
const LIST: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../data/cube_v1/mtgo_vintage_cube_20261007.json"
));

#[derive(Clone, Debug)]
struct Trace<'a> {
    name: &'a str,
    zone: Zone,
    setup: &'static str,
    ability: Option<u8>,
    path: Vec<String>,
}

fn setup(t: &Trace<'_>, d: &CardDef) -> Result<(GameState, ObjectId), String> {
    let responding = matches!(t.setup, "spell" | "creature" | "ability");
    let combat = t.setup == "attack";
    let mut s = cube_client_state_for(if responding { OTHER } else { HUMAN });
    for p in [HUMAN, OTHER] {
        s.players[p.index()].mana_pool = [5, 5, 5, 5, 5, 5];
        s.players[p.index()].life = 40;
        for name in [
            "Ocelot Pride",
            "Rebel Token",
            "Ichor Wellspring",
            "Journey to Nowhere",
            "Forest",
            "Island",
            "Swamp",
            "Mountain",
            "Plains",
            "Watery Grave",
        ] {
            let id = put(&mut s, p, name, Zone::Battlefield);
            if combat && p == HUMAN && t.zone == Zone::Battlefield {
                s.objects.get_mut(id).tapped = true;
            }
        }
        // One loyalty keeps the fixture's -2 off the menu.
        let walker = if p == HUMAN {
            if t.name == "Narset, Parter of Veils" {
                "Saheeli, Sublime Artificer"
            } else {
                "Narset, Parter of Veils"
            }
        } else {
            "Jace, the Mind Sculptor"
        };
        let id = put(&mut s, p, walker, Zone::Battlefield);
        crate::planeswalker_v1::after_zone_change(&mut s, id, None);
        if p == HUMAN {
            crate::planeswalker_v1::change_loyalty(&mut s, id, -4);
        }
        for name in [
            "Ocelot Pride",
            "Sol Ring",
            "Island",
            "Lightning Bolt",
            "Ponder",
            "Journey to Nowhere",
        ] {
            put(&mut s, p, name, Zone::Graveyard);
        }
        for name in [
            "Island",
            "Swamp",
            "Mountain",
            "Forest",
            "Plains",
            "Watery Grave",
            "Sol Ring",
            "Ocelot Pride",
            "Ponder",
            "Lightning Bolt",
            "Journey to Nowhere",
        ] {
            put(&mut s, p, name, Zone::Library);
        }
        put(&mut s, p, "Ocelot Pride", Zone::Hand);
        put(&mut s, p, "Ponder", Zone::Hand);
    }
    for name in [
        "Dark Ritual",
        "Lightning Bolt",
        "Llanowar Elves",
        "Skullclamp",
    ] {
        put(&mut s, HUMAN, name, Zone::Hand);
    }
    if t.name == "Library of Alexandria" && t.zone == Zone::Battlefield {
        put(&mut s, HUMAN, "Forest", Zone::Hand);
    }
    if t.name == "Retrofitter Foundry" {
        put(&mut s, HUMAN, "Servo Token", Zone::Battlefield);
        put(&mut s, HUMAN, "Thopter Token", Zone::Battlefield);
    }
    if t.name == "Fireblast" {
        put(&mut s, HUMAN, "Mountain", Zone::Battlefield);
    }
    if t.name == "Bolas's Citadel" {
        for _ in 0..5 {
            put(&mut s, HUMAN, "Ichor Wellspring", Zone::Battlefield);
        }
    }
    if matches!(t.name, "Shorikai, Genesis Engine" | "Esika's Chariot") {
        put(&mut s, HUMAN, "Baloth Beast Token", Zone::Battlefield);
        put(&mut s, HUMAN, "Baloth Beast Token", Zone::Battlefield);
    }
    if t.name == "Natural Order" {
        put(&mut s, HUMAN, "Llanowar Elves", Zone::Battlefield);
        put(&mut s, HUMAN, "Birds of Paradise", Zone::Library);
    }
    let id = put(&mut s, HUMAN, t.name, t.zone);
    if t.zone == Zone::Battlefield {
        if t.setup == "back" {
            s.objects.get_mut(id).v4.face_index = 1;
        }
        crate::planeswalker_v1::after_zone_change(&mut s, id, None);
        if d.activated_abilities.iter().any(|a| {
            a.is_loyalty_ability()
                && a.face
                    .is_none_or(|face| face == s.objects.get(id).v4.face_index)
        }) {
            crate::planeswalker_v1::add_loyalty_counters_checked_v1(&mut s, id, 15)?;
        }
        crate::eternal_cards_v1::apply_entry_counters(&mut s, id, None);
        let obj = s.objects.get_mut(id);
        obj.tapped = false;
        obj.summoning_sick = false;
        if d.toughness == Some(0) || t.name == "Walking Ballista" {
            obj.counters.plus1_plus1 = 3;
        }
        if matches!(
            t.name,
            "Umezawa's Jitte" | "Staff of the Storyteller" | "Everflowing Chalice" | "Pentad Prism"
        ) {
            obj.counters.charge = 3;
        }
        if t.name == "Urza's Saga" {
            obj.counters.lore = 2;
        }
    }
    if t.setup == "ability" {
        let rock = put(&mut s, OTHER, "Mind Stone", Zone::Battlefield);
        engine::issue_and_step_for_test(&mut s, Action::ActivateAbility(rock, 0))?;
        engine::issue_and_step_for_test(&mut s, Action::Pass)?;
    } else if responding {
        let spell = if t.setup == "creature" {
            "Ocelot Pride"
        } else {
            "Ponder"
        };
        let target = put(&mut s, OTHER, spell, Zone::Hand);
        engine::issue_and_step_for_test(&mut s, Action::CastSpell(target))?;
        engine::issue_and_step_for_test(&mut s, Action::Pass)?;
    }
    if combat {
        s.step = Step::DeclareAttackers;
    }
    Ok((s, id))
}

fn belongs(a: &A, id: ObjectId) -> bool {
    match a {
        A::PlayLand { source, .. }
        | A::CastSpell { source, .. }
        | A::PlotSpell { source, .. }
        | A::TurnFaceUp { source, .. }
        | A::ActivateAbility { source, .. }
        | A::ActivateManaAbility { source, .. }
        | A::ActivateLandTypeManaV1 { source, .. }
        | A::ActivateReplacedManaAbilityV1 { source, .. }
        | A::ActivateManaAbilityWithTwoCostTargetsV1 { source, .. } => source.arena_id == id.0,
        A::ChooseAttackerInclusion {
            attacker,
            include: true,
            ..
        } => attacker.arena_id == id.0,
        A::DeclareAttackers { attackers, .. } => attackers.iter().any(|c| c.arena_id == id.0),
        _ => false,
    }
}

fn probes(name: &str, d: &CardDef) -> Vec<(Zone, &'static str)> {
    let mut probes = vec![(Zone::Hand, "main")];
    if d.types.iter().any(|ty| {
        matches!(
            ty,
            CardType::Creature
                | CardType::Land
                | CardType::Artifact
                | CardType::Enchantment
                | CardType::Planeswalker
        )
    }) {
        probes.push((Zone::Battlefield, "main"));
    }
    if d.flashback.is_some()
        || d.escape.is_some()
        || d.activated_abilities
            .iter()
            .any(|a| a.activation_zone == Zone::Graveyard)
        || matches!(
            name,
            "Detective's Phoenix" | "Sword of the Meek" | "Bilbo, Thief in the Night"
        )
    {
        probes.push((Zone::Graveyard, "main"));
    }
    if d.activated_abilities
        .iter()
        .any(|a| a.activation_zone == Zone::Exile)
    {
        probes.push((Zone::Exile, "main"));
    }
    if matches!(
        name,
        "Mana Tithe"
            | "Reprieve"
            | "Counterspell"
            | "Daze"
            | "Force of Negation"
            | "Force of Will"
            | "Lose Focus"
            | "Mana Drain"
            | "Mana Leak"
            | "Memory Lapse"
            | "Miscalculation"
            | "Mystic Confluence"
            | "Remand"
            | "Sink into Stupor"
            | "Spell Pierce"
            | "No More Lies"
            | "Force of Vigor"
            | "Traumatic Critique"
    ) {
        probes.push((Zone::Hand, "spell"));
    }
    if matches!(name, "Stern Scolding" | "Subtlety" | "Aang, Swift Savior") {
        probes.push((Zone::Hand, "creature"));
    }
    if name == "Tishana's Tidebinder" {
        probes.push((Zone::Hand, "ability"));
    }
    if d.activated_abilities.iter().any(|a| a.face == Some(1)) {
        probes.push((Zone::Battlefield, "back"));
    }
    if d.types.contains(&CardType::Creature) {
        probes.push((Zone::Battlefield, "attack"));
    }
    if matches!(name, "Fallen Shinobi" | "Kaito, Bane of Nightmares") {
        probes.push((Zone::Hand, "attack"));
    }

    // The escape menu itself is a separate observation regression below.
    if name == "Nethergoyf" {
        probes.retain(|(zone, _)| *zone != Zone::Graveyard);
    }
    probes
}

#[derive(Default)]
struct Log {
    prompts: usize,
    // Clipped counts paths stopped at the depth limit and forks skipped at the branch limit.
    clipped: BTreeMap<String, usize>,
    // Pruned counts choices skipped by the width limit for a prompt.
    pruned: usize,
    kinds: BTreeSet<String>,
    collisions: BTreeMap<String, usize>,
    numbers: BTreeMap<String, usize>,
    resolved_order: bool,
}

fn kind(a: &A) -> String {
    serde_json::to_value(a).unwrap()["action_kind"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn project(session: &Session, d: Decision, t: &Trace<'_>) -> (HumanDecisionV1, Vec<u32>) {
    let mut projector = Projector::new_v4(d.acting_player);
    let prompt = projector.project_current(session, d).unwrap_or_else(|e| {
        let _scope = crate::flat_policy_v6::v9_scope_v1();
        let input = session
            .human_current_decision_input_v4(d, d.acting_player)
            .err();
        panic!(
            "{e:?} V4 input {input:?}, diagnostic {}",
            session.diagnose_current_decision_input_v4(d)
        )
    });
    assert!(!crate::flat_policy_v6::in_v9_scope_v1());
    let bound = projector.pending.unwrap();
    assert!(bound.cube_labels);
    assert_eq!(bound.expected, d);
    assert_eq!(prompt.human_seat, d.acting_player);
    assert_eq!(prompt.actions.len(), d.legal_action_count as usize);
    assert!(!prompt.actions.is_empty());
    assert!(
        prompt.actions.windows(2).all(|w| w[0].label < w[1].label),
        "{t:?}"
    );
    for (i, row) in prompt.actions.iter().enumerate() {
        assert_eq!(row.action_index as usize, i);
        assert!(!row.label.trim().is_empty(), "{t:?}");
    }
    let indexes = bound.engine_action_indexes;
    let mut sorted = indexes.clone();
    sorted.sort_unstable();
    assert!(sorted.into_iter().eq(0..d.legal_action_count), "{t:?}");
    (prompt, indexes)
}

// Compare the next visible state, not private bindings, prompt sequences,
// action strings or hashes. A terminal has only its public result.
#[derive(PartialEq, Eq)]
enum After {
    State(PlayerSeatV1, Box<HumanVisibleStateV1>),
    End(Option<PlayerSeatV1>),
}

fn after(session: &Session, d: Decision, public_index: u32, t: &Trace<'_>) -> After {
    let mut copy = session.clone();
    let mut projector = Projector::new_v4(d.acting_player);
    let prompt = projector.project_current(&copy, d).unwrap();
    projector
        .submit(
            &mut copy,
            HumanActionRequestV1 {
                prompt_seq: prompt.prompt_seq,
                action_index: public_index,
            },
        )
        .unwrap_or_else(|e| panic!("{t:?} submit {e:?}"));
    match copy.current_response() {
        Response::Decision(next) => After::State(
            next.acting_player,
            Box::new(project(&copy, next, t).0.state),
        ),
        Response::Terminal(end) => {
            assert_eq!(
                end.terminal_classification,
                TerminalClassificationV1::Natural,
                "{t:?} {}",
                end.terminal_reason
            );
            After::End(end.winner)
        }
    }
}

fn measure(log: &mut Log, t: &Trace<'_>, session: &Session, d: Decision, prompt: &HumanDecisionV1) {
    log.prompts += 1;
    let mut groups: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
    for row in &prompt.actions {
        let text = if let Some((base, _)) = row.label.rsplit_once(" [choice ") {
            groups.entry(base).or_default().push(row.action_index);
            base
        } else {
            &row.label
        };
        if text.contains(": option ") || text.contains(": choice ") {
            *log.numbers.entry(t.name.to_owned()).or_default() += 1;
        }
    }
    let mut differs = false;
    for indexes in groups.values() {
        assert!(indexes.len() > 1);
        let first = after(session, d, indexes[0], t);
        for &index in &indexes[1..] {
            differs |= first != after(session, d, index, t);
        }
    }
    if differs {
        *log.collisions.entry(t.name.to_owned()).or_default() += 1;
    }
}

struct Branch<'a> {
    session: Session,
    trace: Trace<'a>,
    object: ObjectId,
}

#[derive(Default)]
struct Search<'a> {
    queue: VecDeque<Branch<'a>>,
    expanded: HashSet<(Zone, &'static str, Option<u8>, String)>,
    branches: usize,
    acted: bool,
}

fn choices(b: &Branch<'_>, actions: &[A], search: &mut Search<'_>, log: &mut Log) -> Vec<usize> {
    let t = &b.trace;
    let s = b.session.game_state();
    let priority = actions.iter().any(|a| matches!(a, A::Pass { .. }));
    let ninja = t.setup == "attack" && t.zone == Zone::Hand;
    let boast = t.name == "Broadside Bombardiers" && t.setup == "attack" && t.ability.is_none();
    if priority {
        if t.path.is_empty() || ninja || boast {
            let roots: Vec<_> = actions
                .iter()
                .enumerate()
                .filter_map(|(i, a)| belongs(a, b.object).then_some(i))
                .collect();
            if !roots.is_empty() || (t.path.is_empty() && !ninja) {
                return roots;
            }
        }
        let combat = t.setup == "attack"
            && (matches!(s.step, Step::DeclareAttackers | Step::DeclareBlockers)
                || crate::combat_damage_v1::needs_normal_wave(s));
        if s.stack.is_empty() && !combat {
            return vec![];
        }
        return vec![actions
            .iter()
            .position(|a| matches!(a, A::Pass { .. }))
            .unwrap()];
    }
    if matches!(
        actions[0],
        A::ChooseAttackerInclusion { .. } | A::DeclareAttackers { .. }
    ) {
        let include = ninja && t.path.is_empty();
        let pick = actions.iter().position(|a| match a {
            A::ChooseAttackerInclusion {
                include: yes,
                attacker,
                ..
            } => *yes == (include || attacker.arena_id == b.object.0),
            A::DeclareAttackers { attackers, .. } => {
                attackers.len() == 1 && (ninja || belongs(a, b.object))
            }
            _ => false,
        });
        return vec![pick.unwrap_or(0)];
    }
    // Exercise targeting the creature in the dedicated phasing test.
    // Here continue along the legal zero-target branch.
    if t.name == "Talon Gates of Madara"
        && actions.iter().any(|a| matches!(a, A::ChooseTarget { .. }))
    {
        return vec![actions
            .iter()
            .position(|a| matches!(a, A::FinishTargetSelection { .. }))
            .unwrap()];
    }
    let mut picks: Vec<_> = (0..actions.len()).collect();
    picks.sort_by_key(|&i| match &actions[i] {
        A::ChooseEffectBoolean { value: true, .. }
        | A::ChooseKicker { pay: true, .. }
        | A::ChooseOptionalCostUse { use_cost: true, .. }
        | A::ChooseCastMode {
            mode: CastMode::Alternative,
            ..
        }
        | A::ChooseEffectOption {
            option_index: 1, ..
        }
        | A::FinishEffectSelection {
            selected_count: 1..,
            ..
        }
        | A::FinishTargetSelection {
            selected_count: 1..,
            ..
        } => 0,
        // Double block the 3/3 Ballista. It survives Ocelot Pride's
        // first strike and must choose the normal wave's damage split.
        A::ChooseBlockerInclusion { include, .. } if *include == (t.name == "Walking Ballista") => {
            0
        }
        A::FinishEffectSelection { .. } | A::FinishTargetSelection { .. } => 2,
        _ => 1,
    });
    let first = &actions[picks[0]];
    let expand = picks.len() > 1
        && search
            .expanded
            .insert((t.zone, t.setup, t.ability, kind(first)));
    let width = match first {
        _ if !expand => 1,
        A::ChooseSpellMode { .. } => 10,
        A::ChooseEffectOption { .. } => 3,
        _ => 2,
    };
    log.pruned += picks.len().saturating_sub(width);
    picks.truncate(width);
    picks
}

fn visit<'a>(b: Branch<'a>, search: &mut Search<'a>, log: &mut Log) {
    let t = &b.trace;
    let state = b.session.game_state();
    if t.name == "Natural Order" {
        let player = &state.players[HUMAN.index()];
        let has =
            |ids: &[ObjectId], name: &str| ids.iter().any(|&id| state.objects.get(id).name == name);
        log.resolved_order |= player.graveyard.contains(&b.object)
            && has(&player.graveyard, "Llanowar Elves")
            && has(&player.battlefield, "Birds of Paradise");
    }
    let d = match b.session.current_response() {
        Response::Decision(d) => d,
        Response::Terminal(end) => {
            assert_eq!(
                end.terminal_classification,
                TerminalClassificationV1::Natural,
                "{t:?} {}",
                end.terminal_reason
            );
            return;
        }
    };
    let (prompt, indexes) = project(&b.session, d, t);
    let actions = b.session.diagnostic_current_action_semantics().unwrap();
    assert_eq!(actions.len(), indexes.len());
    log.kinds.extend(actions.iter().map(kind));
    measure(log, t, &b.session, d, &prompt);
    if t.path.len() >= DEPTH {
        *log.clipped.entry(t.name.to_owned()).or_default() += 1;
        return;
    }
    for (fork, index) in choices(&b, &actions, search, log).into_iter().enumerate() {
        if fork != 0 {
            if search.branches >= BRANCHES {
                *log.clipped.entry(t.name.to_owned()).or_default() += 1;
                continue;
            }
            search.branches += 1;
        }
        let mut trace = t.clone();
        let action = &actions[index];
        if let A::ActivateAbility { ability_index, .. } = action {
            trace.ability = Some(*ability_index);
        }
        trace.path.push(format!("{} {index}", kind(action)));
        let mut session = b.session.clone();
        session
            .step(d.episode_id, d.step, index as u32)
            .unwrap_or_else(|err| panic!("{trace:?} {err:?}"));
        search.acted |= belongs(action, b.object);
        search.queue.push_back(Branch {
            trace,
            session,
            object: b.object,
        });
    }
}

// Keep the current trace outside the unwind boundary. A faulty card
// discards its session and queue, while all measurements so far survive.
fn search_card<'a>(name: &'a str, def: &CardDef, log: &mut Log, current: &mut Option<Trace<'a>>) {
    let mut search = Search::default();
    for (zone, scenario) in probes(name, def) {
        let trace = Trace {
            name,
            zone,
            setup: scenario,
            ability: None,
            path: vec![],
        };
        *current = Some(trace.clone());
        let (state, object) = setup(&trace, def).unwrap_or_else(|e| panic!("{e}"));
        let session = Session::from_cube_v1_engine_windows_fixture_state(state);
        search.queue.push_back(Branch {
            session,
            trace,
            object,
        });
        search.branches += 1;
    }
    while let Some(branch) = search.queue.pop_front() {
        *current = Some(branch.trace.clone());
        visit(branch, &mut search, log);
    }
    assert!(search.acted, "no successful source action for {name}");
}

fn census() {
    let list: serde_json::Value = serde_json::from_str(LIST).unwrap();
    let mut log = Log::default();
    let mut names = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut failures = Vec::new();
    for (index, entry) in list["cards"].as_array().unwrap().iter().enumerate() {
        let mut current = None;
        let Some(name) = entry["name"].as_str() else {
            failures.push(format!("Missing card name at list index {index}"));
            continue;
        };
        let result = catch_unwind(AssertUnwindSafe(|| {
            assert!(names.insert(name), "duplicate card name");
            let id = card_def::card_id_by_name(name).expect("card absent from registry");
            assert!(ids.insert(id), "duplicate card id");
            search_card(
                name,
                &card_def::CARD_DEFS[id as usize],
                &mut log,
                &mut current,
            );
        }));
        if let Err(payload) = result {
            let message = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or("panic without a text message");
            let context = current.map_or_else(|| name.to_owned(), |trace| format!("{trace:?}"));
            failures.push(format!("{context} {message}"));
        }
    }
    let clipped = log.clipped.values().sum::<usize>();
    let collisions = log.collisions.values().sum::<usize>();
    let numbers = log.numbers.values().sum::<usize>();
    println!(
        "Cube prompts {} clipped {} pruned {} kinds {:?}",
        log.prompts, clipped, log.pruned, log.kinds
    );
    println!("Cube suffix prompts {collisions} {:?}", log.collisions);
    println!("Cube number-only rows {numbers} {:?}", log.numbers);
    if names.len() != 540 || ids.len() != 540 {
        failures.push(format!(
            "Expected 540 distinct names and ids, got {} and {}",
            names.len(),
            ids.len()
        ));
    }
    if !log.resolved_order {
        failures.push("Natural Order must sacrifice, search and resolve".into());
    }
    for required in [
        "choose_attack_target",
        "choose_blocker_inclusion",
        "choose_combat_damage_range",
        "choose_spell_mode",
        "choose_cost_target",
    ] {
        if !log.kinds.contains(required) {
            failures.push(format!("Missing action kind {required}"));
        }
    }
    for (kind, total, limit, counts) in [
        ("clipped paths", clipped, MAX_CLIPPED, &log.clipped),
        (
            "suffix prompts",
            collisions,
            MAX_SUFFIX_PROMPTS,
            &log.collisions,
        ),
        (
            "number-only rows",
            numbers,
            MAX_NUMBER_ONLY_ROWS,
            &log.numbers,
        ),
    ] {
        if total > limit {
            failures.push(format!(
                "Too many {kind} ({total}, limit {limit}). Counts by card {counts:?}"
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "Cube census failures ({}):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn every_cube_card_action_is_listed() {
    let worker = std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(census)
        .unwrap();
    if let Err(payload) = worker.join() {
        std::panic::resume_unwind(payload);
    }
}

// The escape menu now reaches the renderer. Both phasing paths still
// fail at the input boundary, before the label function can run.
#[test]
fn printed_escape_reaches_labels_and_both_phasing_routes_still_refuse() {
    for (name, zone, activate) in [
        ("Nethergoyf", Zone::Graveyard, false),
        ("Talon Gates of Madara", Zone::Hand, false),
        ("Talon Gates of Madara", Zone::Hand, true),
    ] {
        let trace = Trace {
            name,
            zone,
            setup: "main",
            ability: None,
            path: vec![],
        };
        let def = &card_def::CARD_DEFS[card_def::card_id_by_name(name).unwrap() as usize];
        let (state, object) = setup(&trace, def).unwrap();
        let mut session = Session::from_cube_v1_engine_windows_fixture_state(state);
        let advance = |session: &mut Session, select: &dyn Fn(&A) -> bool| {
            let Response::Decision(d) = session.current_response() else {
                panic!("{name}")
            };
            let (_, indexes) = project(session, d, &trace);
            let actions = session.diagnostic_current_action_semantics().unwrap();
            let index = actions.iter().position(select).unwrap();
            assert!(indexes.contains(&(index as u32)));
            session.step(d.episode_id, d.step, index as u32).unwrap();
        };
        advance(&mut session, &|a| {
            belongs(a, object) && matches!(a, A::ActivateAbility { .. }) == activate
        });
        if zone == Zone::Graveyard {
            let Response::Decision(d) = session.current_response() else {
                panic!("{name}")
            };
            let (prompt, _) = project(&session, d, &trace);
            assert!(prompt
                .actions
                .iter()
                .all(|a| a.label.contains("0 card types") && a.label.starts_with("Exile ")));
            continue;
        }
        {
            let pass = |a: &A| matches!(a, A::Pass { .. });
            if activate {
                advance(&mut session, &pass);
                advance(&mut session, &pass);
            }
            advance(&mut session, &|a| {
                matches!(
                    a,
                    A::ChooseTarget {
                        target: TargetRefV1::Object { .. },
                        ..
                    }
                )
            });
            advance(&mut session, &pass);
            advance(&mut session, &pass);
        }
        let Response::Decision(d) = session.current_response() else {
            panic!("{name}")
        };
        {
            // Repeat the producer's specific failure under exactly the same
            // encoding scope the projector uses, then leave before projection.
            let _scope = crate::flat_policy_v6::v9_scope_v1();
            let err = crate::rl::observe_policy_v6_unhashed_for_cube_flat_policy(
                session.game_state(),
                &crate::policy_surface_v5::PolicySurfaceV5::new(),
                HUMAN,
                0,
                0,
                0,
                1,
            )
            .unwrap_err();
            assert_eq!(
                err.0,
                "phased-out permanents require the schema 5 public phasing record"
            );
            assert!(session
                .human_current_decision_input_v4(d, d.acting_player)
                .is_err());
        }
        assert!(!crate::flat_policy_v6::in_v9_scope_v1());
        assert_eq!(
            Projector::new_v4(d.acting_player).project_current(&session, d),
            Err(Error::StaleDecision)
        );
        assert!(!crate::flat_policy_v6::in_v9_scope_v1());
    }
}
