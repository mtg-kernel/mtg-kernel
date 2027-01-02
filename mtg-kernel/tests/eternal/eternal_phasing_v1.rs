//! Phasing (702.26) with Talon Gates of Madara (#946): a phased-out permanent
//! keeps its battlefield incarnation (702.26d) but is treated as though it
//! does not exist (702.26b). Stack items whose source or target phased out,
//! permanents with Auras and Equipment (indirect phasing, 702.26g), linked
//! exile, last known information and the schema 5 public record
//! (`phased_out`) are followed through real engine play. So is an effect
//! that lasts "for as long as" a permanent remains on the battlefield
//! (Tishana's Tidebinder, #1214): it ends for good when that permanent
//! phases out (702.26f, 611.2b). While Stasis makes players skip their untap
//! steps, nothing phases in (#1503).
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::event::{propose_and_commit, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId, StackItemId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
use mtg_kernel::state::{GameObject, GameState, ObjectLinkV4, ObjectStateV4, Step, Target, Zone};
use serde_json::{json, Value};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn id(name: &str) -> u16 {
    card_id_by_name(name).unwrap_or_else(|| panic!("{name}"))
}

/// P0's first main phase, P0 holding priority, under the schema 5 public
/// contract when `public`.
fn game(public: bool) -> GameState {
    let ids = vec![id("Island"); 30];
    let mut state = GameState::new_from_libraries(
        &ids,
        &ids,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x5048_4153_4531,
    );
    state.active_player = P0;
    state.priority_player = P0;
    state.step = Step::Main1;
    if public {
        mtg_kernel::rl::enable_public_shroud_v1(&mut state);
    }
    state
}

fn put(state: &mut GameState, player: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card_def = id(name);
    let object = state.objects.push(GameObject {
        card_def,
        name: CARD_DEFS[card_def as usize].object_name.into(),
        owner: player,
        controller: player,
        zone,
        tapped: false,
        summoning_sick: false,
        damage: 0,
        counters: Default::default(),
        attachments: Vec::new(),
        v4: ObjectStateV4::from_card_def(card_def),
        spell_copy_origin: None,
        plotted_turn: None,
        zone_change_count: 0,
    });
    let seat = &mut state.players[player.index()];
    match zone {
        Zone::Hand => seat.hand.push(object),
        Zone::Battlefield => seat.battlefield.push(object),
        Zone::Graveyard => seat.graveyard.push(object),
        // On top.
        Zone::Library => seat.library.insert(0, object),
        _ => panic!("helper zone"),
    }
    object
}

/// Attaches `attachment` to `host` (both on the battlefield).
fn attach(state: &mut GameState, attachment: ObjectId, host: ObjectId) {
    let link = ObjectLinkV4 {
        object: host,
        zone_change_count: state.objects.get(host).zone_change_count,
    };
    state.objects.get_mut(host).attachments.push(attachment);
    state.objects.get_mut(attachment).v4.attached_to = Some(link);
}

fn pool(state: &mut GameState, player: PlayerId, colored: &[ManaColor], colorless: u8) {
    let pool = &mut state.players[player.index()].mana_pool;
    for color in colored {
        pool[color.pool_index()] += 1;
    }
    pool[ManaColor::C.pool_index()] += colorless;
}

fn next(state: &mut GameState) -> Decision {
    let decision = engine::advance_until_decision(state);
    assert!(
        !matches!(decision, Decision::Halted { .. }),
        "{decision:?}\nstack: {:#?}",
        state.stack
    );
    decision
}

fn act(state: &mut GameState, action: Action) {
    // The answer replies to the decision the driver issues for this world.
    let _ = engine::advance_until_decision(state);
    engine::step(state, action.clone()).unwrap_or_else(|error| panic!("{action:?}: {error}"));
}

/// The answer to a decision no test cares about.
fn routine(decision: Decision) -> Action {
    match decision {
        Decision::CastSpellOrPass { .. } => Action::Pass,
        Decision::OrderTriggers { pending, .. } => {
            Action::OrderTriggers((0..pending.len()).collect())
        }
        Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
        Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
        Decision::ChooseTargets {
            can_finish: true, ..
        } => Action::FinishEffectSelection,
        Decision::ChooseTargets { legal_targets, .. } => Action::ChooseTarget(legal_targets[0]),
        Decision::ChooseEffectTargets {
            can_finish: true, ..
        } => Action::FinishEffectSelection,
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            Action::ChooseEffectTarget(legal_targets[0])
        }
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(0),
        Decision::ChooseEffectBoolean { .. } => Action::ChooseEffectBoolean(false),
        Decision::Discard { count, choices, .. } => {
            Action::Discard(choices.into_iter().take(count as usize).collect())
        }
        other => panic!("unexpected decision: {other:?}"),
    }
}

/// Answers routine decisions until `stop` holds at a decision.
fn run_until(state: &mut GameState, stop: impl Fn(&GameState, &Decision) -> bool) -> Decision {
    for _ in 0..400 {
        let decision = next(state);
        if stop(state, &decision) {
            return decision;
        }
        act(state, routine(decision));
    }
    panic!("never reached the expected decision");
}

fn priority_for(player: PlayerId) -> impl Fn(&GameState, &Decision) -> bool {
    move |_, decision| matches!(decision, Decision::CastSpellOrPass { player: p, .. } if *p == player)
}

/// Passes until the stack is empty at a priority decision.
fn settle(state: &mut GameState) {
    run_until(state, |state, decision| {
        matches!(decision, Decision::CastSpellOrPass { .. })
            && state.stack.is_empty()
            && state.engine.pending_triggers.is_empty()
    });
}

/// `player`'s next first main phase, its untap step behind it. (`turn` is
/// the round, which both players' turns share.)
fn to_main_of(state: &mut GameState, player: PlayerId) {
    if state.active_player == player {
        run_until(state, move |state, _| state.active_player != player);
    }
    run_until(state, move |state, decision| {
        matches!(decision, Decision::CastSpellOrPass { .. })
            && state.active_player == player
            && state.step == Step::Main1
            && state.stack.is_empty()
    });
}

fn phased_out(state: &GameState, object: ObjectId) -> bool {
    mtg_kernel::state::object_is_phased_out(state, object)
}

/// `player` activates Talon Gates of Madara from their hand ({4}: put it
/// onto the battlefield) at their next priority, and its entry trigger phases
/// `target` out. Returns at the first decision after `target` phased out.
fn phase_out_with_gates(state: &mut GameState, player: PlayerId, target: ObjectId) -> ObjectId {
    let gates = put(state, player, "Talon Gates of Madara", Zone::Hand);
    run_until(state, priority_for(player));
    pool(state, player, &[], 4);
    act(state, Action::ActivateAbility(gates, 0));
    for _ in 0..60 {
        match next(state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(target)));
                act(state, Action::ChooseTarget(Target::Object(target)));
            }
            _ if phased_out(state, target) => return gates,
            decision => act(state, routine(decision)),
        }
    }
    panic!("the target never phased out");
}

/// The public schema 5 observation at the current decision.
fn public_view(state: &GameState) -> Value {
    let mut state = state.clone();
    let mut surface = PolicySurfaceV5::new();
    let decision = surface.next_decision(&mut state).unwrap();
    let actor = decision
        .actor(&state)
        .unwrap_or_else(|| panic!("no actor: {decision:?}"));
    let observation = mtg_kernel::rl::observe_policy_v5(&state, &surface, actor, 0, 0, 0, 1)
        .unwrap_or_else(|error| panic!("schema 5 observation: {error:?}"));
    serde_json::to_value(&observation).unwrap()
}

/// The error a non-schema-5 policy observation gives at the current decision.
fn legacy_refusal(state: &GameState) -> String {
    let mut state = state.clone();
    state.public_shroud_v1 = false;
    let mut surface = PolicySurfaceV5::new();
    let decision = surface.next_decision(&mut state).unwrap();
    let actor = decision.actor(&state).unwrap();
    format!(
        "{:?}",
        mtg_kernel::rl::observe_policy_v5(&state, &surface, actor, 0, 0, 0, 1)
            .expect_err("the legacy observation must refuse a phased-out permanent")
    )
}

/// `object`'s public reference by its battlefield incarnation.
fn battlefield_ref(state: &GameState, object: ObjectId) -> Value {
    let live = state.objects.get(object);
    let seat = |player: PlayerId| if player == P0 { "p0" } else { "p1" };
    json!({"arena_id": object.0, "card_db_id": live.card_def,
        "controller": seat(live.controller), "owner": seat(live.owner),
        "zone": "Battlefield", "zone_change_count": live.zone_change_count})
}

fn phased_out_record(observation: &Value) -> &Vec<Value> {
    observation["projection"]["phased_out"]
        .as_array()
        .unwrap_or_else(|| panic!("no phased_out record: {}", observation["projection"]))
}

fn relations(observation: &Value) -> &Vec<Value> {
    observation["projection"]["object_relations"]
        .as_array()
        .unwrap()
}

#[path = "eternal_phasing_v1/remembered_facts.rs"]
mod remembered_facts;
#[path = "eternal_phasing_v1/shared_deaths.rs"]
mod shared_deaths;

/// Census stop `ability source contract is structurally malformed`: Walking
/// Ballista's "{4}: put a +1/+1 counter on this creature" waits while Talon
/// Gates phases Ballista out. The ability resolves without its source
/// (113.7a), which nothing can affect while phased out (702.26b), and
/// Ballista phases in with its counters and incarnation unchanged.
#[test]
fn ability_whose_source_phased_out_resolves_without_it() {
    let mut state = game(true);
    let ballista = put(&mut state, P0, "Walking Ballista", Zone::Battlefield);
    state.objects.get_mut(ballista).counters.plus1_plus1 = 1;
    let incarnation = state.objects.get(ballista).zone_change_count;
    pool(&mut state, P0, &[], 4);
    act(&mut state, Action::ActivateAbility(ballista, 0));
    phase_out_with_gates(&mut state, P0, ballista);
    assert_eq!(state.stack.len(), 1, "Ballista's ability still waits");
    assert!(!state.players[0].battlefield.contains(&ballista));

    let observation = public_view(&state);
    let record = phased_out_record(&observation);
    assert_eq!(record.len(), 1);
    assert_eq!(
        record[0]["card"]["stable"],
        battlefield_ref(&state, ballista)
    );
    assert_eq!(record[0]["card"]["counters"]["plus1_plus1"], 1);
    assert!(record[0].get("phased_out_with").is_none());
    let stack = observation["projection"]["stack"].as_array().unwrap();
    assert_eq!(stack[0]["source"], battlefield_ref(&state, ballista));
    assert!(legacy_refusal(&state).contains("phased-out permanents require"));

    settle(&mut state);
    assert_eq!(
        state.objects.get(ballista).counters.plus1_plus1,
        1,
        "no counter"
    );
    assert!(public_view(&state)["projection"]["phased_out"].is_array());

    to_main_of(&mut state, P1);
    assert!(
        phased_out(&state, ballista),
        "phases in on its controller's untap"
    );
    to_main_of(&mut state, P0);
    assert!(state.players[0].battlefield.contains(&ballista));
    assert_eq!(state.objects.get(ballista).zone, Zone::Battlefield);
    assert_eq!(state.objects.get(ballista).zone_change_count, incarnation);
    assert_eq!(state.objects.get(ballista).counters.plus1_plus1, 1);
    assert!(public_view(&state)["projection"]
        .get("phased_out")
        .is_none());
}

/// Census stop `stack target contract is structurally malformed`: P1's
/// Lightning Bolt targets P0's creature and P0 phases the creature out in
/// response. The Bolt's only target is illegal while phased out (702.26b):
/// it does nothing, and the creature phases in undamaged.
#[test]
fn spell_whose_target_phased_out_does_nothing() {
    let mut state = game(true);
    let ballista = put(&mut state, P0, "Walking Ballista", Zone::Battlefield);
    state.objects.get_mut(ballista).counters.plus1_plus1 = 2;
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    run_until(&mut state, priority_for(P1));
    pool(&mut state, P1, &[ManaColor::R], 0);
    act(&mut state, Action::CastSpell(bolt));
    match next(&mut state) {
        Decision::ChooseTargets { .. } => {
            act(&mut state, Action::ChooseTarget(Target::Object(ballista)))
        }
        other => panic!("expected the Bolt's target, got {other:?}"),
    }
    phase_out_with_gates(&mut state, P0, ballista);
    assert_eq!(state.stack.len(), 1, "the Bolt waits");

    let observation = public_view(&state);
    let target = &observation["projection"]["stack"][0]["targets"][0];
    assert_eq!(target["object"], battlefield_ref(&state, ballista));
    assert_eq!(
        phased_out_record(&observation)[0]["card"]["stable"],
        battlefield_ref(&state, ballista)
    );

    settle(&mut state);
    assert_eq!(state.objects.get(bolt).zone, Zone::Graveyard);
    assert_eq!(state.objects.get(ballista).damage, 0);
    assert_eq!(state.players[1].life, 20);
    to_main_of(&mut state, P1);
    to_main_of(&mut state, P0);
    assert_eq!(state.objects.get(ballista).zone, Zone::Battlefield);
    assert_eq!(state.objects.get(ballista).counters.plus1_plus1, 2);
}

/// Census stop `InvalidEffectContinuation`: a creature with an Aura and an
/// Equipment phases out. Both phase out with it, indirectly, still attached
/// (702.26g); they do not phase in on their own, and they phase in with it,
/// attached. Schema 5 lists all three, the attachments with the creature
/// they phased out with, and keeps their attachment relations.
#[test]
fn auras_and_equipment_phase_out_and_in_with_their_creature() {
    let mut state = game(true);
    let raker = put(&mut state, P0, "Glaring Fleshraker", Zone::Battlefield);
    let spear = put(&mut state, P0, "Shadowspear", Zone::Battlefield);
    let aura = put(&mut state, P0, "Lifelink", Zone::Battlefield);
    attach(&mut state, spear, raker);
    attach(&mut state, aura, raker);
    state.validate_attachment_relations().unwrap();
    let power = engine::effective_power(&state, raker);

    phase_out_with_gates(&mut state, P0, raker);
    for object in [raker, spear, aura] {
        assert!(phased_out(&state, object), "{object:?}");
        assert!(!state.players[0].battlefield.contains(&object));
    }
    assert_eq!(state.objects.get(raker).attachments, vec![spear, aura]);
    state.validate_attachment_relations().unwrap();

    let observation = public_view(&state);
    let record = phased_out_record(&observation);
    assert_eq!(record.len(), 3);
    assert_eq!(record[0]["card"]["stable"], battlefield_ref(&state, raker));
    for (entry, attachment) in record[1..].iter().zip([spear, aura]) {
        assert_eq!(entry["card"]["stable"], battlefield_ref(&state, attachment));
        assert_eq!(entry["phased_out_with"], battlefield_ref(&state, raker));
        assert!(relations(&observation).contains(&json!({
            "relation_kind": "attached_to",
            "object": battlefield_ref(&state, attachment),
            "attached_to": battlefield_ref(&state, raker),
        })));
    }

    settle(&mut state);
    to_main_of(&mut state, P1);
    for object in [raker, spear, aura] {
        assert!(
            phased_out(&state, object),
            "P1's untap step changes nothing"
        );
    }
    to_main_of(&mut state, P0);
    for object in [raker, spear, aura] {
        assert_eq!(state.objects.get(object).zone, Zone::Battlefield);
        assert!(state.players[0].battlefield.contains(&object));
    }
    assert_eq!(state.objects.get(raker).attachments, vec![spear, aura]);
    state.validate_attachment_relations().unwrap();
    assert_eq!(engine::effective_power(&state, raker), power);
}

/// Census stop `live linked-exile source lost its public object relation`:
/// Deep-Cavern Bat holds a card in linked exile and phases out. It has not
/// left the battlefield (702.26d): the card stays exiled, linked to the Bat,
/// and schema 5 shows that link to the phased-out Bat. Once the Bat phases
/// in and then leaves, the card returns.
#[test]
fn deep_cavern_bat_keeps_its_linked_exile_while_phased_out() {
    let mut state = game(true);
    let held = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let bat = put(&mut state, P0, "Deep-Cavern Bat", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 1);
    act(&mut state, Action::CastSpell(bat));
    run_until(&mut state, |state, decision| match decision {
        Decision::ChooseTargets { .. } | Decision::ChooseEffectTargets { .. } => true,
        Decision::CastSpellOrPass { .. } => {
            state.stack.is_empty() && state.objects.get(bat).zone == Zone::Battlefield
        }
        _ => false,
    });
    choose_bat_exile(&mut state, held);
    settle(&mut state);
    assert_eq!(state.objects.get(held).zone, Zone::Exile);

    phase_out_with_gates(&mut state, P0, bat);
    settle(&mut state);
    assert_eq!(state.objects.get(held).zone, Zone::Exile, "still exiled");
    let observation = public_view(&state);
    assert!(
        relations(&observation).iter().any(|relation| {
            relation["relation_kind"] == "exiled_by"
                && relation["object"]["arena_id"] == held.0
                && relation["exiled_by"] == battlefield_ref(&state, bat)
        }),
        "{:#?}",
        relations(&observation)
    );

    to_main_of(&mut state, P1);
    to_main_of(&mut state, P0);
    assert_eq!(state.objects.get(bat).zone, Zone::Battlefield);
    assert_eq!(state.objects.get(held).zone, Zone::Exile);
    public_view(&state);
    propose_and_commit(&mut state, ProposedEvent::zone_change(bat, Zone::Graveyard));
    settle(&mut state);
    assert_eq!(state.objects.get(held).zone, Zone::Hand, "returned");
}

/// Answers the Bat's entry trigger: P1 as its target, then `card` to exile.
fn choose_bat_exile(state: &mut GameState, card: ObjectId) {
    for _ in 0..60 {
        match next(state) {
            Decision::ChooseTargets { .. } => act(state, Action::ChooseTarget(Target::Player(P1))),
            Decision::ChooseEffectTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(card)));
                act(state, Action::ChooseEffectTarget(Target::Object(card)));
                return;
            }
            decision => act(state, routine(decision)),
        }
    }
    panic!("the Bat never offered its exile");
}

/// Review finding: the Bat phases out while its entry trigger waits. An
/// "until this leaves the battlefield" exile whose source has only phased
/// out still exiles, linked to it (610.3c does not apply: it has not left),
/// and the card returns when the Bat later leaves.
#[test]
fn deep_cavern_bat_entry_trigger_after_it_phased_out_exiles_with_its_link() {
    let mut state = game(true);
    let held = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    let bat = put(&mut state, P0, "Deep-Cavern Bat", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 1);
    act(&mut state, Action::CastSpell(bat));
    run_until(&mut state, |state, decision| match decision {
        Decision::ChooseTargets { .. } => true,
        _ => state.objects.get(bat).zone == Zone::Battlefield && !state.stack.is_empty(),
    });
    if let Decision::ChooseTargets { .. } = next(&mut state) {
        act(&mut state, Action::ChooseTarget(Target::Player(P1)));
    }
    run_until(&mut state, priority_for(P0));
    assert_eq!(state.stack.len(), 1, "the Bat's entry trigger waits");
    phase_out_with_gates(&mut state, P0, bat);
    public_view(&state);
    choose_bat_exile(&mut state, held);
    settle(&mut state);
    assert_eq!(state.objects.get(held).zone, Zone::Exile);
    assert_eq!(
        state.objects.get(held).v4.exiled_by,
        Some(ObjectLinkV4 {
            object: bat,
            zone_change_count: state.objects.get(bat).zone_change_count,
        })
    );
    public_view(&state);

    to_main_of(&mut state, P1);
    to_main_of(&mut state, P0);
    propose_and_commit(&mut state, ProposedEvent::zone_change(bat, Zone::Graveyard));
    settle(&mut state);
    assert_eq!(state.objects.get(held).zone, Zone::Hand, "returned");
}

/// Review finding: damage from a source that phased out uses its last known
/// information (608.2h). Walking Ballista equipped with Shadowspear (lifelink)
/// pings P1 and phases out, with the Shadowspear, before the ping resolves:
/// the damage has lifelink.
#[test]
fn damage_from_a_phased_out_source_has_its_last_known_lifelink() {
    let mut state = game(true);
    let ballista = put(&mut state, P0, "Walking Ballista", Zone::Battlefield);
    state.objects.get_mut(ballista).counters.plus1_plus1 = 2;
    let spear = put(&mut state, P0, "Shadowspear", Zone::Battlefield);
    attach(&mut state, spear, ballista);
    act(&mut state, Action::ActivateAbility(ballista, 1));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Player(P1)));
            act(&mut state, Action::ChooseTarget(Target::Player(P1)));
        }
        other => panic!("expected the ping's target, got {other:?}"),
    }
    phase_out_with_gates(&mut state, P0, ballista);
    assert!(phased_out(&state, spear));
    public_view(&state);
    settle(&mut state);
    assert_eq!(state.players[1].life, 19);
    assert_eq!(state.players[0].life, 21, "lifelink from the Shadowspear");
}

#[test]
fn damage_from_a_phased_out_source_has_its_last_known_deathtouch() {
    let mut state = game(true);
    let ballista = put(&mut state, P0, "Walking Ballista", Zone::Battlefield);
    state.objects.get_mut(ballista).counters.plus1_plus1 = 2;
    let collar = put(&mut state, P0, "Basilisk Collar", Zone::Battlefield);
    let victim = put(&mut state, P1, "Glaring Fleshraker", Zone::Battlefield);
    attach(&mut state, collar, ballista);
    act(&mut state, Action::ActivateAbility(ballista, 1));
    let Decision::ChooseTargets { legal_targets, .. } = next(&mut state) else {
        panic!("expected a Ballista damage target");
    };
    assert!(legal_targets.contains(&Target::Object(victim)));
    act(&mut state, Action::ChooseTarget(Target::Object(victim)));
    phase_out_with_gates(&mut state, P0, ballista);
    settle(&mut state);
    assert_eq!(state.objects.get(victim).zone, Zone::Graveyard);
    assert_eq!(state.players[0].life, 21);
}

/// `state` as it is and as loaded from its own save.
fn curie_live_and_reloaded(state: GameState) -> [GameState; 2] {
    let loaded = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    [state, loaded]
}

/// `actor`'s first main phase with `attacker` on their battlefield.
fn curie_game(actor: PlayerId, attacker: &str) -> (GameState, ObjectId) {
    let mut state = game(true);
    state.active_player = actor;
    state.priority_player = actor;
    let attacker = put(&mut state, actor, attacker, Zone::Battlefield);
    (state, attacker)
}

/// `attacker` hits the opponent, and its draw waits on the stack with `actor`
/// holding priority.
fn curie_hits(state: &mut GameState, actor: PlayerId, attacker: ObjectId) {
    run_until(state, |_, decision| {
        matches!(decision, Decision::DeclareAttackers { .. })
    });
    act(state, Action::DeclareAttackers(vec![attacker]));
    run_until(state, |state, decision| {
        priority_for(actor)(state, decision)
            && matches!(&state.stack[..], [item] if item.source == attacker)
    });
}

/// In response to her draw, Curie becomes a copy of `actor`'s only other
/// artifact creature.
fn curie_becomes_a_copy(state: &mut GameState, actor: PlayerId, curie: ObjectId) {
    pool(state, actor, &[ManaColor::U], 1);
    act(state, Action::ActivateAbility(curie, 0));
    run_until(state, |state, decision| {
        priority_for(actor)(state, decision) && state.stack.len() == 1
    });
}

/// The base power saved with the first phased-out permanent.
fn curie_saved_power(state: &GameState) -> Option<u64> {
    let saved = serde_json::to_value(state).unwrap();
    let row = &saved["eternal_v1"]["e5a"]["phased_out"][0];
    row.get("base_power").map(|power| power.as_u64().unwrap())
}

/// The draw resolves without its source and draws `count` cards, live and
/// after a reload while it waits. Then its base power isn't saved any more.
fn curie_draws(state: GameState, actor: PlayerId, source: ObjectId, count: usize) {
    assert!(phased_out(&state, source));
    assert_eq!(state.stack.len(), 1, "the draw waits");
    assert_eq!(curie_saved_power(&state), Some(count as u64));
    let hand = |state: &GameState| state.players[actor.index()].hand.len();
    let before = hand(&state);
    let ended = curie_live_and_reloaded(state).map(|mut state| {
        settle(&mut state);
        assert_eq!(hand(&state), before + count, "{actor:?}");
        assert!(phased_out(&state, source));
        assert_eq!(curie_saved_power(&state), None);
        serde_json::to_value(&state).unwrap()
    });
    assert_eq!(ended[0], ended[1]);
}

/// #1614: Curie, Emergent Intelligence phases out while "draw cards equal to
/// its base power" waits. The draw uses her base power as she phased out
/// (608.2h): 1, without her +1/+1 counters.
#[test]
fn curies_draw_uses_her_base_power_as_she_phased_out() {
    for actor in [P0, P1] {
        let (mut state, curie) = curie_game(actor, "Curie, Emergent Intelligence");
        state.objects.get_mut(curie).counters.plus1_plus1 = 2;
        curie_hits(&mut state, actor, curie);
        phase_out_with_gates(&mut state, actor, curie);
        public_view(&state);
        curie_draws(state, actor, curie, 1);
    }
}

/// #1614: in response to her draw Curie becomes a copy of Phyrexian
/// Dreadnought, and then she phases out. Her base power is 12.
#[test]
fn curies_draw_uses_the_base_power_of_her_copy_as_she_phased_out() {
    for actor in [P0, P1] {
        let (mut state, curie) = curie_game(actor, "Curie, Emergent Intelligence");
        put(
            &mut state,
            actor,
            "Phyrexian Dreadnought",
            Zone::Battlefield,
        );
        curie_hits(&mut state, actor, curie);
        curie_becomes_a_copy(&mut state, actor, curie);
        assert_eq!(engine::effective_base_power(&state, curie), Some(12));
        phase_out_with_gates(&mut state, actor, curie);
        curie_draws(state, actor, curie, 12);
    }
}

/// #1614: a creature has Curie's ability only through Assimilation Aegis. The
/// Aegis phases out with it, and its own printing, with base power 2, shows
/// again. The draw still uses the base power it had as Curie, 1.
#[test]
fn a_creature_with_curies_ability_from_aegis_draws_its_last_base_power() {
    for actor in [P0, P1] {
        let (mut state, host) = curie_game(actor, "Hypnotic Specter");
        assert_eq!(engine::effective_base_power(&state, host), Some(2));
        let model = put(
            &mut state,
            actor.opponent(),
            "Curie, Emergent Intelligence",
            Zone::Battlefield,
        );
        let aegis = put(&mut state, actor, "Assimilation Aegis", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U, ManaColor::W], 1);
        act(&mut state, Action::CastSpell(aegis));
        let target = run_until(&mut state, |_, decision| {
            matches!(decision, Decision::ChooseTargets { .. })
        });
        assert!(
            matches!(target, Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(model)))
        );
        act(&mut state, Action::ChooseTarget(Target::Object(model)));
        settle(&mut state);
        assert_eq!(state.objects.get(model).zone, Zone::Exile);
        pool(&mut state, actor, &[ManaColor::W; 2], 0);
        act(&mut state, Action::ActivateAbility(aegis, 0));
        let target = next(&mut state);
        assert!(
            matches!(target, Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(host)))
        );
        act(&mut state, Action::ChooseTarget(Target::Object(host)));
        settle(&mut state);
        assert_eq!(engine::effective_base_power(&state, host), Some(1));

        curie_hits(&mut state, actor, host);
        phase_out_with_gates(&mut state, actor, host);
        assert!(phased_out(&state, aegis));
        assert_eq!(state.objects.get(host).card_def, id("Hypnotic Specter"));
        curie_draws(state, actor, host, 1);
    }
}

/// #1614: Curie's draw waits for a dredge choice after she phased out. The
/// game loads at that choice, and the rest of the draw follows.
#[test]
fn a_dredge_choice_in_phased_out_curies_draw_survives_a_reload() {
    for actor in [P0, P1] {
        let (mut state, curie) = curie_game(actor, "Curie, Emergent Intelligence");
        put(
            &mut state,
            actor,
            "Phyrexian Dragon Engine",
            Zone::Battlefield,
        );
        curie_hits(&mut state, actor, curie);
        curie_becomes_a_copy(&mut state, actor, curie);
        assert_eq!(engine::effective_base_power(&state, curie), Some(2));
        phase_out_with_gates(&mut state, actor, curie);
        let thug = put(&mut state, actor, "Golgari Thug", Zone::Graveyard);
        let hand = state.players[actor.index()].hand.len();
        let choice = run_until(&mut state, |_, decision| {
            matches!(decision, Decision::ChooseEffectTargets { .. })
        });
        assert!(
            matches!(&choice, Decision::ChooseEffectTargets { player, source, legal_targets, .. }
            if *player == actor && *source == curie && legal_targets[..] == [Target::Object(thug)])
        );
        for mut state in curie_live_and_reloaded(state) {
            assert_eq!(next(&mut state), choice);
            act(&mut state, Action::ChooseEffectTarget(Target::Object(thug)));
            settle(&mut state);
            assert_eq!(state.objects.get(thug).zone, Zone::Hand);
            assert_eq!(state.players[actor.index()].hand.len(), hand + 2);
        }
    }
}

/// The base power is saved and hashed only while a draw of Curie's waits. A
/// phased-out Curie without one is saved as before.
#[test]
fn a_phased_out_curie_records_a_base_power_only_while_her_draw_waits() {
    for hits in [false, true] {
        let (mut state, curie) = curie_game(P0, "Curie, Emergent Intelligence");
        if hits {
            curie_hits(&mut state, P0, curie);
        }
        phase_out_with_gates(&mut state, P0, curie);
        assert_eq!(curie_saved_power(&state), hits.then_some(1));
        if hits {
            let mut saved = serde_json::to_value(&state).unwrap();
            let row = &mut saved["eternal_v1"]["e5a"]["phased_out"][0];
            row["base_power"] = json!(2);
            let other: GameState = serde_json::from_value(saved).unwrap();
            assert_ne!(state.state_hash(), other.state_hash());
        }
    }
}

/// Stifle counters the draw of a phased-out Curie. Nothing is drawn, and her
/// base power isn't saved any more.
#[test]
fn a_countered_draw_of_a_phased_out_curie_forgets_her_base_power() {
    for actor in [P0, P1] {
        let (mut state, curie) = curie_game(actor, "Curie, Emergent Intelligence");
        curie_hits(&mut state, actor, curie);
        phase_out_with_gates(&mut state, actor, curie);
        let [draw] = &state.stack[..] else {
            panic!("only the draw waits");
        };
        let draw = Target::StackItem(draw.v4.stack_item_id);
        assert_eq!(curie_saved_power(&state), Some(1));
        let hand = state.players[actor.index()].hand.len();
        let opponent = actor.opponent();
        let stifle = put(&mut state, opponent, "Stifle", Zone::Hand);
        run_until(&mut state, priority_for(opponent));
        pool(&mut state, opponent, &[ManaColor::U], 0);
        act(&mut state, Action::CastSpell(stifle));
        let target = next(&mut state);
        assert!(
            matches!(&target, Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&draw))
        );
        act(&mut state, Action::ChooseTarget(draw));
        settle(&mut state);
        assert!(phased_out(&state, curie));
        assert_eq!(state.players[actor.index()].hand.len(), hand);
        assert_eq!(curie_saved_power(&state), None);
    }
}

#[test]
fn a_phased_out_curator_records_the_exiled_card_for_its_return() {
    let mut state = game(true);
    let curator = put(&mut state, P0, "Keen-Eyed Curator", Zone::Battlefield);
    let ballista = put(&mut state, P1, "Walking Ballista", Zone::Graveyard);
    let forest = put(&mut state, P1, "Forest", Zone::Graveyard);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Graveyard);
    for (card, phase_in_response) in [(ballista, false), (forest, false), (bolt, true)] {
        pool(&mut state, P0, &[], 1);
        act(&mut state, Action::ActivateAbility(curator, 0));
        let Decision::ChooseTargets { legal_targets, .. } = next(&mut state) else {
            panic!("expected a Curator graveyard target");
        };
        assert!(legal_targets.contains(&Target::Object(card)));
        act(&mut state, Action::ChooseTarget(Target::Object(card)));
        if phase_in_response {
            phase_out_with_gates(&mut state, P0, curator);
        }
        settle(&mut state);
        assert_eq!(state.objects.get(card).zone, Zone::Exile);
    }
    to_main_of(&mut state, P0);
    assert_eq!(engine::effective_power(&state, curator), 7);
}

/// Review finding: a phased-out permanent is in the schema 5 observation, so
/// two states that differ only in its counters read differently.
#[test]
fn a_phased_out_permanents_counters_are_public() {
    let mut state = game(true);
    let ballista = put(&mut state, P0, "Walking Ballista", Zone::Battlefield);
    state.objects.get_mut(ballista).counters.plus1_plus1 = 1;
    phase_out_with_gates(&mut state, P0, ballista);
    settle(&mut state);
    let mut other = state.clone();
    other.objects.get_mut(ballista).counters.plus1_plus1 = 3;
    let (one, three) = (public_view(&state), public_view(&other));
    assert_ne!(
        one["visible_projection_hash"],
        three["visible_projection_hash"]
    );
    assert_eq!(
        phased_out_record(&three)[0]["card"]["counters"]["plus1_plus1"],
        3
    );
    let mut stripped = [one, three];
    for observation in &mut stripped {
        observation["projection"]["phased_out"] = Value::Null;
        observation["visible_projection_hash"] = Value::Null;
    }
    assert_eq!(
        stripped[0], stripped[1],
        "the record is the only difference"
    );
}

/// Review finding: Shifting Woodland phased out while it is a copy of a
/// creature card still stops being a copy at the cleanup step (its "until end
/// of turn" ends, 702.26e), so it phases in as Shifting Woodland.
#[test]
fn shifting_woodland_copy_ends_at_cleanup_while_phased_out() {
    let mut state = game(true);
    let woodland = put(&mut state, P0, "Shifting Woodland", Zone::Battlefield);
    let raker = put(&mut state, P0, "Glaring Fleshraker", Zone::Graveyard);
    for card in ["Forest", "Lightning Bolt", "Sol Ring", "Demonic Tutor"] {
        put(&mut state, P0, card, Zone::Graveyard);
    }
    pool(&mut state, P0, &[ManaColor::G, ManaColor::G], 2);
    act(&mut state, Action::ActivateAbility(woodland, 0));
    match next(&mut state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(raker)));
            act(&mut state, Action::ChooseTarget(Target::Object(raker)));
        }
        other => panic!("expected Woodland's target, got {other:?}"),
    }
    settle(&mut state);
    assert_eq!(
        state.objects.get(woodland).card_def,
        id("Glaring Fleshraker")
    );
    phase_out_with_gates(&mut state, P0, woodland);
    settle(&mut state);
    to_main_of(&mut state, P1);
    assert!(phased_out(&state, woodland));
    assert_eq!(
        state.objects.get(woodland).card_def,
        id("Shifting Woodland")
    );
    to_main_of(&mut state, P0);
    assert_eq!(state.objects.get(woodland).zone, Zone::Battlefield);
    assert_eq!(
        state.objects.get(woodland).card_def,
        id("Shifting Woodland")
    );
}

/// Census stop `InvalidEffectContinuation` with Animate Dead: the reanimated
/// creature phases out and takes Animate Dead with it (702.26g). Both phase
/// in together, and Animate Dead's link to the creature survived: when Animate
/// Dead later leaves, the creature is sacrificed.
#[test]
fn animate_dead_phases_out_with_its_creature_and_keeps_its_link() {
    let mut state = game(true);
    let corpse = put(&mut state, P0, "Glaring Fleshraker", Zone::Graveyard);
    let animate = put(&mut state, P0, "Animate Dead", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 1);
    act(&mut state, Action::CastSpell(animate));
    for _ in 0..60 {
        match next(&mut state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(corpse)));
                act(&mut state, Action::ChooseTarget(Target::Object(corpse)));
            }
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty()
                    && state.engine.pending_triggers.is_empty()
                    && state.objects.get(corpse).zone == Zone::Battlefield =>
            {
                break
            }
            decision => act(&mut state, routine(decision)),
        }
    }
    assert_eq!(state.objects.get(corpse).zone, Zone::Battlefield);
    assert_eq!(state.objects.get(corpse).attachments, vec![animate]);

    phase_out_with_gates(&mut state, P0, corpse);
    assert!(phased_out(&state, animate), "phased out indirectly");
    settle(&mut state);
    let observation = public_view(&state);
    let record = phased_out_record(&observation);
    assert_eq!(record.len(), 2);
    assert_eq!(
        record[1]["phased_out_with"],
        battlefield_ref(&state, corpse)
    );

    to_main_of(&mut state, P1);
    to_main_of(&mut state, P0);
    assert_eq!(state.objects.get(corpse).zone, Zone::Battlefield);
    assert_eq!(state.objects.get(animate).zone, Zone::Battlefield);
    assert_eq!(state.objects.get(corpse).attachments, vec![animate]);
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(animate, Zone::Graveyard),
    );
    settle(&mut state);
    assert_eq!(
        state.objects.get(corpse).zone,
        Zone::Graveyard,
        "sacrificed when Animate Dead leaves"
    );
}

/// Review finding: an ability whose source phased out halted when it read
/// its source (taking the initiative). White Plume Adventurer phases out
/// while its entry trigger waits; the trigger still resolves (113.7a) and its
/// controller takes the initiative.
#[test]
fn taking_the_initiative_from_a_phased_out_source() {
    let mut state = game(true);
    let plume = put(&mut state, P0, "White Plume Adventurer", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 2);
    act(&mut state, Action::CastSpell(plume));
    run_until(&mut state, |state, _| {
        state.objects.get(plume).zone == Zone::Battlefield && !state.stack.is_empty()
    });
    phase_out_with_gates(&mut state, P0, plume);
    assert_eq!(state.stack.len(), 1, "the entry trigger waits");
    public_view(&state);
    settle(&mut state);
    assert_eq!(state.initiative, Some(P0));
    to_main_of(&mut state, P1);
    to_main_of(&mut state, P0);
    assert_eq!(state.objects.get(plume).zone, Zone::Battlefield);
}

/// P0's first main phase with P0's Walking Ballista, one +1/+1 counter on it.
fn tidebinder_game() -> (GameState, ObjectId) {
    let mut state = game(true);
    let ballista = put(&mut state, P0, "Walking Ballista", Zone::Battlefield);
    state.objects.get_mut(ballista).counters.plus1_plus1 = 1;
    (state, ballista)
}

/// P0 pays {4} for Walking Ballista's "put a +1/+1 counter on this creature"
/// at their next priority. Returns the ability, waiting on the stack.
fn tidebinder_ballista_ability(state: &mut GameState, ballista: ObjectId) -> StackItemId {
    run_until(state, priority_for(P0));
    pool(state, P0, &[], 4);
    act(state, Action::ActivateAbility(ballista, 0));
    next(state);
    let ability = state.stack.last().expect("Ballista's ability waits");
    assert_eq!(ability.source, ballista);
    ability.v4.stack_item_id
}

/// Whether `ability` is still on the stack.
fn tidebinder_waits(state: &GameState, ability: StackItemId) -> bool {
    state
        .stack
        .iter()
        .any(|item| item.v4.stack_item_id == ability)
}

/// `player` casts Tishana's Tidebinder ({2}{U}, flash) at their next priority
/// and its entry trigger counters `ability`. Returns the Tidebinder at the
/// first decision after the ability left the stack.
fn tidebinder_counters(state: &mut GameState, player: PlayerId, ability: StackItemId) -> ObjectId {
    let tidebinder = put(state, player, "Tishana's Tidebinder", Zone::Hand);
    run_until(state, priority_for(player));
    pool(state, player, &[ManaColor::U], 2);
    act(state, Action::CastSpell(tidebinder));
    let mut targeted = false;
    for _ in 0..60 {
        match next(state) {
            Decision::ChooseTargets {
                spell,
                legal_targets,
                ..
            } if !targeted => {
                assert_eq!(spell, tidebinder);
                assert!(
                    legal_targets.contains(&Target::StackItem(ability)),
                    "{legal_targets:?}"
                );
                act(state, Action::ChooseTarget(Target::StackItem(ability)));
                targeted = true;
            }
            _ if targeted && !tidebinder_waits(state, ability) => {
                assert_eq!(state.objects.get(tidebinder).zone, Zone::Battlefield);
                return tidebinder;
            }
            decision => act(state, routine(decision)),
        }
    }
    panic!("the Tidebinder never countered the ability");
}

/// `object`'s current incarnation.
fn tidebinder_incarnation(state: &GameState, object: ObjectId) -> ObjectLinkV4 {
    ObjectLinkV4 {
        object,
        zone_change_count: state.objects.get(object).zone_change_count,
    }
}

/// The Tidebinder links `host` records, oldest first: the incarnation each
/// lasts for, and its timestamp.
fn tidebinder_links(state: &GameState, host: ObjectId) -> Vec<(ObjectLinkV4, u64)> {
    state
        .objects
        .get(host)
        .v4
        .creature_upgrade
        .iter()
        .flat_map(|upgrade| &upgrade.suppressed_by)
        .map(|link| (link.source, link.timestamp))
        .collect()
}

/// Whether P0, holding {4} at priority, is offered Ballista's "{4}: put a
/// +1/+1 counter on this creature", checked against the engine taking that
/// answer. Asked of a copy of the game, which itself spends nothing.
fn tidebinder_ballista_can_grow(state: &GameState, ballista: ObjectId) -> bool {
    let mut probe = state.clone();
    run_until(&mut probe, priority_for(P0));
    pool(&mut probe, P0, &[], 4);
    let Decision::CastSpellOrPass {
        player,
        activatable_abilities,
        ..
    } = next(&mut probe)
    else {
        panic!("P0 holds priority");
    };
    assert_eq!(player, P0);
    let offered = activatable_abilities.contains(&(ballista, 0));
    let taken = engine::step(&mut probe, Action::ActivateAbility(ballista, 0)).is_ok();
    assert_eq!(offered, taken, "the engine takes the answers it offers");
    offered
}

/// P0 pays {4} for Ballista's ability and it resolves: one more counter.
fn tidebinder_ballista_grows(state: &mut GameState, ballista: ObjectId) {
    let counters = state.objects.get(ballista).counters.plus1_plus1;
    tidebinder_ballista_ability(state, ballista);
    settle(state);
    assert_eq!(
        state.objects.get(ballista).counters.plus1_plus1,
        counters + 1,
        "the ability resolved"
    );
}

/// `player` casts Lightning Bolt at `creature` at their next priority, and all
/// that follows resolves.
fn bolt(state: &mut GameState, player: PlayerId, creature: ObjectId) {
    let bolt = put(state, player, "Lightning Bolt", Zone::Hand);
    run_until(state, priority_for(player));
    pool(state, player, &[ManaColor::R], 0);
    act(state, Action::CastSpell(bolt));
    match next(state) {
        Decision::ChooseTargets { legal_targets, .. } => {
            assert!(legal_targets.contains(&Target::Object(creature)));
            act(state, Action::ChooseTarget(Target::Object(creature)));
        }
        other => panic!("expected the Bolt's target, got {other:?}"),
    }
    settle(state);
}

/// [`bolt`], and `creature` is in the graveyard after it: an ordinary departure
/// from the battlefield.
fn tidebinder_bolted(state: &mut GameState, player: PlayerId, creature: ObjectId) {
    bolt(state, player, creature);
    assert_eq!(state.objects.get(creature).zone, Zone::Graveyard);
}

/// P0's Walking Ballista pays {4} for a counter and P1's Tishana's Tidebinder
/// counters that ability: Ballista loses all abilities for as long as that
/// Tidebinder remains on the battlefield. Returns Ballista and the
/// Tidebinder, at P0's priority with the stack empty.
fn tidebinder_binds_ballista() -> (GameState, ObjectId, ObjectId) {
    let (mut state, ballista) = tidebinder_game();
    let ability = tidebinder_ballista_ability(&mut state, ballista);
    let tidebinder = tidebinder_counters(&mut state, P1, ability);
    assert!(state.stack.is_empty());
    assert_eq!(
        state.objects.get(ballista).counters.plus1_plus1,
        1,
        "the ability was countered"
    );
    let links = tidebinder_links(&state, ballista);
    assert_eq!(links.len(), 1, "{links:?}");
    assert_eq!(links[0].0, tidebinder_incarnation(&state, tidebinder));
    assert!(
        !tidebinder_ballista_can_grow(&state, ballista),
        "Ballista has no abilities, whatever P0 can pay"
    );
    (state, ballista, tidebinder)
}

/// Ballista pays {4} twice and P1's two Tidebinders counter one of those
/// abilities each, so Ballista records a link to each, the first
/// Tidebinder's first. Returns Ballista and the Tidebinders in that order.
fn tidebinder_two_bind_ballista() -> (GameState, ObjectId, [ObjectId; 2]) {
    let (mut state, ballista) = tidebinder_game();
    let below = tidebinder_ballista_ability(&mut state, ballista);
    let above = tidebinder_ballista_ability(&mut state, ballista);
    assert_ne!(below, above);
    let first = tidebinder_counters(&mut state, P1, above);
    assert!(tidebinder_waits(&state, below), "the other ability waits");
    let second = tidebinder_counters(&mut state, P1, below);
    assert!(state.stack.is_empty());
    assert_eq!(state.objects.get(ballista).counters.plus1_plus1, 1);
    let links = tidebinder_links(&state, ballista);
    assert_eq!(
        links.iter().map(|link| link.0).collect::<Vec<_>>(),
        [first, second].map(|tidebinder| tidebinder_incarnation(&state, tidebinder))
    );
    assert!(links[0].1 < links[1].1, "in timestamp order");
    assert!(!tidebinder_ballista_can_grow(&state, ballista));
    (state, ballista, [first, second])
}

/// #1214: Tishana's Tidebinder counters an ability, and its source "loses
/// all abilities for as long as Tishana's Tidebinder remains on the
/// battlefield". That duration ends when the Tidebinder phases out and does
/// not start again when it phases in (702.26f, 611.2b), though it is still
/// the same permanent (702.26d): Ballista activates again and gets its
/// counter.
#[test]
fn tidebinder_suppression_ends_for_good_when_it_phases_out() {
    let (mut state, ballista, tidebinder) = tidebinder_binds_ballista();
    let bound = tidebinder_incarnation(&state, tidebinder);

    phase_out_with_gates(&mut state, P0, tidebinder);
    assert!(
        tidebinder_ballista_can_grow(&state, ballista),
        "nothing binds Ballista while the Tidebinder is phased out"
    );

    to_main_of(&mut state, P1);
    assert!(state.players[1].battlefield.contains(&tidebinder));
    assert_eq!(state.objects.get(tidebinder).zone, Zone::Battlefield);
    assert_eq!(tidebinder_incarnation(&state, tidebinder), bound);
    assert_eq!(
        state.objects.get(ballista).counters.plus1_plus1,
        1,
        "the countered ability stayed countered"
    );
    // Before #1214 the Tidebinder's return bound Ballista again here.
    assert!(
        tidebinder_ballista_can_grow(&state, ballista),
        "the duration ended when the Tidebinder phased out"
    );
    tidebinder_ballista_grows(&mut state, ballista);
    assert_eq!(state.objects.get(ballista).counters.plus1_plus1, 2);
    assert!(
        tidebinder_links(&state, ballista).is_empty(),
        "no link is left to apply again"
    );
}

/// #1214: the Tidebinder phases out while the permanent it bound is itself
/// phased out, and is back before that permanent is. The duration ended on
/// the phased-out permanent too: Ballista phases in with its abilities.
#[test]
fn tidebinder_suppression_of_a_phased_out_permanent_ends_when_it_phases_out() {
    let (mut state, ballista, tidebinder) = tidebinder_binds_ballista();
    phase_out_with_gates(&mut state, P0, ballista);
    phase_out_with_gates(&mut state, P1, tidebinder);
    assert!(phased_out(&state, ballista), "Ballista was out first");

    to_main_of(&mut state, P1);
    assert!(state.players[1].battlefield.contains(&tidebinder));
    assert!(phased_out(&state, ballista), "the Tidebinder is back first");
    to_main_of(&mut state, P0);
    assert!(state.players[0].battlefield.contains(&ballista));
    assert_eq!(state.objects.get(ballista).counters.plus1_plus1, 1);
    // Before #1214 Ballista phased in bound by the returned Tidebinder.
    assert!(
        tidebinder_ballista_can_grow(&state, ballista),
        "the duration ended while Ballista was phased out"
    );
    tidebinder_ballista_grows(&mut state, ballista);
    assert_eq!(state.objects.get(ballista).counters.plus1_plus1, 2);
    assert!(tidebinder_links(&state, ballista).is_empty());
}

/// Control for #1214 (holds with and without it): the duration follows the
/// Tidebinder, not the permanent it bound. Ballista phases out and in while
/// the Tidebinder stays on the battlefield, and is still bound, by the same
/// link. The Tidebinder then dies, and that ordinary departure frees
/// Ballista without touching the record.
#[test]
fn tidebinder_suppression_holds_while_only_its_host_phases() {
    let (mut state, ballista, tidebinder) = tidebinder_binds_ballista();
    let links = tidebinder_links(&state, ballista);

    phase_out_with_gates(&mut state, P0, ballista);
    to_main_of(&mut state, P1);
    assert!(phased_out(&state, ballista));
    to_main_of(&mut state, P0);
    assert!(state.players[0].battlefield.contains(&ballista));
    assert_eq!(state.objects.get(tidebinder).zone, Zone::Battlefield);
    assert!(
        !tidebinder_ballista_can_grow(&state, ballista),
        "the Tidebinder never left the battlefield"
    );
    assert_eq!(tidebinder_links(&state, ballista), links);

    tidebinder_bolted(&mut state, P0, tidebinder);
    assert!(tidebinder_ballista_can_grow(&state, ballista));
    tidebinder_ballista_grows(&mut state, ballista);
    assert_eq!(state.objects.get(ballista).counters.plus1_plus1, 2);
    assert_eq!(tidebinder_links(&state, ballista), links);
}

/// Control for #1214 (holds with and without it): a second Tidebinder's
/// duration is its own. While the first is phased out, and once it is back,
/// the second still binds Ballista, by its link as recorded.
#[test]
fn tidebinder_second_suppressor_holds_while_the_first_phases() {
    let (mut state, ballista, [first, second]) = tidebinder_two_bind_ballista();
    let link = tidebinder_links(&state, ballista)[1];
    assert_eq!(link.0, tidebinder_incarnation(&state, second));

    phase_out_with_gates(&mut state, P0, first);
    assert!(
        !tidebinder_ballista_can_grow(&state, ballista),
        "the second Tidebinder still binds Ballista"
    );
    assert_eq!(tidebinder_links(&state, ballista).last(), Some(&link));

    to_main_of(&mut state, P1);
    assert!(state.players[1].battlefield.contains(&first));
    assert_eq!(state.objects.get(second).zone, Zone::Battlefield);
    assert!(!tidebinder_ballista_can_grow(&state, ballista));
    assert_eq!(tidebinder_links(&state, ballista).last(), Some(&link));
}

/// #1214: of two Tidebinders that bound Ballista, the first phases out and
/// in, then the second dies. Only the second still bound Ballista, so
/// Ballista is free: the first's link, and only that one, was retired when
/// it phased out.
#[test]
fn tidebinder_first_link_stays_ended_once_the_second_leaves() {
    let (mut state, ballista, [first, second]) = tidebinder_two_bind_ballista();
    let link = tidebinder_links(&state, ballista)[1];
    phase_out_with_gates(&mut state, P0, first);
    to_main_of(&mut state, P1);
    assert!(state.players[1].battlefield.contains(&first));

    tidebinder_bolted(&mut state, P0, second);
    // Before #1214 the first Tidebinder, back on the battlefield, bound
    // Ballista again here.
    assert!(
        tidebinder_ballista_can_grow(&state, ballista),
        "the first Tidebinder's duration ended when it phased out"
    );
    tidebinder_ballista_grows(&mut state, ballista);
    assert_eq!(state.objects.get(ballista).counters.plus1_plus1, 2);
    assert_eq!(tidebinder_links(&state, ballista), vec![link]);
}

/// `player` pays {4} for their Walking Ballista's "put a +1/+1 counter on
/// this creature" at their next priority. Returns the ability, waiting on
/// the stack.
fn tidebinder_ability_of(
    state: &mut GameState,
    player: PlayerId,
    ballista: ObjectId,
) -> StackItemId {
    run_until(state, priority_for(player));
    pool(state, player, &[], 4);
    act(state, Action::ActivateAbility(ballista, 0));
    next(state);
    let ability = state.stack.last().expect("Ballista's ability waits");
    assert_eq!(ability.source, ballista);
    assert_eq!(ability.controller, player);
    ability.v4.stack_item_id
}

/// Whether `player`, holding {4} at their next priority, is offered that
/// ability, checked against the engine taking that answer. Asked of a copy
/// of the game, which itself spends nothing.
fn tidebinder_offered_to(state: &GameState, player: PlayerId, ballista: ObjectId) -> bool {
    let mut probe = state.clone();
    run_until(&mut probe, priority_for(player));
    pool(&mut probe, player, &[], 4);
    let Decision::CastSpellOrPass {
        player: actor,
        activatable_abilities,
        ..
    } = next(&mut probe)
    else {
        panic!("{player:?} holds priority");
    };
    assert_eq!(actor, player);
    let offered = activatable_abilities.contains(&(ballista, 0));
    let taken = engine::step(&mut probe, Action::ActivateAbility(ballista, 0)).is_ok();
    assert_eq!(offered, taken, "the engine takes the answers it offers");
    offered
}

/// Plays the same stretch in the live game and in its reloaded copy, then
/// checks that they are still the same game: the same decision, state (every
/// event so far included), hash and public record.
fn tidebinder_in_step(games: &mut [GameState; 2], play: impl Fn(&mut GameState)) {
    for game in games.iter_mut() {
        play(game);
    }
    let [live, reloaded] = games;
    assert_eq!(next(live), next(reloaded));
    assert_eq!(live, reloaded);
    assert_eq!(live.state_hash(), reloaded.state_hash());
    assert_eq!(public_view(live), public_view(reloaded));
}

/// #1214 with the seats reversed and a reload: P1's Ballista is bound by two
/// of P0's Tidebinders, each of which countered an ability P1 paid for. The
/// game is saved and reloaded while the first Tidebinder is phased out, and
/// both copies play on. In each, the first Tidebinder comes back without
/// binding Ballista again, the second binds it until it dies, and then
/// Ballista's ability can be activated and resolves.
#[test]
fn tidebinder_ended_link_stays_ended_in_a_game_reloaded_while_it_is_out() {
    let mut state = game(true);
    to_main_of(&mut state, P1);
    let ballista = put(&mut state, P1, "Walking Ballista", Zone::Battlefield);
    state.objects.get_mut(ballista).counters.plus1_plus1 = 1;
    let below = tidebinder_ability_of(&mut state, P1, ballista);
    let above = tidebinder_ability_of(&mut state, P1, ballista);
    assert_ne!(below, above);
    let first = tidebinder_counters(&mut state, P0, above);
    let second = tidebinder_counters(&mut state, P0, below);
    assert!(state.stack.is_empty());
    assert_eq!(state.objects.get(ballista).counters.plus1_plus1, 1);
    let bound = tidebinder_incarnation(&state, first);
    let links = tidebinder_links(&state, ballista);
    assert_eq!(
        links.iter().map(|link| link.0).collect::<Vec<_>>(),
        [bound, tidebinder_incarnation(&state, second)]
    );
    assert!(!tidebinder_offered_to(&state, P1, ballista));

    phase_out_with_gates(&mut state, P1, first);
    let observation = public_view(&state);
    let record = phased_out_record(&observation);
    assert_eq!(record.len(), 1);
    assert_eq!(record[0]["card"]["stable"], battlefield_ref(&state, first));

    let saved = serde_json::to_vec(&state).unwrap();
    let reloaded: GameState = serde_json::from_slice(&saved).unwrap();
    assert_eq!(state, reloaded);
    let reloaded_links = tidebinder_links(&reloaded, ballista);
    let mut games = [state, reloaded];
    tidebinder_in_step(&mut games, |game| {
        assert!(phased_out(game, first));
        assert!(
            !tidebinder_offered_to(game, P1, ballista),
            "the second Tidebinder still binds Ballista"
        );
    });

    tidebinder_in_step(&mut games, |game| {
        to_main_of(game, P0);
        assert!(game.players[0].battlefield.contains(&first));
        assert_eq!(tidebinder_incarnation(game, first), bound);
        assert!(
            !tidebinder_offered_to(game, P1, ballista),
            "the second Tidebinder still binds Ballista"
        );
    });

    tidebinder_in_step(&mut games, |game| {
        tidebinder_bolted(game, P1, second);
        assert_eq!(game.objects.get(first).zone, Zone::Battlefield);
        // Before #1214 the first Tidebinder, back on the battlefield, bound
        // Ballista again here.
        assert!(
            tidebinder_offered_to(game, P1, ballista),
            "the first Tidebinder's duration ended when it phased out"
        );
    });

    tidebinder_in_step(&mut games, |game| {
        tidebinder_ability_of(game, P1, ballista);
        settle(game);
        assert_eq!(
            game.objects.get(ballista).counters.plus1_plus1,
            2,
            "the new activation resolved"
        );
        assert_eq!(
            tidebinder_links(game, ballista),
            links[1..],
            "only the first Tidebinder's link was retired"
        );
    });
    assert_eq!(reloaded_links, links[1..], "the save held no ended link");
}

/// #1214 and #1501: Fire Covenant's caster pays X life on the turn of an
/// opponent whose Bloodletter of Aclazotz would double that loss, but Tishana's
/// Tidebinder has taken the Bloodletter's abilities, so X is all they lose.
/// The Tidebinder then leaves or phases out while Fire Covenant waits, and the
/// Bloodletter has its abilities again. The spell must still resolve, in the
/// live game and in a reloaded one. Who doubles a payment is decided when the
/// life is paid. Nothing compares it with the battlefield later (#1533).
mod bloodletter_payments {
    use super::skipped_untap_steps::{answer_stasis, in_step, upkeep_of, DECLINE, PAY};
    use super::*;
    use mtg_kernel::engine::UnsupportedMechanic;
    use mtg_kernel::eternal_e5a_v1::phasing::{
        EndedSuppressionV1, EndedSuppressionsV1, PhasedOutV1,
    };
    use mtg_kernel::event::CommittedEvent;
    use mtg_kernel::standard_creatures_v1::TidebinderSuppressionV1;
    use std::hash::{Hash, Hasher};

    const SEATS: [PlayerId; 2] = [P0, P1];

    /// `active` has the Bloodletter and the turn; the other player casts
    /// Fire Covenant and, except where a test says so, the Tidebinder.
    struct Board {
        caster: PlayerId,
        letter: ObjectId,
        victim: ObjectId,
        tidebinder: ObjectId,
        covenant: ObjectId,
    }

    /// How a Tidebinder stops binding the Bloodletter.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum End {
        PhasesOut,
        Dies,
        IsBounced,
        IsExiled,
    }

    fn start(active: PlayerId) -> GameState {
        let mut state = game(true);
        if state.active_player != active {
            to_main_of(&mut state, active);
        }
        state
    }

    /// Bloodletter of Aclazotz with Viridian Longbow, which gives it an
    /// ability for the Tidebinder to counter.
    fn put_bloodletter(state: &mut GameState, player: PlayerId) -> ObjectId {
        let letter = put(state, player, "Bloodletter of Aclazotz", Zone::Battlefield);
        let bow = put(state, player, "Viridian Longbow", Zone::Battlefield);
        attach(state, bow, letter);
        letter
    }

    /// `player` activates that ability, aimed at the opponent. Returns it,
    /// waiting on the stack.
    fn shot(state: &mut GameState, player: PlayerId, letter: ObjectId) -> StackItemId {
        run_until(state, priority_for(player));
        act(state, Action::ActivateAbility(letter, 0));
        choose(state, Target::Player(player.opponent()));
        next(state);
        let ability = state.stack.last().expect("the ability waits");
        assert_eq!(ability.source, letter);
        ability.v4.stack_item_id
    }

    fn choose(state: &mut GameState, target: Target) {
        match next(state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&target), "{legal_targets:?}");
                act(state, Action::ChooseTarget(target));
            }
            other => panic!("expected a target, got {other:?}"),
        }
    }

    /// `caster` pays {1}{B}{R} and 1 life for Fire Covenant at `victim` and
    /// loses `loss` life for it. Returns the spell, waiting on the stack.
    fn pay(state: &mut GameState, caster: PlayerId, victim: ObjectId, loss: i32) -> ObjectId {
        let covenant = put(state, caster, "Fire Covenant", Zone::Hand);
        run_until(state, priority_for(caster));
        let life = state.players[caster.index()].life;
        pool(state, caster, &[ManaColor::B, ManaColor::R], 1);
        act(state, Action::CastSpell(covenant));
        choose(state, Target::Object(victim));
        run_until(state, priority_for(caster));
        assert_eq!(state.stack.last().map(|item| item.source), Some(covenant));
        assert_eq!(state.players[caster.index()].life, life - loss);
        covenant
    }

    /// The Bloodletter's ability is countered by a Tidebinder, then Fire
    /// Covenant is paid for: 1 life, not 2.
    fn bind_and_pay(state: &mut GameState, active: PlayerId) -> Board {
        let caster = active.opponent();
        let letter = put_bloodletter(state, active);
        let victim = put(state, active, "Wall of Roots", Zone::Battlefield);
        let ability = shot(state, active, letter);
        let tidebinder = tidebinder_counters(state, caster, ability);
        let covenant = pay(state, caster, victim, 1);
        Board {
            caster,
            letter,
            victim,
            tidebinder,
            covenant,
        }
    }

    fn at_priority(decision: &Decision) -> bool {
        matches!(decision, Decision::CastSpellOrPass { .. })
    }

    /// `player` casts `spell` at `object`, which ends in `zone`. Everything
    /// that waited on the stack before still waits.
    fn aim(
        state: &mut GameState,
        player: PlayerId,
        (spell, colored, colorless): (&str, &[ManaColor], u8),
        object: ObjectId,
        zone: Zone,
    ) {
        let waiting = state.stack.len();
        let card = put(state, player, spell, Zone::Hand);
        run_until(state, priority_for(player));
        pool(state, player, colored, colorless);
        act(state, Action::CastSpell(card));
        choose(state, Target::Object(object));
        run_until(state, |state, decision| {
            at_priority(decision)
                && state.stack.len() == waiting
                && state.objects.get(card).zone != Zone::Stack
        });
        assert_eq!(state.objects.get(object).zone, zone);
    }

    const BOLT: (&str, &[ManaColor], u8) = ("Lightning Bolt", &[ManaColor::R], 0);
    const CHAIN: (&str, &[ManaColor], u8) = ("Chain of Vapor", &[ManaColor::U], 0);
    const SWORDS: (&str, &[ManaColor], u8) = ("Swords to Plowshares", &[ManaColor::W], 0);
    /// With {4} for X, the Bloodletter's mana value.
    const DOMINATE: (&str, &[ManaColor], u8) = ("Dominate", &[ManaColor::U, ManaColor::U], 5);

    /// Up to two lands to untap follow, so the returned creature is already
    /// gone while its controller still has a choice to make.
    const SNAP: (&str, &[ManaColor], u8) = ("Snap", &[ManaColor::U], 1);

    /// `player` ends `tidebinder`'s effect; the stack below is untouched.
    fn end(state: &mut GameState, how: End, player: PlayerId, tidebinder: ObjectId) {
        let waiting = state.stack.len();
        match how {
            End::PhasesOut => {
                phase_out_with_gates(state, player, tidebinder);
            }
            End::Dies => aim(state, player, BOLT, tidebinder, Zone::Graveyard),
            End::IsBounced => aim(state, player, CHAIN, tidebinder, Zone::Hand),
            End::IsExiled => aim(state, player, SWORDS, tidebinder, Zone::Exile),
        }
        assert_eq!(state.stack.len(), waiting);
    }

    /// `player` casts Shallow Grave, which returns `creature` from the top of
    /// their graveyard. Stops as soon as it is back.
    fn returns(state: &mut GameState, player: PlayerId, creature: ObjectId) {
        let grave = put(state, player, "Shallow Grave", Zone::Hand);
        run_until(state, priority_for(player));
        pool(state, player, &[ManaColor::B], 1);
        act(state, Action::CastSpell(grave));
        run_until(state, |state, decision| {
            at_priority(decision) && state.objects.get(creature).zone == Zone::Battlefield
        });
    }

    fn reload(state: &GameState) -> GameState {
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
    }

    /// Whether loading this save stops the game at once.
    fn refused(state: &GameState) -> bool {
        match engine::advance_until_decision(&mut reload(state)) {
            Decision::Halted { mechanic, .. } => {
                assert_eq!(mechanic, UnsupportedMechanic::InvalidEffectContinuation);
                true
            }
            _ => false,
        }
    }

    /// Fire Covenant resolves in this game and in its reloaded copy, and
    /// they stay the same game. Returns the live one.
    fn resolves(state: GameState, board: &Board) -> GameState {
        let reloaded = reload(&state);
        assert_eq!(state, reloaded);
        let mut games = [state, reloaded];
        for game in &mut games {
            run_until(game, |state, decision| {
                at_priority(decision) && state.objects.get(board.covenant).zone == Zone::Graveyard
            });
            assert_eq!(game.objects.get(board.victim).damage, 1);
        }
        let [live, reloaded] = games;
        assert_eq!(live, reloaded);
        assert_eq!(live.state_hash(), reloaded.state_hash());
        live
    }

    /// The position of the latest life payment in the history.
    fn paid_at(state: &GameState) -> usize {
        state
            .engine
            .event_history
            .iter()
            .rposition(|event| matches!(event, CommittedEvent::CastLifeXPaidV1 { .. }))
            .expect("the paid life is recorded")
    }

    /// Rewrites the latest payment, which a Bloodletter doubled, as one it did
    /// not.
    fn leave_bloodletter_out(state: &mut GameState) {
        let paid = paid_at(state);
        for (at, event) in state.engine.event_history.iter_mut().enumerate() {
            match event {
                CommittedEvent::LifeLoss { amount, .. } if at + 1 == paid => {
                    assert_eq!(*amount, 2);
                    *amount = 1;
                }
                CommittedEvent::CastLifeXPaidV1 {
                    loss: Some((_, lost)),
                    bloodletters,
                    ..
                } if at == paid => {
                    assert_eq!((*lost, bloodletters.len()), (2, 1));
                    *lost = 1;
                    bloodletters.clear();
                }
                _ => {}
            }
        }
    }

    fn rows(state: &mut GameState) -> &mut Vec<EndedSuppressionV1> {
        &mut state
            .eternal_v1
            .as_mut()
            .expect("a permanent phased out")
            .e5a
            .ended_suppressions
            .0
    }

    fn links(state: &mut GameState, host: ObjectId) -> &mut Vec<TidebinderSuppressionV1> {
        &mut state
            .objects
            .get_mut(host)
            .v4
            .creature_upgrade
            .get_or_insert_with(Default::default)
            .suppressed_by
    }

    /// The Bloodletters that the latest payment names as doubling it.
    fn doubled_by(state: &GameState) -> &[ObjectLinkV4] {
        match &state.engine.event_history[paid_at(state)] {
            CommittedEvent::CastLifeXPaidV1 { bloodletters, .. } => bloodletters,
            other => panic!("not a life payment: {other:?}"),
        }
    }

    fn history_len(state: &GameState) -> u64 {
        state.engine.event_history.len() as u64
    }

    /// Before the fix the live game halted when Fire Covenant resolved, and
    /// its save when it was loaded.
    fn tidebinder_ends_after_the_payment(how: End) {
        for active in SEATS {
            for player in SEATS {
                let mut state = start(active);
                let board = bind_and_pay(&mut state, active);
                end(&mut state, how, player, board.tidebinder);
                resolves(state, &board);
            }
        }
    }

    #[test]
    fn the_tidebinder_phases_out_after_the_payment() {
        tidebinder_ends_after_the_payment(End::PhasesOut);
    }

    #[test]
    fn the_tidebinder_dies_after_the_payment() {
        tidebinder_ends_after_the_payment(End::Dies);
    }

    #[test]
    fn the_tidebinder_is_bounced_after_the_payment() {
        tidebinder_ends_after_the_payment(End::IsBounced);
    }

    #[test]
    fn the_tidebinder_is_exiled_after_the_payment() {
        tidebinder_ends_after_the_payment(End::IsExiled);
    }

    /// The returned Tidebinder is a new permanent. Its own entry trigger may
    /// be waiting, and that says nothing about the first one's.
    #[test]
    fn the_tidebinder_dies_after_the_payment_and_comes_back() {
        for active in SEATS {
            let mut state = start(active);
            let board = bind_and_pay(&mut state, active);
            end(&mut state, End::Dies, active, board.tidebinder);
            returns(&mut state, board.caster, board.tidebinder);
            assert_eq!(state.stack[0].source, board.covenant);
            resolves(state, &board);
        }
    }

    /// The caster takes control of the Bloodletter with Dominate before or
    /// after the Tidebinder stops binding it.
    #[test]
    fn the_bloodletter_is_stolen_after_the_payment() {
        for active in SEATS {
            for how in [End::PhasesOut, End::Dies] {
                for stolen_first in [true, false] {
                    let mut state = start(active);
                    let board = bind_and_pay(&mut state, active);
                    if !stolen_first {
                        end(&mut state, how, active, board.tidebinder);
                    }
                    aim(
                        &mut state,
                        board.caster,
                        DOMINATE,
                        board.letter,
                        Zone::Battlefield,
                    );
                    assert_eq!(state.objects.get(board.letter).controller, board.caster);
                    if stolen_first {
                        end(&mut state, how, active, board.tidebinder);
                    }
                    resolves(state, &board);
                }
            }
        }
    }

    /// No card attaches a Tidebinder to anything, so the position is built by
    /// hand: a creature that Talon Gates chose after the payment phased out
    /// with the Tidebinder attached to it.
    #[test]
    fn the_tidebinder_phases_out_with_its_host_after_the_payment() {
        for active in SEATS {
            let mut state = start(active);
            let board = bind_and_pay(&mut state, active);
            let bearer = put(
                &mut state,
                board.caster,
                "Hypnotic Specter",
                Zone::Battlefield,
            );
            phase_out_with_gates(&mut state, active, bearer);

            let source = tidebinder_incarnation(&state, board.tidebinder);
            let with = tidebinder_incarnation(&state, bearer);
            let [(_, timestamp)] = tidebinder_links(&state, board.letter)[..] else {
                panic!("one effect binds the Bloodletter");
            };
            state.objects.get_mut(board.letter).v4.creature_upgrade = None;
            state.players[board.caster.index()]
                .battlefield
                .retain(|&object| object != board.tidebinder);
            state.objects.get_mut(board.tidebinder).zone = Zone::Command;
            attach(&mut state, board.tidebinder, bearer);
            let ended = EndedSuppressionV1 {
                source,
                host: tidebinder_incarnation(&state, board.letter),
                timestamp,
                history_len: history_len(&state),
            };
            let e5a = &mut state.eternal_v1.as_mut().unwrap().e5a;
            e5a.phased_out.push(PhasedOutV1 {
                object: source,
                controller: board.caster,
                with: Some(with),
                attached_to: None,
                lifelink: false,
                deathtouch: false,
                base_power: None,
            });
            e5a.ended_suppressions = EndedSuppressionsV1(vec![ended]);
            state.validate_attachment_relations().unwrap();
            assert!(!refused(&state));
            resolves(state, &board);
        }
    }

    /// The record goes when Fire Covenant has resolved, and a save that still
    /// has it then is refused. When the Tidebinder phases in, the Bloodletter
    /// keeps its abilities. So it does in a game that an earlier version saved
    /// while the Tidebinder was phased out, with the effect still recorded on
    /// the Bloodletter.
    #[test]
    fn nothing_is_left_once_the_spell_has_resolved_and_the_tidebinder_is_back() {
        for active in SEATS {
            for saved_by_an_earlier_version in [false, true] {
                let mut state = start(active);
                let board = bind_and_pay(&mut state, active);
                let bound = links(&mut state, board.letter)[0];
                end(&mut state, End::PhasesOut, active, board.tidebinder);
                let [ended] = rows(&mut state)[..] else {
                    panic!("one record");
                };
                assert!(tidebinder_links(&state, board.letter).is_empty());
                let mut state = resolves(state, &board);
                assert!(rows(&mut state).is_empty());
                assert!(!refused(&state));
                let mut late = state.clone();
                rows(&mut late).push(ended);
                assert!(refused(&late), "no spell is left for it to explain");
                if saved_by_an_earlier_version {
                    links(&mut state, board.letter).push(bound);
                }

                let mut state = reload(&state);
                to_main_of(&mut state, board.caster);
                assert_eq!(
                    state.objects.get(board.tidebinder).zone,
                    Zone::Battlefield,
                    "back in its controller's untap step"
                );
                assert!(rows(&mut state).is_empty());
                assert!(tidebinder_links(&state, board.letter).is_empty());
                let saved = serde_json::to_value(&state).unwrap();
                assert!(saved["eternal_v1"]["e5a"]
                    .get("ended_suppressions")
                    .is_none());
                to_main_of(&mut state, active);
                shot(&mut state, active, board.letter);
            }
        }
    }

    /// The Tabernacle at Pendrell Vale's upkeep trigger is another ability of
    /// the Tidebinder. It may wait under Fire Covenant.
    #[test]
    fn another_waiting_ability_of_the_tidebinder_changes_nothing() {
        for active in SEATS {
            for how in [End::PhasesOut, End::Dies] {
                let caster = active.opponent();
                let mut state = start(active);
                let letter = put_bloodletter(&mut state, active);
                let ability = shot(&mut state, active, letter);
                let tidebinder = tidebinder_counters(&mut state, active, ability);
                run_until(&mut state, |state, decision| {
                    at_priority(decision)
                        && state.active_player == caster
                        && state.step == Step::End
                });
                let vale = "The Tabernacle at Pendrell Vale";
                put(&mut state, active, vale, Zone::Battlefield);
                let victim = put(&mut state, caster, "Wall of Roots", Zone::Battlefield);
                run_until(&mut state, |state, decision| {
                    at_priority(decision)
                        && state.active_player == active
                        && state.step == Step::Upkeep
                });
                assert_eq!(state.stack.len(), 2, "one for each of their creatures");
                let covenant = pay(&mut state, caster, victim, 1);
                end(&mut state, how, active, tidebinder);
                assert!(state.stack.iter().any(|item| item.source == tidebinder));
                let board = Board {
                    caster,
                    letter,
                    victim,
                    tidebinder,
                    covenant,
                };
                resolves(state, &board);
            }
        }
    }

    /// Known limit of #1533. A save edited by hand to remove a live
    /// Bloodletter's link and halve both losses is accepted. No save the
    /// engine writes loses the link or the doubling. Today's battlefield
    /// cannot establish which abilities applied when the life was paid.
    #[test]
    fn issue1533_known_limit_a_manually_omitted_bloodletter_and_halved_losses_load() {
        for active in SEATS {
            let caster = active.opponent();
            let mut state = start(active);
            let letter = put_bloodletter(&mut state, active);
            let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
            let covenant = pay(&mut state, caster, victim, 2);
            assert!(!refused(&state));
            leave_bloodletter_out(&mut state);
            assert_eq!(state.objects.get(letter).zone, Zone::Battlefield);
            assert!(!refused(&state), "{active:?}");
            let board = Board {
                caster,
                letter,
                victim,
                // There is none in this game.
                tidebinder: letter,
                covenant,
            };
            resolves(state, &board);
        }
    }

    type Edit = fn(&mut GameState, &Board);

    /// Each edit turns an accepted save into one whose record of the ended
    /// effect can't be true. A save without the record, as an earlier version
    /// wrote it, loads: no payment needs the record any more (#1533).
    #[test]
    fn an_ended_effect_that_does_not_match_exactly_is_refused() {
        let edits: [(&str, Edit); 9] = [
            ("another source", |state, board| {
                rows(state)[0].source = tidebinder_incarnation(state, board.victim)
            }),
            ("a source that does not exist", |state, _| {
                rows(state)[0].source.object = ObjectId(u32::MAX)
            }),
            ("an earlier source", |state, _| {
                rows(state)[0].source.zone_change_count -= 1
            }),
            ("a later source", |state, _| {
                rows(state)[0].source.zone_change_count += 1
            }),
            ("a host that does not exist", |state, _| {
                rows(state)[0].host.object = ObjectId(u32::MAX)
            }),
            ("a later host", |state, _| {
                rows(state)[0].host.zone_change_count += 1
            }),
            ("a timestamp not given yet", |state, _| {
                rows(state)[0].timestamp = state.engine.next_effect_timestamp
            }),
            ("two records", |state, _| {
                let row = rows(state)[0];
                rows(state).push(row);
            }),
            ("an effect that also still lasts", |state, board| {
                let EndedSuppressionV1 {
                    source, timestamp, ..
                } = rows(state)[0];
                links(state, board.letter).push(TidebinderSuppressionV1 { source, timestamp });
            }),
        ];
        for active in SEATS {
            let mut state = start(active);
            let board = bind_and_pay(&mut state, active);
            end(&mut state, End::PhasesOut, active, board.tidebinder);
            assert!(!refused(&state));
            for (what, edit) in edits {
                let mut state = state.clone();
                edit(&mut state, &board);
                assert!(refused(&state), "{what}");
            }
            rows(&mut state).clear();
            assert!(!refused(&state), "no record");
            resolves(state, &board);
        }
    }

    /// The Tidebinder dies before the payment, so the Bloodletter doubles it,
    /// also if the Tidebinder comes back and dies again after the payment.
    #[test]
    fn a_tidebinder_that_left_before_the_payment_does_not_stop_the_doubling() {
        for active in SEATS {
            for comes_back in [false, true] {
                let caster = active.opponent();
                let mut state = start(active);
                let letter = put_bloodletter(&mut state, active);
                let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
                let ability = shot(&mut state, active, letter);
                let tidebinder = tidebinder_counters(&mut state, caster, ability);
                end(&mut state, End::Dies, active, tidebinder);
                if comes_back {
                    returns(&mut state, caster, tidebinder);
                    settle(&mut state);
                }
                let covenant = pay(&mut state, caster, victim, 2);
                if comes_back {
                    end(&mut state, End::Dies, active, tidebinder);
                }
                assert_eq!(tidebinder_links(&state, letter).len(), 1);
                assert!(!refused(&state));
                let board = Board {
                    caster,
                    letter,
                    victim,
                    tidebinder,
                    covenant,
                };
                resolves(state, &board);
            }
        }
    }

    /// The Tidebinder phases out before the payment, while an earlier Fire
    /// Covenant and a Lightning Bolt aimed at the Tidebinder wait. After the
    /// payment Lutri copies the Bolt, and the copy keeps the Tidebinder as its
    /// illegal target. The Bloodletter doubles the second payment.
    #[test]
    fn a_tidebinder_that_phased_out_before_the_payment_does_not_stop_the_doubling() {
        for active in SEATS {
            let mut state = start(active);
            let Board {
                caster,
                letter,
                victim,
                tidebinder,
                ..
            } = bind_and_pay(&mut state, active);
            let bolt = put(&mut state, active, "Lightning Bolt", Zone::Hand);
            run_until(&mut state, priority_for(active));
            pool(&mut state, active, &[ManaColor::R], 0);
            act(&mut state, Action::CastSpell(bolt));
            choose(&mut state, Target::Object(tidebinder));
            next(&mut state);
            end(&mut state, End::PhasesOut, active, tidebinder);
            let covenant = pay(&mut state, caster, victim, 2);
            assert!(!refused(&state));

            let lutri = put(&mut state, active, "Lutri, the Spellchaser", Zone::Hand);
            run_until(&mut state, priority_for(active));
            pool(&mut state, active, &[ManaColor::U, ManaColor::U], 1);
            act(&mut state, Action::CastSpell(lutri));
            // Lutri's trigger has one target, the Bolt, and the first choice
            // for the copy keeps the Bolt's target.
            run_until(&mut state, |state, decision| {
                at_priority(decision) && state.stack.last().is_some_and(|item| item.is_copy)
            });
            let copy = state.stack.last().unwrap();
            assert_eq!(copy.targets, vec![Target::Object(tidebinder)]);
            let copy = copy.v4.stack_item_id;
            let chosen_at = state.engine.event_history.iter().position(|event| {
                matches!(
                    event,
                    CommittedEvent::Targeted { target, targeting_stack_item, .. }
                        if *target == tidebinder && *targeting_stack_item == copy
                )
            });
            assert!(chosen_at.is_some_and(|at| at > paid_at(&state)));
            assert!(!refused(&state));

            assert_eq!(rows(&mut state).len(), 1, "for the earlier Fire Covenant");
            let board = Board {
                caster,
                letter,
                victim,
                tidebinder,
                covenant,
            };
            resolves(state, &board);
        }
    }

    /// Two Bloodletters, each bound by its own Tidebinder, and two Fire
    /// Covenants.
    struct TwoPayments {
        state: GameState,
        /// The second Bloodletter, its Tidebinder and the second Fire Covenant.
        board: Board,
        first: ObjectId,
        first_covenant: ObjectId,
    }

    /// The first Fire Covenant is paid for while both Bloodletters are bound.
    /// The first one's Tidebinder phases out. The second Fire Covenant is paid
    /// for, and only the first Bloodletter doubles that. Then the second one's
    /// Tidebinder phases out too.
    fn two_payments(active: PlayerId) -> TwoPayments {
        let caster = active.opponent();
        let mut state = start(active);
        let first = put_bloodletter(&mut state, active);
        let letter = put_bloodletter(&mut state, active);
        let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
        let ability = shot(&mut state, active, first);
        let early = tidebinder_counters(&mut state, caster, ability);
        let ability = shot(&mut state, active, letter);
        let tidebinder = tidebinder_counters(&mut state, caster, ability);
        let first_covenant = pay(&mut state, caster, victim, 1);
        end(&mut state, End::PhasesOut, active, early);
        let covenant = pay(&mut state, caster, victim, 2);
        end(&mut state, End::PhasesOut, active, tidebinder);
        TwoPayments {
            state,
            board: Board {
                caster,
                letter,
                victim,
                tidebinder,
                covenant,
            },
            first,
            first_covenant,
        }
    }

    /// The two records name different moments, one before the second payment
    /// and one after it. A record from before any payment or from the future is
    /// refused, and so are two in the wrong order.
    #[test]
    fn an_end_recorded_at_an_impossible_time_is_refused() {
        for active in SEATS {
            let TwoPayments {
                mut state,
                board,
                first,
                ..
            } = two_payments(active);
            let paid = paid_at(&state) as u64;
            let [before, after] = rows(&mut state)[..] else {
                panic!("one record for each Tidebinder");
            };
            assert_eq!(
                (before.host.object, after.host.object),
                (first, board.letter)
            );
            assert!(before.history_len <= paid && paid < after.history_len);
            assert!(!refused(&state));
            for wrong in [0, history_len(&state) + 1, u64::MAX] {
                let mut state = state.clone();
                rows(&mut state)[1].history_len = wrong;
                assert!(refused(&state), "{wrong}");
            }
            let mut crossed = state.clone();
            rows(&mut crossed)[0].history_len = after.history_len;
            rows(&mut crossed)[1].history_len = before.history_len;
            assert!(refused(&crossed));
        }
    }

    /// Both records stay while the first Fire Covenant waits, because both
    /// Tidebinders left after it was paid for. They go when it has resolved.
    #[test]
    fn the_records_stay_until_the_last_paid_spell_has_resolved() {
        for active in SEATS {
            let TwoPayments {
                state,
                board,
                first_covenant,
                ..
            } = two_payments(active);
            let mut state = resolves(state, &board);
            assert_eq!(state.objects.get(first_covenant).zone, Zone::Stack);
            assert_eq!(rows(&mut state).len(), 2);
            let mut reloaded = reload(&state);
            for game in [&mut state, &mut reloaded] {
                settle(game);
                assert_eq!(game.objects.get(first_covenant).zone, Zone::Graveyard);
                assert_eq!(game.objects.get(board.victim).damage, 2);
                assert!(rows(game).is_empty());
                assert!(!refused(game));
            }
            assert_eq!(state, reloaded);
        }
    }

    /// `player` counters `spell`, wherever it is on the stack.
    fn counter(state: &mut GameState, player: PlayerId, spell: ObjectId) {
        let counterspell = put(state, player, "Counterspell", Zone::Hand);
        run_until(state, priority_for(player));
        pool(state, player, &[ManaColor::U, ManaColor::U], 0);
        act(state, Action::CastSpell(counterspell));
        choose(state, Target::Object(spell));
        // The first decision after the spell is gone.
        run_until(state, |state, _| {
            state.objects.get(spell).zone != Zone::Stack
        });
        assert_eq!(state.objects.get(spell).zone, Zone::Graveyard);
    }

    /// Countering a paid spell drops the records that no other paid spell can
    /// still need: every one if it was the last, and only the first if the
    /// second Fire Covenant, paid for after that record, still waits.
    #[test]
    fn countering_a_paid_spell_drops_what_only_it_needed() {
        for active in SEATS {
            let mut state = start(active);
            let board = bind_and_pay(&mut state, active);
            end(&mut state, End::PhasesOut, active, board.tidebinder);
            assert_eq!(rows(&mut state).len(), 1);
            counter(&mut state, active, board.covenant);
            assert!(rows(&mut state).is_empty());
            assert!(!refused(&state));
            settle(&mut state);

            let TwoPayments {
                mut state,
                board,
                first_covenant,
                ..
            } = two_payments(active);
            let after = rows(&mut state)[1];
            counter(&mut state, active, first_covenant);
            assert_eq!(*rows(&mut state), [after]);
            let mut state = resolves(state, &board);
            assert!(rows(&mut state).is_empty());
        }
    }

    /// Nothing is recorded for a permanent that is no Bloodletter, or while no
    /// spell with a life payment is on the stack. A save with a record that has
    /// no such spell is refused. One that names another permanent loads, because
    /// a Bloodletter can become something else, and the record changes nothing.
    #[test]
    fn only_a_bloodletter_is_recorded_and_only_while_a_paid_spell_waits() {
        for active in SEATS {
            let caster = active.opponent();
            for paid in [false, true] {
                let mut state = start(active);
                let (host, ability) = if paid {
                    let ballista = put(&mut state, active, "Walking Ballista", Zone::Battlefield);
                    state.objects.get_mut(ballista).counters.plus1_plus1 = 1;
                    let ability = tidebinder_ability_of(&mut state, active, ballista);
                    (ballista, ability)
                } else {
                    let letter = put_bloodletter(&mut state, active);
                    let ability = shot(&mut state, active, letter);
                    (letter, ability)
                };
                let tidebinder = tidebinder_counters(&mut state, caster, ability);
                let [(source, timestamp)] = tidebinder_links(&state, host)[..] else {
                    panic!("one effect");
                };
                if paid {
                    let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
                    pay(&mut state, caster, victim, 1);
                }
                end(&mut state, End::PhasesOut, active, tidebinder);
                assert!(tidebinder_links(&state, host).is_empty());
                assert!(rows(&mut state).is_empty());
                assert!(!refused(&state));

                let ended = EndedSuppressionV1 {
                    source,
                    host: tidebinder_incarnation(&state, host),
                    timestamp,
                    history_len: history_len(&state),
                };
                rows(&mut state).push(ended);
                assert_eq!(refused(&state), !paid);
            }
        }
    }

    /// Shifting Woodland is a copy of Bloodletter of Aclazotz when the
    /// Tidebinder counters one of its abilities and phases out. Its older
    /// activations then make it a Forest, and a Bloodletter again, without
    /// moving it. The game can be saved and loaded each time. (Woodland's own
    /// controller paid for Fire Covenant, on their own turn, before all this.)
    #[test]
    fn a_permanent_that_stops_being_a_bloodletter_keeps_a_loadable_record() {
        for active in SEATS {
            let mut state = start(active);
            let woodland = put(&mut state, active, "Shifting Woodland", Zone::Battlefield);
            // Four card types, for delirium.
            let [letter, forest, ring, _] = [
                "Bloodletter of Aclazotz",
                "Forest",
                "Sol Ring",
                "Lightning Bolt",
            ]
            .map(|name| put(&mut state, active, name, Zone::Graveyard));
            let victim = put(
                &mut state,
                active.opponent(),
                "Wall of Roots",
                Zone::Battlefield,
            );
            let covenant = pay(&mut state, active, victim, 1);
            // The last activation resolves first.
            let [_, _, countered, _] = [letter, forest, ring, letter].map(|card| {
                run_until(&mut state, priority_for(active));
                pool(&mut state, active, &[ManaColor::G, ManaColor::G], 2);
                act(&mut state, Action::ActivateAbility(woodland, 0));
                choose(&mut state, Target::Object(card));
                next(&mut state);
                let ability = state.stack.last().expect("the ability waits");
                assert_eq!(ability.source, woodland);
                ability.v4.stack_item_id
            });
            let becomes = |state: &mut GameState, name: &str| {
                run_until(state, |state, _| {
                    state.objects.get(woodland).card_def == id(name)
                });
            };
            becomes(&mut state, "Bloodletter of Aclazotz");
            let tidebinder = tidebinder_counters(&mut state, active.opponent(), countered);
            assert_eq!(tidebinder_links(&state, woodland).len(), 1);
            end(&mut state, End::PhasesOut, active, tidebinder);
            let [ended] = rows(&mut state)[..] else {
                panic!("one record");
            };
            assert_eq!(ended.host, tidebinder_incarnation(&state, woodland));
            assert!(!refused(&state));

            becomes(&mut state, "Forest");
            assert_eq!(ended.host, tidebinder_incarnation(&state, woodland));
            assert_eq!(rows(&mut state)[..], [ended]);
            // It is no Bloodletter now, and the save must still load.
            assert!(!refused(&state));

            let mut again = state.clone();
            becomes(&mut again, "Bloodletter of Aclazotz");
            assert_eq!(rows(&mut again)[..], [ended]);
            assert!(!refused(&again));

            let board = Board {
                caster: active,
                letter: woodland,
                victim,
                tidebinder,
                covenant,
            };
            for state in [state, again] {
                let mut state = resolves(state, &board);
                assert!(rows(&mut state).is_empty());
                assert!(!refused(&state));
            }
        }
    }

    /// The Bloodletter leaves while Fire Covenant waits. Its record is gone at
    /// the very next decision, which for Snap is a choice in the middle of
    /// Snap's resolution, and that save loads. (Here the Bloodletter's own
    /// controller paid, on their own turn.)
    #[test]
    fn the_record_is_gone_at_the_first_decision_after_the_bloodletter_leaves() {
        for active in SEATS {
            for ((spell, colored, colorless), zone) in [(SNAP, Zone::Hand), (SWORDS, Zone::Exile)] {
                let mut state = start(active);
                let letter = put_bloodletter(&mut state, active);
                let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
                let island = put(&mut state, active, "Island", Zone::Battlefield);
                state.objects.get_mut(island).tapped = true;
                let ability = shot(&mut state, active, letter);
                let tidebinder = tidebinder_counters(&mut state, active.opponent(), ability);
                let covenant = pay(&mut state, active, victim, 1);
                end(&mut state, End::PhasesOut, active, tidebinder);
                let [ended] = rows(&mut state)[..] else {
                    panic!("one record");
                };
                assert_eq!(ended.host, tidebinder_incarnation(&state, letter));
                assert!(!refused(&state));

                let card = put(&mut state, active, spell, Zone::Hand);
                run_until(&mut state, priority_for(active));
                pool(&mut state, active, colored, colorless);
                act(&mut state, Action::CastSpell(card));
                choose(&mut state, Target::Object(letter));
                let decision = run_until(&mut state, |state, _| {
                    state.objects.get(letter).zone != Zone::Battlefield
                });
                assert_eq!(state.objects.get(letter).zone, zone);
                assert_eq!(
                    matches!(decision, Decision::ChooseEffectTargets { .. }),
                    zone == Zone::Hand,
                    "{decision:?}"
                );
                assert!(rows(&mut state).is_empty());
                assert!(!refused(&state));
                let mut kept = state.clone();
                rows(&mut kept).push(ended);
                assert!(refused(&kept), "the Bloodletter has left");

                let board = Board {
                    caster: active,
                    letter,
                    victim,
                    tidebinder,
                    covenant,
                };
                resolves(state, &board);
            }
        }
    }

    /// Vicious Rivalry destroys two cards of one player, who orders them in
    /// the graveyard while it is still resolving. It has left the list of
    /// waiting spells by then, but it is not done, so the record stays, and
    /// that save loads. The record goes when Vicious Rivalry is done.
    #[test]
    fn the_record_stays_while_the_paid_spell_waits_for_a_choice() {
        for active in SEATS {
            let library = vec![id("Island"); 30];
            let mut state = GameState::new_from_libraries_with_graveyard_order_v1(
                &library,
                &library,
                |id| CARD_DEFS[id as usize].object_name.into(),
                0x5048_4153_4533,
                active,
            );
            state.step = Step::Main1;
            let letter = put_bloodletter(&mut state, active);
            put(&mut state, active, "Llanowar Elves", Zone::Battlefield);
            let ability = shot(&mut state, active, letter);
            let tidebinder = tidebinder_counters(&mut state, active.opponent(), ability);

            let rivalry = put(&mut state, active, "Vicious Rivalry", Zone::Hand);
            run_until(&mut state, priority_for(active));
            let life = state.players[active.index()].life;
            pool(&mut state, active, &[ManaColor::B, ManaColor::G], 2);
            act(&mut state, Action::CastSpell(rivalry));
            let announced = next(&mut state);
            assert!(
                matches!(announced, Decision::ChooseEffectOption { .. }),
                "{announced:?}"
            );
            act(&mut state, Action::ChooseEffectOption(1));
            run_until(&mut state, priority_for(active));
            assert_eq!(state.stack.last().map(|item| item.source), Some(rivalry));
            assert_eq!(state.players[active.index()].life, life - 1);
            end(&mut state, End::PhasesOut, active, tidebinder);
            assert_eq!(rows(&mut state).len(), 1);

            // Viridian Longbow and Llanowar Elves are the two cards.
            let order = run_until(&mut state, |_, decision| {
                matches!(decision, Decision::ChooseEffectTargets { .. })
            });
            let Decision::ChooseEffectTargets { legal_targets, .. } = order else {
                unreachable!()
            };
            assert_eq!(legal_targets.len(), 2);
            assert!(state.stack.is_empty());
            assert_eq!(state.objects.get(rivalry).zone, Zone::Stack);
            assert_eq!(rows(&mut state).len(), 1);
            assert!(!refused(&state));

            let mut reloaded = reload(&state);
            assert_eq!(state, reloaded);
            for game in [&mut state, &mut reloaded] {
                settle(game);
                assert_eq!(game.objects.get(rivalry).zone, Zone::Graveyard);
                assert_eq!(game.objects.get(letter).zone, Zone::Battlefield);
                assert!(rows(game).is_empty());
                assert!(!refused(game));
            }
            assert_eq!(state, reloaded);
        }
    }

    /// Two Bloodletters: the first has its abilities back when the life is
    /// paid and doubles it, the second is bound until after the payment. The
    /// payment names only the first.
    #[test]
    fn only_the_bloodletter_with_its_abilities_doubles_the_payment() {
        for active in SEATS {
            for how in [End::PhasesOut, End::Dies] {
                let caster = active.opponent();
                let mut state = start(active);
                let doubled = put_bloodletter(&mut state, active);
                let bound = put_bloodletter(&mut state, active);
                let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
                let ability = shot(&mut state, active, doubled);
                let first = tidebinder_counters(&mut state, caster, ability);
                end(&mut state, how, active, first);
                let ability = shot(&mut state, active, bound);
                let tidebinder = tidebinder_counters(&mut state, caster, ability);
                let covenant = pay(&mut state, caster, victim, 2);
                end(&mut state, how, active, tidebinder);
                assert!(!refused(&state));

                assert_eq!(
                    doubled_by(&state),
                    [tidebinder_incarnation(&state, doubled)]
                );
                let board = Board {
                    caster,
                    letter: bound,
                    victim,
                    tidebinder,
                    covenant,
                };
                resolves(state, &board);
            }
        }
    }

    /// Fire Covenant is cast while the Tidebinder's entry trigger waits, so
    /// the Bloodletter still doubles the payment.
    #[test]
    fn a_tidebinder_whose_trigger_still_waits_does_not_stop_the_doubling() {
        for active in SEATS {
            for how in [End::PhasesOut, End::Dies] {
                let caster = active.opponent();
                let mut state = start(active);
                let letter = put_bloodletter(&mut state, active);
                let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
                let ability = shot(&mut state, active, letter);
                let tidebinder = put(&mut state, caster, "Tishana's Tidebinder", Zone::Hand);
                run_until(&mut state, priority_for(caster));
                pool(&mut state, caster, &[ManaColor::U], 2);
                act(&mut state, Action::CastSpell(tidebinder));
                run_until(&mut state, |_, decision| {
                    matches!(decision, Decision::ChooseTargets { .. })
                });
                choose(&mut state, Target::StackItem(ability));
                let covenant = pay(&mut state, caster, victim, 2);
                end(&mut state, how, active, tidebinder);
                assert!(tidebinder_waits(&state, ability));
                assert!(!refused(&state));
                let board = Board {
                    caster,
                    letter,
                    victim,
                    tidebinder,
                    covenant,
                };
                resolves(state, &board);
            }
        }
    }

    #[derive(Default)]
    struct Bytes(Vec<u8>);

    impl Hasher for Bytes {
        fn finish(&self) -> u64 {
            0
        }
        fn write(&mut self, bytes: &[u8]) {
            self.0.extend_from_slice(bytes);
        }
    }

    /// Without an ended effect the save and the state hash are what they were
    /// before the record existed. With one, both hold it.
    #[test]
    fn the_record_is_saved_and_hashed_only_when_there_is_one() {
        let mut bytes = Bytes::default();
        EndedSuppressionsV1::default().hash(&mut bytes);
        assert!(bytes.0.is_empty());

        let mut state = start(P0);
        let board = bind_and_pay(&mut state, P0);
        end(&mut state, End::PhasesOut, P0, board.tidebinder);
        let mut saved = serde_json::to_value(&state).unwrap();
        let ended = &saved["eternal_v1"]["e5a"]["ended_suppressions"];
        assert_eq!(ended.as_array().map(Vec::len), Some(1));
        let mut without = state.clone();
        rows(&mut without).clear();
        assert_ne!(without.state_hash(), state.state_hash());
        let bare = serde_json::to_value(&without).unwrap();
        assert!(bare["eternal_v1"]["e5a"]
            .get("ended_suppressions")
            .is_none());

        saved["eternal_v1"]["e5a"]["ended_suppressions"][0]["extra"] = json!(1);
        let saved = serde_json::to_vec(&saved).unwrap();
        assert!(serde_json::from_slice::<GameState>(&saved).is_err());
    }

    /// #1214 with Stasis (#1503): the Tidebinder's effect and its record are
    /// gone before its controller's next two untap steps, both skipped, and it
    /// stays phased out through them. In the untap step after Stasis is gone
    /// it phases in, and the Bloodletter keeps its abilities. So it does in a
    /// game that an earlier version saved with the effect still recorded.
    #[test]
    fn the_tidebinder_stays_out_while_stasis_skips_untap_steps() {
        for active in SEATS {
            for saved_by_an_earlier_version in [false, true] {
                let mut state = start(active);
                let stasis = put(&mut state, active, "Stasis", Zone::Battlefield);
                let board = bind_and_pay(&mut state, active);
                let bound = links(&mut state, board.letter)[0];
                let incarnation = tidebinder_incarnation(&state, board.tidebinder);
                end(&mut state, End::PhasesOut, active, board.tidebinder);
                assert_eq!(rows(&mut state).len(), 1);
                let mut state = resolves(state, &board);
                assert!(rows(&mut state).is_empty());
                if saved_by_an_earlier_version {
                    links(&mut state, board.letter).push(bound);
                }

                for answer in [PAY, DECLINE] {
                    in_step(&mut state, |game| {
                        run_until(game, upkeep_of(board.caster));
                        // Without the fix the Tidebinder is back here.
                        assert!(phased_out(game, board.tidebinder), "{active:?}");
                        assert!(rows(game).is_empty());
                    });
                    put(&mut state, active, "Island", Zone::Battlefield);
                    in_step(&mut state, |game| {
                        answer_stasis(game, active, answer);
                        assert!(phased_out(game, board.tidebinder));
                    });
                }
                assert_eq!(state.objects.get(stasis).zone, Zone::Graveyard);
                assert_eq!(
                    tidebinder_links(&state, board.letter).is_empty(),
                    !saved_by_an_earlier_version,
                    "a skipped untap step changes no effect"
                );

                in_step(&mut state, |game| {
                    run_until(game, upkeep_of(board.caster));
                    assert_eq!(game.objects.get(board.tidebinder).zone, Zone::Battlefield);
                    assert_eq!(tidebinder_incarnation(game, board.tidebinder), incarnation);
                    assert!(rows(game).is_empty());
                    assert!(tidebinder_links(game, board.letter).is_empty());
                });
                // The Bloodletter untaps in its own controller's step, and the
                // 1 damage it deals then costs their opponent 2 life.
                to_main_of(&mut state, active);
                in_step(&mut state, |game| {
                    let life = game.players[board.caster.index()].life;
                    shot(game, active, board.letter);
                    settle(game);
                    assert_eq!(game.players[board.caster.index()].life, life - 2);
                });
            }
        }
    }

    /// `player` casts Dress Down ("Creatures lose all abilities"). It enters
    /// and its controller draws. The stack below is untouched.
    fn casts_dress_down(state: &mut GameState, player: PlayerId) -> ObjectId {
        let waiting = state.stack.len();
        let dress = put(state, player, "Dress Down", Zone::Hand);
        run_until(state, priority_for(player));
        pool(state, player, &[ManaColor::U], 1);
        act(state, Action::CastSpell(dress));
        run_until(state, |state, decision| {
            at_priority(decision)
                && state.objects.get(dress).zone == Zone::Battlefield
                && state.stack.len() == waiting
        });
        dress
    }

    /// `player`'s Liquimetal Coating makes `permanent` an artifact until end of
    /// turn.
    fn coats(state: &mut GameState, player: PlayerId, coating: ObjectId, permanent: ObjectId) {
        run_until(state, priority_for(player));
        act(state, Action::ActivateAbility(coating, 0));
        choose(state, Target::Object(permanent));
        settle(state);
    }

    /// `player` casts Vision Charm: "Target artifact phases out." The stack
    /// below is untouched.
    fn charms_out(state: &mut GameState, player: PlayerId, artifact: ObjectId) {
        let waiting = state.stack.len();
        let charm = put(state, player, "Vision Charm", Zone::Hand);
        run_until(state, priority_for(player));
        pool(state, player, &[ManaColor::U], 0);
        act(state, Action::CastSpell(charm));
        match next(state) {
            Decision::ChooseSpellMode { legal_modes, .. } => {
                assert!(legal_modes.contains(&2), "{legal_modes:?}");
                act(state, Action::ChooseSpellMode(2));
            }
            other => panic!("expected Vision Charm's modes, got {other:?}"),
        }
        choose(state, Target::Object(artifact));
        run_until(state, |state, decision| {
            at_priority(decision) && state.stack.len() == waiting
        });
        assert!(phased_out(state, artifact));
    }

    /// Whether this game, played on without a reload, stops before `covenant`
    /// has resolved.
    fn stops(state: &GameState, covenant: ObjectId) -> bool {
        let mut state = state.clone();
        for _ in 0..40 {
            let decision = match engine::advance_until_decision(&mut state) {
                Decision::Halted { mechanic, .. } => {
                    assert_eq!(mechanic, UnsupportedMechanic::InvalidEffectContinuation);
                    return true;
                }
                decision => decision,
            };
            if state.objects.get(covenant).zone == Zone::Graveyard {
                return false;
            }
            act(&mut state, routine(decision));
        }
        panic!("Fire Covenant never resolved");
    }

    /// On their own turn `player` exiles `model`, an opponent's creature, with
    /// Assimilation Aegis and equips `host`, which becomes a copy of it.
    fn aegis_makes_a_copy(
        state: &mut GameState,
        player: PlayerId,
        model: ObjectId,
        host: ObjectId,
    ) {
        let aegis = put(state, player, "Assimilation Aegis", Zone::Hand);
        run_until(state, priority_for(player));
        pool(state, player, &[ManaColor::W, ManaColor::U], 1);
        act(state, Action::CastSpell(aegis));
        run_until(state, |_, decision| {
            matches!(decision, Decision::ChooseTargets { .. })
        });
        choose(state, Target::Object(model));
        settle(state);
        assert_eq!(state.objects.get(model).zone, Zone::Exile);
        run_until(state, priority_for(player));
        pool(state, player, &[ManaColor::W, ManaColor::W], 0);
        act(state, Action::ActivateAbility(aegis, 0));
        choose(state, Target::Object(host));
        settle(state);
        assert_eq!(
            state.objects.get(host).card_def,
            state.objects.get(model).card_def
        );
    }

    /// `player` makes Shifting Woodland a copy of `card` in their graveyard.
    /// What waited on the stack before still waits.
    fn woodland_becomes(
        state: &mut GameState,
        player: PlayerId,
        woodland: ObjectId,
        card: ObjectId,
    ) {
        let waiting = state.stack.len();
        run_until(state, priority_for(player));
        pool(state, player, &[ManaColor::G, ManaColor::G], 2);
        act(state, Action::ActivateAbility(woodland, 0));
        choose(state, Target::Object(card));
        run_until(state, |state, decision| {
            at_priority(decision) && state.stack.len() == waiting
        });
        assert_eq!(
            state.objects.get(woodland).card_def,
            state.objects.get(card).card_def
        );
    }

    /// `player`'s Shifting Woodland, and in their graveyard a Bloodletter and
    /// three cards of other types, for delirium.
    fn put_woodland(state: &mut GameState, player: PlayerId) -> (ObjectId, ObjectId) {
        let woodland = put(state, player, "Shifting Woodland", Zone::Battlefield);
        let letter = put(state, player, "Bloodletter of Aclazotz", Zone::Graveyard);
        for name in ["Forest", "Sol Ring", "Lightning Bolt"] {
            put(state, player, name, Zone::Graveyard);
        }
        (woodland, letter)
    }

    /// `active`'s first main phase. On the turn before, `caster` played
    /// Shelldock Isle and hid Fire Covenant with it. The Isle is untapped by
    /// hand, and enough cards leave `caster`'s library by hand for its ability
    /// to work.
    fn covenant_under_shelldock_isle(caster: PlayerId) -> (GameState, ObjectId, ObjectId) {
        let mut state = start(caster);
        let covenant = put(&mut state, caster, "Fire Covenant", Zone::Library);
        let isle = put(&mut state, caster, "Shelldock Isle", Zone::Hand);
        run_until(&mut state, priority_for(caster));
        act(&mut state, Action::PlayLand(isle));
        let decision = run_until(&mut state, |_, decision| {
            matches!(decision, Decision::ChooseEffectTargets { .. })
        });
        let Decision::ChooseEffectTargets { legal_targets, .. } = decision else {
            unreachable!()
        };
        assert!(legal_targets.contains(&Target::Object(covenant)));
        act(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(covenant)),
        );
        settle(&mut state);
        assert_eq!(state.objects.get(covenant).zone, Zone::Exile);
        to_main_of(&mut state, caster.opponent());
        while state.players[caster.index()].library.len() > 20 {
            let card = state.players[caster.index()]
                .library
                .pop()
                .expect("a library card");
            state.objects.get_mut(card).zone = Zone::Graveyard;
            state.players[caster.index()].graveyard.push(card);
        }
        state.objects.get_mut(isle).tapped = false;
        (state, isle, covenant)
    }

    /// `caster` activates Shelldock Isle. Stops while its ability resolves, at
    /// the choice whether to play the hidden card.
    fn activate_shelldock_isle(state: &mut GameState, caster: PlayerId, isle: ObjectId) {
        run_until(state, priority_for(caster));
        pool(state, caster, &[ManaColor::U], 0);
        act(state, Action::ActivateAbility(isle, 0));
        let decision = run_until(state, |_, decision| {
            matches!(decision, Decision::ChooseEffectBoolean { .. })
        });
        assert!(matches!(
            decision,
            Decision::ChooseEffectBoolean { player, source, .. }
                if player == caster && source == isle
        ));
    }

    /// #1533, position 1. Dress Down enters while the Tidebinder still binds
    /// the Bloodletter, and then the Tidebinder goes. Only Dress Down removes
    /// the Bloodletter's abilities now, but the life was paid before it.
    #[test]
    fn issue1533_dress_down_enters_before_the_tidebinder_goes() {
        for active in SEATS {
            for player in SEATS {
                for how in [End::PhasesOut, End::Dies] {
                    let mut state = start(active);
                    let board = bind_and_pay(&mut state, active);
                    casts_dress_down(&mut state, player);
                    assert!(!refused(&state));
                    end(&mut state, how, active, board.tidebinder);
                    // Without the fix this save is refused, and so is the
                    // payment when Fire Covenant resolves.
                    assert!(!refused(&state), "{active:?} {player:?} {how:?}");
                    resolves(state, &board);
                }
            }
        }
    }

    /// #1533, position 2. Shallow Grave returns the Tidebinder, which binds
    /// the Bloodletter. Only then does Shelldock Isle cast Fire Covenant.
    #[test]
    fn issue1533_one_effect_returns_the_tidebinder_and_another_casts_the_spell() {
        for active in SEATS {
            for how in [End::PhasesOut, End::Dies] {
                let caster = active.opponent();
                let (mut state, isle, covenant) = covenant_under_shelldock_isle(caster);
                let letter = put_bloodletter(&mut state, active);
                let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
                let tidebinder = put(&mut state, caster, "Tishana's Tidebinder", Zone::Graveyard);
                let ability = shot(&mut state, active, letter);
                let grave = put(&mut state, caster, "Shallow Grave", Zone::Hand);
                run_until(&mut state, priority_for(caster));
                pool(&mut state, caster, &[ManaColor::B], 1);
                act(&mut state, Action::CastSpell(grave));
                run_until(&mut state, |_, decision| {
                    matches!(decision, Decision::ChooseTargets { .. })
                });
                choose(&mut state, Target::StackItem(ability));
                settle(&mut state);
                assert_eq!(tidebinder_links(&state, letter).len(), 1);

                activate_shelldock_isle(&mut state, caster, isle);
                let life = state.players[caster.index()].life;
                act(&mut state, Action::ChooseEffectBoolean(true));
                choose(&mut state, Target::Object(victim));
                run_until(&mut state, |_, decision| at_priority(decision));
                assert_eq!(state.stack.last().map(|item| item.source), Some(covenant));
                assert_eq!(state.players[caster.index()].life, life - 1);
                assert!(!refused(&state));

                end(&mut state, how, active, tidebinder);
                // Without the fix this save is refused.
                assert!(!refused(&state), "{active:?} {how:?}");
                let board = Board {
                    caster,
                    letter,
                    victim,
                    tidebinder,
                    covenant,
                };
                resolves(state, &board);
            }
        }
    }

    /// The other side of position 2. The Tidebinder enters while Shelldock
    /// Isle's ability resolves, moved there by hand, and the same resolution
    /// casts Fire Covenant. The Tidebinder's trigger can resolve only after
    /// the payment, so the Bloodletter doubles it.
    #[test]
    fn issue1533_a_tidebinder_that_entered_as_the_spell_was_cast_does_not_stop_the_doubling() {
        for active in SEATS {
            for how in [End::PhasesOut, End::Dies] {
                let caster = active.opponent();
                let (mut state, isle, covenant) = covenant_under_shelldock_isle(caster);
                let letter = put_bloodletter(&mut state, active);
                let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
                let tidebinder = put(&mut state, caster, "Tishana's Tidebinder", Zone::Graveyard);
                let ability = shot(&mut state, active, letter);
                activate_shelldock_isle(&mut state, caster, isle);
                propose_and_commit(
                    &mut state,
                    ProposedEvent::zone_change(tidebinder, Zone::Battlefield),
                );
                let life = state.players[caster.index()].life;
                act(&mut state, Action::ChooseEffectBoolean(true));
                choose(&mut state, Target::Object(victim));
                run_until(&mut state, |_, decision| {
                    matches!(
                        decision,
                        Decision::ChooseTargets { spell, .. } if *spell == tidebinder
                    )
                });
                assert_eq!(state.players[caster.index()].life, life - 2);
                choose(&mut state, Target::StackItem(ability));
                run_until(&mut state, |state, decision| {
                    at_priority(decision) && !tidebinder_waits(state, ability)
                });
                assert_eq!(state.objects.get(covenant).zone, Zone::Stack);
                assert_eq!(tidebinder_links(&state, letter).len(), 1);
                end(&mut state, how, active, tidebinder);
                assert!(!refused(&state));
                let board = Board {
                    caster,
                    letter,
                    victim,
                    tidebinder,
                    covenant,
                };
                resolves(state, &board);
            }
        }
    }

    /// The Tidebinder enters, and binds the Bloodletter, while the paid spell
    /// already waits. The Bloodletter had doubled the payment by then.
    #[test]
    fn issue1533_a_tidebinder_that_came_after_the_payment_changes_nothing() {
        for active in SEATS {
            for how in [End::PhasesOut, End::Dies] {
                let caster = active.opponent();
                let mut state = start(active);
                let letter = put_bloodletter(&mut state, active);
                let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
                let covenant = pay(&mut state, caster, victim, 2);
                let ability = shot(&mut state, active, letter);
                let tidebinder = tidebinder_counters(&mut state, caster, ability);
                assert_eq!(tidebinder_links(&state, letter).len(), 1);
                end(&mut state, how, active, tidebinder);
                assert!(!refused(&state));
                let board = Board {
                    caster,
                    letter,
                    victim,
                    tidebinder,
                    covenant,
                };
                resolves(state, &board);
            }
        }
    }

    /// #1533, position 3. Assimilation Aegis has made the Tidebinder a copy of
    /// Llanowar Elves before the payment. It still binds the Bloodletter, and
    /// it is an Elf when it dies. (When it phases out, the Aegis goes with it
    /// and the copy ends, so that part already worked.)
    #[test]
    fn issue1533_the_tidebinder_was_a_copy_of_another_creature_when_it_left() {
        for active in SEATS {
            for how in [End::Dies, End::PhasesOut] {
                let caster = active.opponent();
                let mut state = start(active);
                let letter = put_bloodletter(&mut state, active);
                let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
                let elves = put(&mut state, caster, "Llanowar Elves", Zone::Battlefield);
                let ability = shot(&mut state, active, letter);
                let tidebinder = tidebinder_counters(&mut state, active, ability);
                settle(&mut state);
                aegis_makes_a_copy(&mut state, active, elves, tidebinder);
                assert_eq!(tidebinder_links(&state, letter).len(), 1);
                let covenant = pay(&mut state, caster, victim, 1);
                assert!(!refused(&state));
                end(&mut state, how, active, tidebinder);
                // Without the fix this save is refused if it died.
                assert!(!refused(&state), "{active:?} {how:?}");
                let board = Board {
                    caster,
                    letter,
                    victim,
                    tidebinder,
                    covenant,
                };
                resolves(state, &board);
            }
        }
    }

    /// #1533, position 4. No Tidebinder is needed: Shifting Woodland becomes a
    /// Bloodletter only after the life was paid.
    #[test]
    fn issue1533_a_woodland_becomes_a_bloodletter_after_the_payment() {
        for active in SEATS {
            let caster = active.opponent();
            let mut state = start(active);
            let (woodland, letter) = put_woodland(&mut state, active);
            let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
            let covenant = pay(&mut state, caster, victim, 1);
            assert!(!refused(&state));
            woodland_becomes(&mut state, active, woodland, letter);
            // Without the fix this save is refused.
            assert!(!refused(&state), "{active:?}");
            let board = Board {
                caster,
                letter: woodland,
                victim,
                // There is none in this game.
                tidebinder: woodland,
                covenant,
            };
            resolves(state, &board);
        }
    }

    /// The reverse of position 4: a Woodland that already was a Bloodletter
    /// when the life was paid doubles it.
    #[test]
    fn issue1533_a_woodland_that_was_a_bloodletter_doubles_the_payment() {
        for active in SEATS {
            let caster = active.opponent();
            let mut state = start(active);
            let (woodland, letter) = put_woodland(&mut state, active);
            let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
            woodland_becomes(&mut state, active, woodland, letter);
            let covenant = pay(&mut state, caster, victim, 2);
            assert!(!refused(&state));
            assert_eq!(
                doubled_by(&state),
                [tidebinder_incarnation(&state, woodland)]
            );
            let board = Board {
                caster,
                letter: woodland,
                victim,
                // There is none in this game.
                tidebinder: woodland,
                covenant,
            };
            resolves(state, &board);
        }
    }

    /// #1533, position 5. The Bloodletter doubled the payment and phases out
    /// while the spell waits. The payment stays right.
    #[test]
    fn issue1533_a_bloodletter_phases_out_after_doubling_the_payment() {
        for active in SEATS {
            for player in SEATS {
                let caster = active.opponent();
                let mut state = start(active);
                let letter = put_bloodletter(&mut state, active);
                let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
                let covenant = pay(&mut state, caster, victim, 2);
                assert!(!refused(&state));
                phase_out_with_gates(&mut state, player, letter);
                // Without the fix this save is refused.
                assert!(!refused(&state), "{active:?} {player:?}");
                let board = Board {
                    caster,
                    letter,
                    victim,
                    // There is none in this game.
                    tidebinder: letter,
                    covenant,
                };
                resolves(state, &board);
            }
        }
    }

    /// Position 5 with a second Bloodletter, which a Tidebinder bound until
    /// after the payment. The payment names the one that doubled it.
    #[test]
    fn issue1533_one_of_two_bloodletters_phases_out_after_doubling_the_payment() {
        for active in SEATS {
            for how in [End::PhasesOut, End::Dies] {
                let caster = active.opponent();
                let mut state = start(active);
                let doubled = put_bloodletter(&mut state, active);
                let bound = put_bloodletter(&mut state, active);
                let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
                let ability = shot(&mut state, active, bound);
                let tidebinder = tidebinder_counters(&mut state, caster, ability);
                let covenant = pay(&mut state, caster, victim, 2);
                end(&mut state, how, active, tidebinder);
                assert!(!refused(&state));
                phase_out_with_gates(&mut state, active, doubled);
                // Without the fix this save is refused.
                assert!(!refused(&state), "{active:?} {how:?}");
                assert_eq!(
                    doubled_by(&state),
                    [tidebinder_incarnation(&state, doubled)]
                );
                let board = Board {
                    caster,
                    letter: bound,
                    victim,
                    tidebinder,
                    covenant,
                };
                resolves(state, &board);
            }
        }
    }

    /// A Bloodletter that had phased out before the life was paid does not
    /// double it.
    #[test]
    fn issue1533_a_bloodletter_that_phased_out_before_the_payment_does_not_double_it() {
        for active in SEATS {
            let caster = active.opponent();
            let mut state = start(active);
            let letter = put_bloodletter(&mut state, active);
            let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
            phase_out_with_gates(&mut state, active, letter);
            settle(&mut state);
            let covenant = pay(&mut state, caster, victim, 1);
            assert!(!refused(&state));
            assert!(doubled_by(&state).is_empty());
            let board = Board {
                caster,
                letter,
                victim,
                // There is none in this game.
                tidebinder: letter,
                covenant,
            };
            resolves(state, &board);
        }
    }

    /// A creature that is a Bloodletter only because Assimilation Aegis makes
    /// it one is bound during the payment. No record is made for it when the
    /// Tidebinder phases out, and none is needed.
    #[test]
    fn issue1533_a_bloodletter_through_assimilation_aegis_is_bound_during_the_payment() {
        for active in SEATS {
            for how in [End::PhasesOut, End::Dies] {
                let caster = active.opponent();
                let mut state = start(active);
                let host = put(&mut state, active, "Llanowar Elves", Zone::Battlefield);
                let bow = put(&mut state, active, "Viridian Longbow", Zone::Battlefield);
                attach(&mut state, bow, host);
                let model = put(
                    &mut state,
                    caster,
                    "Bloodletter of Aclazotz",
                    Zone::Battlefield,
                );
                let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
                aegis_makes_a_copy(&mut state, active, model, host);
                let ability = shot(&mut state, active, host);
                let tidebinder = tidebinder_counters(&mut state, caster, ability);
                let covenant = pay(&mut state, caster, victim, 1);
                assert!(!refused(&state));
                end(&mut state, how, active, tidebinder);
                // Without the fix this save is refused if it phased out.
                assert!(!refused(&state), "{active:?} {how:?}");
                let board = Board {
                    caster,
                    letter: host,
                    victim,
                    tidebinder,
                    covenant,
                };
                resolves(state, &board);
            }
        }
    }

    /// #1533, Dress Down phases out. It is on the battlefield while the life
    /// is paid, so the Bloodletter doubles nothing. Vision Charm phases it out
    /// while Fire Covenant waits. The Bloodletter has its ability again, but
    /// the payment stays right.
    #[test]
    fn issue1533_dress_down_phases_out_after_the_payment() {
        for active in SEATS {
            let caster = active.opponent();
            let mut state = start(active);
            let letter = put(
                &mut state,
                active,
                "Bloodletter of Aclazotz",
                Zone::Battlefield,
            );
            let coating = put(&mut state, active, "Liquimetal Coating", Zone::Battlefield);
            let dress = casts_dress_down(&mut state, active);
            coats(&mut state, active, coating, dress);
            let covenant = pay(&mut state, caster, letter, 1);
            assert!(!refused(&state));
            charms_out(&mut state, active, dress);
            // Without the fix the save is refused, and the game itself stops
            // when Fire Covenant resolves: (true, true).
            assert_eq!(
                (refused(&state), stops(&state, covenant)),
                (false, false),
                "{active:?}"
            );
            let board = Board {
                caster,
                letter,
                victim: letter,
                // There is none in this game.
                tidebinder: letter,
                covenant,
            };
            resolves(state, &board);
        }
    }

    /// #1533, comment of December 22: `caster` stole the Bloodletter before the
    /// payment, so nothing doubled it. `active` takes it back with Dominate
    /// while Fire Covenant waits.
    #[test]
    fn issue1533_the_bloodletter_is_taken_back_after_the_payment() {
        for active in SEATS {
            let caster = active.opponent();
            let mut state = start(active);
            let letter = put_bloodletter(&mut state, active);
            let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
            aim(&mut state, caster, DOMINATE, letter, Zone::Battlefield);
            assert_eq!(state.objects.get(letter).controller, caster);
            let covenant = pay(&mut state, caster, victim, 1);
            aim(&mut state, active, DOMINATE, letter, Zone::Battlefield);
            assert_eq!(state.objects.get(letter).controller, active);
            assert!(!refused(&state), "{active:?}");
            let board = Board {
                caster,
                letter,
                victim,
                // There is none in this game.
                tidebinder: letter,
                covenant,
            };
            resolves(state, &board);
        }
    }

    /// #1533, comment of December 22: the Tidebinder phases out after the
    /// payment, and then Snap returns the Bloodletter to its owner's hand. The
    /// record of the Tidebinder goes with the Bloodletter.
    #[test]
    fn issue1533_the_bloodletter_leaves_after_the_tidebinder_phased_out() {
        for active in SEATS {
            for player in SEATS {
                let mut state = start(active);
                let board = bind_and_pay(&mut state, active);
                end(&mut state, End::PhasesOut, active, board.tidebinder);
                aim(&mut state, player, SNAP, board.letter, Zone::Hand);
                assert!(rows(&mut state).is_empty());
                // Without the fix this save is refused.
                assert!(!refused(&state), "{active:?} {player:?}");
                resolves(state, &board);
            }
        }
    }

    /// What the latest payment recorded.
    struct Paid<'a> {
        spell: &'a mut ObjectId,
        player: &'a mut PlayerId,
        amount: &'a mut u16,
        loss: &'a mut Option<(u64, i32)>,
        bloodletters: &'a mut Vec<ObjectLinkV4>,
    }

    fn payment(state: &mut GameState) -> Paid<'_> {
        let paid = paid_at(state);
        match state.engine.event_history.iter_mut().nth(paid) {
            Some(CommittedEvent::CastLifeXPaidV1 {
                spell,
                player,
                amount,
                loss,
                bloodletters,
                ..
            }) => Paid {
                spell,
                player,
                amount,
                loss,
                bloodletters,
            },
            other => panic!("not a life payment: {other:?}"),
        }
    }

    /// Writes `lost` as what the latest payment cost, in both places.
    fn cost(state: &mut GameState, lost: i32) {
        let paid = paid_at(state);
        match state.engine.event_history.iter_mut().nth(paid - 1) {
            Some(CommittedEvent::LifeLoss { amount, .. }) => *amount = lost,
            other => panic!("not a life loss: {other:?}"),
        }
        payment(state).loss.as_mut().expect("life was lost").1 = lost;
    }

    /// #1533: a wrong total is still caught. The life that was lost must be X,
    /// doubled once for each Bloodletter the payment names. A save that leaves
    /// out the Bloodletter but keeps the doubled loss is refused, and so is one
    /// that names it with half the loss or with too much. The game stops live
    /// as well as after a reload.
    #[test]
    fn issue1533_a_save_with_a_wrong_total_is_still_refused() {
        for active in SEATS {
            let caster = active.opponent();
            let mut state = start(active);
            put_bloodletter(&mut state, active);
            let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
            let covenant = pay(&mut state, caster, victim, 2);
            assert_eq!((refused(&state), stops(&state, covenant)), (false, false));

            let mut unnamed = state.clone();
            payment(&mut unnamed).bloodletters.clear();
            let mut too_little = state.clone();
            cost(&mut too_little, 1);
            let mut too_much = state;
            cost(&mut too_much, 3);
            for (what, state) in [
                ("not named", unnamed),
                ("too little", too_little),
                ("too much", too_much),
            ] {
                assert_eq!(
                    (refused(&state), stops(&state, covenant)),
                    (true, true),
                    "{active:?}: {what}"
                );
            }
        }
    }

    /// #1533: what else the game still checks about a payment. A Bloodletter
    /// doubles two payments of 1 life. Each edit makes the record of the second one
    /// contradict itself, the spell or the rest of the history. The game then
    /// stops, live as well as after a reload. Without the edit it goes on.
    #[test]
    fn issue1533_a_payment_that_contradicts_itself_is_refused() {
        let edits: [(&str, Edit); 8] = [
            ("the loss of the earlier payment", |state, _| {
                let paid = paid_at(state);
                let earlier = state
                    .engine
                    .event_history
                    .iter()
                    .take(paid - 1)
                    .rposition(|event| matches!(event, CommittedEvent::LifeLoss { .. }))
                    .expect("the first payment");
                payment(state).loss.as_mut().expect("life was lost").0 = earlier as u64;
            }),
            ("another spell", |state, board| {
                *payment(state).spell = board.victim
            }),
            ("another player", |state, _| {
                let player = payment(state).player;
                *player = player.opponent();
            }),
            ("another X", |state, _| *payment(state).amount += 1),
            ("the Bloodletter is named twice", |state, _| {
                let links = payment(state).bloodletters;
                let link = links[0];
                links.push(link);
                cost(state, 4);
            }),
            ("a Bloodletter that does not exist", |state, _| {
                payment(state).bloodletters[0].object = ObjectId(u32::MAX)
            }),
            ("a Bloodletter of a later time", |state, _| {
                payment(state).bloodletters[0].zone_change_count += 1
            }),
            ("another spell's event within the cast", |state, _| {
                let paid = paid_at(state);
                let crime =
                    state.engine.event_history.iter_mut().skip(paid).find_map(
                        |event| match event {
                            CommittedEvent::CrimeCommitted {
                                targeting_stack_item,
                                ..
                            } => Some(targeting_stack_item),
                            _ => None,
                        },
                    );
                crime.expect("Fire Covenant targets their creature").0 += 1;
            }),
        ];
        for active in SEATS {
            let caster = active.opponent();
            let mut state = start(active);
            let letter = put_bloodletter(&mut state, active);
            let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
            pay(&mut state, caster, victim, 2);
            let covenant = pay(&mut state, caster, victim, 2);
            assert_eq!(doubled_by(&state), [tidebinder_incarnation(&state, letter)]);
            let board = Board {
                caster,
                letter,
                victim,
                // There is none in this game.
                tidebinder: letter,
                covenant,
            };
            assert_eq!((refused(&state), stops(&state, covenant)), (false, false));
            for (what, edit) in edits {
                let mut state = state.clone();
                edit(&mut state, &board);
                assert_eq!(
                    (refused(&state), stops(&state, covenant)),
                    (true, true),
                    "{active:?}: {what}"
                );
            }
            resolves(state, &board);
        }
    }

    /// The caster's own turn: no Bloodletter doubles the payment, neither the
    /// caster's nor the opponent's. A payment that names one is refused, also
    /// if the loss fits it.
    #[test]
    fn issue1533_no_bloodletter_doubles_a_payment_on_the_casters_own_turn() {
        for caster in SEATS {
            for owner in SEATS {
                let mut state = start(caster);
                let letter = put_bloodletter(&mut state, owner);
                let victim = put(
                    &mut state,
                    caster.opponent(),
                    "Wall of Roots",
                    Zone::Battlefield,
                );
                let covenant = pay(&mut state, caster, victim, 1);
                assert!(doubled_by(&state).is_empty());
                assert_eq!((refused(&state), stops(&state, covenant)), (false, false));
                let link = tidebinder_incarnation(&state, letter);
                payment(&mut state).bloodletters.push(link);
                cost(&mut state, 2);
                assert_eq!(
                    (refused(&state), stops(&state, covenant)),
                    (true, true),
                    "{caster:?} {owner:?}"
                );
            }
        }
    }

    /// #1502. The Wondrous Wasp takes a creature's abilities for as long as it
    /// remains on the battlefield. The life for Fire Covenant is paid while it
    /// binds the Bloodletter, so nothing is doubled. The payment stays right
    /// when the Wasp phases out or leaves before Fire Covenant resolves.
    mod under_the_wondrous_wasp {
        use super::*;
        use mtg_kernel::eternal_cube_c7c_v1::WaspStingV1;

        fn stings(state: &mut GameState) -> &mut Vec<WaspStingV1> {
            &mut state
                .eternal_v1
                .as_mut()
                .expect("the Wasp was in this game")
                .c7c
                .wasp_stings
        }

        /// `player` casts The Wondrous Wasp ({1}{U}, flash) at their next
        /// priority, and its entry trigger chooses `creature`. Returns the
        /// Wasp, with that trigger waiting on the stack.
        fn wasp_aims(state: &mut GameState, player: PlayerId, creature: ObjectId) -> ObjectId {
            let wasp = put(state, player, "The Wondrous Wasp", Zone::Hand);
            run_until(state, priority_for(player));
            pool(state, player, &[ManaColor::U], 1);
            act(state, Action::CastSpell(wasp));
            run_until(
                state,
                |_, decision| matches!(decision, Decision::ChooseTargets { spell, .. } if *spell == wasp),
            );
            choose(state, Target::Object(creature));
            wasp
        }

        /// The same, and the trigger has resolved: `creature` has lost its
        /// abilities.
        fn wasp_binds(state: &mut GameState, player: PlayerId, creature: ObjectId) -> ObjectId {
            let wasp = wasp_aims(state, player, creature);
            let binds =
                |state: &GameState| {
                    state.eternal_v1.as_ref().is_some_and(|eternal| {
                        eternal.c7c.wasp_stings.iter().any(|sting| {
                            sting.wasp.object == wasp && sting.target.object == creature
                        })
                    })
                };
            run_until(state, |state, decision| {
                at_priority(decision) && binds(state)
            });
            assert_eq!(state.objects.get(wasp).zone, Zone::Battlefield);
            wasp
        }

        /// The Wasp binds the Bloodletter, and Fire Covenant is paid for: 1
        /// life, not 2. The Wasp takes the Tidebinder's place on the board.
        fn wasp_binds_and_pay(state: &mut GameState, active: PlayerId) -> Board {
            let caster = active.opponent();
            let letter = put_bloodletter(state, active);
            let victim = put(state, active, "Wall of Roots", Zone::Battlefield);
            let wasp = wasp_binds(state, caster, letter);
            let covenant = pay(state, caster, victim, 1);
            Board {
                caster,
                letter,
                victim,
                tidebinder: wasp,
                covenant,
            }
        }

        /// The Wasp stops after the payment. The save loads, Fire Covenant
        /// resolves live and reloaded, and then no record is left.
        fn wasp_ends_after_the_payment(how: End) {
            for active in SEATS {
                for player in SEATS {
                    let mut state = start(active);
                    let board = wasp_binds_and_pay(&mut state, active);
                    assert!(!refused(&state));
                    end(&mut state, how, player, board.tidebinder);
                    // Before #1533 this save was refused.
                    assert!(!refused(&state), "{active:?} {player:?}");
                    let mut state = resolves(state, &board);
                    assert!(stings(&mut state).is_empty());
                    assert!(rows(&mut state).is_empty());
                    assert!(!refused(&state));
                }
            }
        }

        #[test]
        fn issue1502_the_wasp_phases_out_after_the_payment() {
            wasp_ends_after_the_payment(End::PhasesOut);
        }

        #[test]
        fn issue1502_the_wasp_dies_after_the_payment() {
            wasp_ends_after_the_payment(End::Dies);
        }

        #[test]
        fn issue1502_the_wasp_is_bounced_after_the_payment() {
            wasp_ends_after_the_payment(End::IsBounced);
        }

        #[test]
        fn issue1502_the_wasp_is_exiled_after_the_payment() {
            wasp_ends_after_the_payment(End::IsExiled);
        }

        /// A Tidebinder and the Wasp both bind the Bloodletter. One goes
        /// before the payment and the other after it. The payment is right
        /// because of the second one. If that is the Tidebinder, this already
        /// works.
        #[test]
        fn issue1502_the_last_of_two_ends_after_the_payment() {
            for active in SEATS {
                for how in [End::PhasesOut, End::Dies] {
                    for wasp_is_last in [false, true] {
                        let caster = active.opponent();
                        let mut state = start(active);
                        let letter = put_bloodletter(&mut state, active);
                        let victim = put(&mut state, active, "Wall of Roots", Zone::Battlefield);
                        let ability = shot(&mut state, active, letter);
                        let tidebinder = tidebinder_counters(&mut state, caster, ability);
                        let wasp = wasp_binds(&mut state, caster, letter);
                        let [first, last] = if wasp_is_last {
                            [tidebinder, wasp]
                        } else {
                            [wasp, tidebinder]
                        };
                        end(&mut state, how, active, first);
                        let covenant = pay(&mut state, caster, victim, 1);
                        end(&mut state, how, active, last);
                        // Before #1533 this save was refused if the Wasp was
                        // last.
                        assert!(!refused(&state), "{active:?} {how:?} {wasp_is_last}");
                        let board = Board {
                            caster,
                            letter,
                            victim,
                            tidebinder: last,
                            covenant,
                        };
                        resolves(state, &board);
                    }
                }
            }
        }

        /// The caster takes control of the Bloodletter with Dominate before or
        /// after the Wasp stops binding it.
        #[test]
        fn issue1502_the_bloodletter_is_stolen_after_the_wasps_payment() {
            for active in SEATS {
                for how in [End::PhasesOut, End::Dies] {
                    for stolen_first in [true, false] {
                        let mut state = start(active);
                        let board = wasp_binds_and_pay(&mut state, active);
                        if !stolen_first {
                            end(&mut state, how, active, board.tidebinder);
                        }
                        aim(
                            &mut state,
                            board.caster,
                            DOMINATE,
                            board.letter,
                            Zone::Battlefield,
                        );
                        if stolen_first {
                            end(&mut state, how, active, board.tidebinder);
                        }
                        // Before #1533 this save was refused.
                        assert!(!refused(&state), "{active:?} {how:?} {stolen_first}");
                        resolves(state, &board);
                    }
                }
            }
        }

        /// In `caster`'s turn `active`'s own Wasp takes the Bloodletter's
        /// abilities, and so does `caster`'s if `both`. In the end step
        /// `active`'s Wasp phases out. It is `active`'s turn now, and that Wasp
        /// is back without its effect. Returns the Bloodletter, a creature for
        /// Fire Covenant, and the Wasp whose effect goes on.
        fn own_wasp_is_back(
            state: &mut GameState,
            active: PlayerId,
            both: bool,
        ) -> (ObjectId, ObjectId, Option<ObjectId>) {
            let caster = active.opponent();
            let letter = put_bloodletter(state, active);
            let victim = put(state, active, "Wall of Roots", Zone::Battlefield);
            let own = wasp_binds(state, active, letter);
            let other = both.then(|| wasp_binds(state, caster, letter));
            run_until(state, |state, decision| {
                at_priority(decision) && state.active_player == caster && state.step == Step::End
            });
            phase_out_with_gates(state, active, own);
            to_main_of(state, active);
            assert!(!phased_out(state, own));
            assert_eq!(state.objects.get(own).zone, Zone::Battlefield);
            let left = stings(state)
                .iter()
                .map(|sting| sting.wasp.object)
                .collect::<Vec<_>>();
            assert_eq!(left, Vec::from_iter(other));
            (letter, victim, other)
        }

        /// Each player's Wasp took the Bloodletter's abilities. One has phased
        /// out and is back without its effect, so only the other one binds the
        /// Bloodletter when the life is paid. It goes while Fire Covenant
        /// waits, and with `exiled` the Bloodletter goes after it.
        fn the_last_wasp_goes(exiled: bool) {
            for active in SEATS {
                for how in [End::PhasesOut, End::Dies] {
                    let caster = active.opponent();
                    let mut state = start(caster);
                    let (letter, victim, wasp) = own_wasp_is_back(&mut state, active, true);
                    let wasp = wasp.expect("both have one");
                    let covenant = pay(&mut state, caster, victim, 1);
                    assert!(!refused(&state));
                    end(&mut state, how, active, wasp);
                    if exiled {
                        aim(&mut state, active, SWORDS, letter, Zone::Exile);
                    }
                    // Before #1533 this save was refused.
                    assert!(!refused(&state), "{active:?} {how:?}");
                    let board = Board {
                        caster,
                        letter,
                        victim,
                        tidebinder: wasp,
                        covenant,
                    };
                    resolves(state, &board);
                }
            }
        }

        #[test]
        fn issue1502_the_second_wasp_goes_after_the_payment() {
            the_last_wasp_goes(false);
        }

        #[test]
        fn issue1502_the_second_wasp_and_then_the_bloodletter_go_after_the_payment() {
            the_last_wasp_goes(true);
        }

        /// The Wasp is back without its effect, so the Bloodletter doubles the
        /// payment. Then the Bloodletter phases out while Fire Covenant waits.
        /// This is #1533's fifth position.
        #[test]
        fn issue1502_the_bloodletter_phases_out_after_the_wasp_came_back() {
            for active in SEATS {
                for player in SEATS {
                    let caster = active.opponent();
                    let mut state = start(caster);
                    let (letter, victim, _) = own_wasp_is_back(&mut state, active, false);
                    let covenant = pay(&mut state, caster, victim, 2);
                    assert!(!refused(&state));
                    phase_out_with_gates(&mut state, player, letter);
                    // Before #1533 this save was refused.
                    assert!(!refused(&state), "{active:?} {player:?}");
                    let board = Board {
                        caster,
                        letter,
                        victim,
                        // None binds it in this turn.
                        tidebinder: letter,
                        covenant,
                    };
                    resolves(state, &board);
                }
            }
        }

        /// Dress Down enters after the payment, while the Wasp still binds the
        /// Bloodletter.
        #[test]
        fn issue1502_dress_down_enters_while_the_wasp_binds() {
            for active in SEATS {
                for player in SEATS {
                    let mut state = start(active);
                    let board = wasp_binds_and_pay(&mut state, active);
                    casts_dress_down(&mut state, player);
                    // Before #1533 this save was refused.
                    assert!(!refused(&state), "{active:?} {player:?}");
                    resolves(state, &board);
                }
            }
        }
    }
}

/// #1503: Stasis makes players skip their untap steps, and permanents phase in
/// only during an untap step (502.1). So what Talon Gates of Madara phased out
/// stays out until its controller has an untap step again. A permanent that
/// just does not untap still phases in on time.
///
/// #1531: whether a step is skipped is settled once, as it would begin.
/// Everything in the step follows that, also when Stasis phases in during it.
mod skipped_untap_steps {
    use super::*;
    use mtg_kernel::event::CommittedEvent;
    use mtg_kernel::state::DayNightV1;

    pub(super) const SEATS: [PlayerId; 2] = [P0, P1];

    /// Stasis's two answers at its controller's upkeep: pay {U}, or
    /// sacrifice it.
    pub(super) const PAY: u16 = 0;
    pub(super) const DECLINE: u16 = 1;

    /// `player` has priority in their own upkeep, with nothing on the stack.
    pub(super) fn upkeep_of(player: PlayerId) -> impl Fn(&GameState, &Decision) -> bool {
        move |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. })
                && state.active_player == player
                && state.step == Step::Upkeep
                && state.stack.is_empty()
        }
    }

    /// At their next upkeep, `player` answers Stasis's trigger. Needs an
    /// untapped Island: without {U} the engine sacrifices Stasis unasked.
    pub(super) fn answer_stasis(state: &mut GameState, player: PlayerId, answer: u16) {
        let decision = run_until(state, |_, decision| {
            matches!(decision, Decision::ChooseEffectOption { .. })
        });
        assert_eq!((state.active_player, state.step), (player, Step::Upkeep));
        assert!(matches!(
            decision,
            Decision::ChooseEffectOption { player: asked, option_count: 2, .. } if asked == player
        ));
        act(state, Action::ChooseEffectOption(answer));
        settle(state);
    }

    /// Saves and reloads the game, plays the same stretch in both copies, and
    /// checks that they are still the same game.
    pub(super) fn in_step(state: &mut GameState, play: impl Fn(&mut GameState)) {
        next(state);
        let mut reloaded: GameState =
            serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
        assert_eq!(*state, reloaded);
        play(state);
        play(&mut reloaded);
        assert_eq!(next(state), next(&mut reloaded));
        assert_eq!(*state, reloaded);
        assert_eq!(state.state_hash(), reloaded.state_hash());
    }

    /// `player`'s first main phase.
    pub(super) fn turn_of(player: PlayerId) -> GameState {
        let mut state = game(true);
        if state.active_player != player {
            to_main_of(&mut state, player);
        }
        state
    }

    /// A creature with an Equipment attached. Both have an entry trigger that
    /// makes a token.
    struct Pair {
        controller: PlayerId,
        host: ObjectLinkV4,
        equipment: ObjectLinkV4,
        /// How many objects and events the game held once they had phased out.
        objects: usize,
        events: usize,
    }

    impl Pair {
        /// `player` puts Talon Gates of Madara onto the battlefield from hand,
        /// and their opponent's equipped creature phases out. The objects are
        /// counted here, so a test puts nothing into the game after this.
        fn phased_out_by(state: &mut GameState, player: PlayerId) -> Pair {
            let controller = player.opponent();
            let host = put(state, controller, "Thraben Inspector", Zone::Battlefield);
            let equipment = put(state, controller, "Nettlecyst", Zone::Battlefield);
            attach(state, equipment, host);
            let links = [host, equipment].map(|object| tidebinder_incarnation(state, object));
            phase_out_with_gates(state, player, host);
            settle(state);
            let pair = Pair {
                controller,
                host: links[0],
                equipment: links[1],
                objects: state.objects.iter().count(),
                events: state.engine.event_history.len(),
            };
            pair.is_out(state);
            pair
        }

        fn is_out(&self, state: &GameState) {
            for link in [self.host, self.equipment] {
                assert!(phased_out(state, link.object), "{:?}", self.controller);
                assert_eq!(tidebinder_incarnation(state, link.object), link);
                for seat in &state.players {
                    assert!(!seat.battlefield.contains(&link.object));
                }
            }
        }

        /// Both are back once, still attached and the same permanents, and
        /// neither entered the battlefield.
        fn is_back(&self, state: &GameState) {
            for link in [self.host, self.equipment] {
                assert!(!phased_out(state, link.object));
                assert_eq!(state.objects.get(link.object).zone, Zone::Battlefield);
                assert_eq!(tidebinder_incarnation(state, link.object), link);
                let listed = state.players[self.controller.index()]
                    .battlefield
                    .iter()
                    .filter(|&&object| object == link.object)
                    .count();
                assert_eq!(listed, 1);
            }
            assert_eq!(
                state.objects.get(self.host.object).attachments,
                vec![self.equipment.object]
            );
            state.validate_attachment_relations().unwrap();
            assert_eq!(
                state.objects.iter().count(),
                self.objects,
                "no entry trigger made a token"
            );
            let moved = state
                .engine
                .event_history
                .iter()
                .skip(self.events)
                .any(|event| {
                    matches!(
                        event,
                        CommittedEvent::ZoneChange { object, .. }
                            if [self.host.object, self.equipment.object].contains(object)
                    )
                });
            assert!(!moved);
        }
    }

    /// How many upkeeps of `player` the game has recorded.
    pub(super) fn upkeeps(state: &GameState, player: PlayerId) -> usize {
        state
            .engine
            .event_history
            .iter()
            .filter(
                |event| matches!(event, CommittedEvent::UpkeepBegan { player: p } if *p == player),
            )
            .count()
    }

    /// The untap step after Talon Gates is skipped, the upkeep after it is
    /// not, and the creature and its Equipment stay out. They also stay out
    /// when Stasis is sacrificed. The next untap step that happens brings them
    /// back, once.
    #[test]
    fn a_skipped_untap_step_phases_nothing_in() {
        for owner in SEATS {
            let other = owner.opponent();
            let mut state = turn_of(owner);
            let stasis = put(&mut state, owner, "Stasis", Zone::Battlefield);
            let tapped = put(&mut state, other, "Island", Zone::Battlefield);
            state.objects.get_mut(tapped).tapped = true;
            put(&mut state, owner, "Island", Zone::Battlefield);
            let pair = Pair::phased_out_by(&mut state, owner);
            let earlier = upkeeps(&state, other);

            in_step(&mut state, |game| {
                run_until(game, upkeep_of(other));
                assert_eq!(upkeeps(game, other), earlier + 1);
                assert!(game.objects.get(tapped).tapped, "the untap step is skipped");
                // Without the fix both are back here.
                pair.is_out(game);
            });
            in_step(&mut state, |game| {
                answer_stasis(game, owner, DECLINE);
                assert_eq!(game.objects.get(stasis).zone, Zone::Graveyard);
                pair.is_out(game);
            });
            in_step(&mut state, |game| {
                run_until(game, |state, decision| {
                    matches!(decision, Decision::CastSpellOrPass { .. }) && state.step == Step::End
                });
                assert_eq!(game.active_player, owner);
                pair.is_out(game);
            });
            in_step(&mut state, |game| {
                run_until(game, upkeep_of(other));
                assert!(!game.objects.get(tapped).tapped, "this untap step happens");
                pair.is_back(game);
            });
            in_step(&mut state, |game| {
                run_until(game, upkeep_of(owner));
                run_until(game, upkeep_of(other));
                pair.is_back(game);
            });
        }
    }

    /// Stasis's controller phases out a tapped creature of their own, and
    /// declines to pay in the upkeep after their skipped untap step. The
    /// opponent's untap step then happens and does nothing for the creature. It
    /// is back in its controller's next one, in time to untap.
    #[test]
    fn a_creature_of_stasis_controller_returns_in_their_next_untap_step() {
        for owner in SEATS {
            let other = owner.opponent();
            let mut state = turn_of(owner);
            put(&mut state, owner, "Stasis", Zone::Battlefield);
            put(&mut state, owner, "Island", Zone::Battlefield);
            let creature = put(&mut state, owner, "Thraben Inspector", Zone::Battlefield);
            let island = put(&mut state, other, "Island", Zone::Battlefield);
            for object in [creature, island] {
                state.objects.get_mut(object).tapped = true;
            }
            let incarnation = tidebinder_incarnation(&state, creature);
            phase_out_with_gates(&mut state, owner, creature);

            in_step(&mut state, |game| {
                answer_stasis(game, owner, DECLINE);
                // Without the fix the creature is back here.
                assert!(phased_out(game, creature));
            });
            in_step(&mut state, |game| {
                run_until(game, upkeep_of(other));
                assert!(!game.objects.get(island).tapped, "this untap step happens");
                assert!(phased_out(game, creature), "but it is the opponent's");
            });
            in_step(&mut state, |game| {
                run_until(game, upkeep_of(owner));
                assert_eq!(game.objects.get(creature).zone, Zone::Battlefield);
                assert!(game.players[owner.index()].battlefield.contains(&creature));
                assert_eq!(tidebinder_incarnation(game, creature), incarnation);
                assert!(!game.objects.get(creature).tapped, "it untaps as well");
            });
        }
    }

    /// Without Stasis they phase in in their controller's next untap step, as
    /// before.
    #[test]
    fn without_stasis_the_next_untap_step_phases_them_in() {
        for owner in SEATS {
            let mut state = turn_of(owner);
            let pair = Pair::phased_out_by(&mut state, owner);
            in_step(&mut state, |game| {
                run_until(game, upkeep_of(owner.opponent()));
                pair.is_back(game);
            });
        }
    }

    /// Goblin Sharpshooter "doesn't untap during your untap step". It phases
    /// in during that step all the same, still tapped. Only a step that Stasis
    /// skips keeps it out.
    #[test]
    fn a_creature_that_does_not_untap_still_phases_in() {
        for owner in SEATS {
            for under_stasis in [false, true] {
                let other = owner.opponent();
                let mut state = turn_of(owner);
                let goblin = put(&mut state, other, "Goblin Sharpshooter", Zone::Battlefield);
                let island = put(&mut state, other, "Island", Zone::Battlefield);
                for object in [goblin, island] {
                    state.objects.get_mut(object).tapped = true;
                }
                phase_out_with_gates(&mut state, owner, goblin);
                settle(&mut state);
                if under_stasis {
                    put(&mut state, owner, "Stasis", Zone::Battlefield);
                    put(&mut state, owner, "Island", Zone::Battlefield);
                    in_step(&mut state, |game| {
                        run_until(game, upkeep_of(other));
                        // Without the fix the Goblin is back here.
                        assert!(phased_out(game, goblin));
                        assert!(game.objects.get(island).tapped);
                        answer_stasis(game, owner, DECLINE);
                        assert!(phased_out(game, goblin));
                    });
                }
                in_step(&mut state, |game| {
                    run_until(game, upkeep_of(other));
                    assert!(!game.objects.get(island).tapped, "this untap step happens");
                    assert_eq!(game.objects.get(goblin).zone, Zone::Battlefield);
                    assert!(game.players[other.index()].battlefield.contains(&goblin));
                    assert!(game.objects.get(goblin).tapped, "it doesn't untap");
                });
            }
        }
    }

    /// A tapped Undiscovered Paradise and a phased-out creature wait for the
    /// same untap step: the skipped one does nothing to either, and the next
    /// one that happens returns the land to hand and the creature to play.
    #[test]
    fn undiscovered_paradise_waits_for_the_same_untap_step() {
        for owner in SEATS {
            let other = owner.opponent();
            let mut state = turn_of(owner);
            put(&mut state, owner, "Stasis", Zone::Battlefield);
            let paradise = put(
                &mut state,
                other,
                "Undiscovered Paradise",
                Zone::Battlefield,
            );
            put(&mut state, owner, "Island", Zone::Battlefield);
            let pair = Pair::phased_out_by(&mut state, owner);
            run_until(&mut state, priority_for(other));
            act(
                &mut state,
                Action::ActivateManaAbilityChoice(paradise, ManaColor::R),
            );
            assert!(state.objects.get(paradise).tapped);

            in_step(&mut state, |game| {
                run_until(game, upkeep_of(other));
                assert_eq!(game.objects.get(paradise).zone, Zone::Battlefield);
                assert!(game.objects.get(paradise).tapped);
                // Without the fix the creature is back here.
                pair.is_out(game);
                answer_stasis(game, owner, DECLINE);
                pair.is_out(game);
            });
            in_step(&mut state, |game| {
                run_until(game, upkeep_of(other));
                assert_eq!(game.objects.get(paradise).zone, Zone::Hand);
                pair.is_back(game);
            });
        }
    }

    /// `player` makes `stasis` an artifact with Liquimetal Coating, and Vision
    /// Charm phases it out. Goes on to the end step of that turn.
    fn stasis_phases_out(state: &mut GameState, player: PlayerId, stasis: ObjectId) {
        let target = Target::Object(stasis);
        let coating = put(state, player, "Liquimetal Coating", Zone::Battlefield);
        run_until(state, priority_for(player));
        act(state, Action::ActivateAbility(coating, 0));
        chooses(state, target);
        settle(state);
        let charm = put(state, player, "Vision Charm", Zone::Hand);
        run_until(state, priority_for(player));
        pool(state, player, &[ManaColor::U], 0);
        act(state, Action::CastSpell(charm));
        match next(state) {
            // "Target artifact phases out."
            Decision::ChooseSpellMode { legal_modes, .. } => {
                assert!(legal_modes.contains(&2));
                act(state, Action::ChooseSpellMode(2));
            }
            other => panic!("expected Vision Charm's modes, got {other:?}"),
        }
        chooses(state, target);
        settle(state);
        assert!(phased_out(state, stasis));
        to_end_step(state, player);
    }

    /// Goes on to the end step of `player`'s turn, the last stop before the
    /// next turn begins.
    pub(super) fn to_end_step(state: &mut GameState, player: PlayerId) {
        run_until(state, |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. })
                && state.step == Step::End
                && state.stack.is_empty()
        });
        assert_eq!(state.active_player, player);
    }

    fn chooses(state: &mut GameState, target: Target) {
        match next(state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&target), "{legal_targets:?}");
                act(state, Action::ChooseTarget(target));
            }
            other => panic!("expected a target, got {other:?}"),
        }
    }

    /// Stasis has phased in for `player`'s turn, and its upkeep trigger asks
    /// them for {U}.
    fn stasis_asks(state: &mut GameState, player: PlayerId, stasis: ObjectId) {
        run_until(state, |_, decision| {
            matches!(decision, Decision::ChooseEffectOption { .. })
        });
        assert_eq!((state.active_player, state.step), (player, Step::Upkeep));
        assert_eq!(state.objects.get(stasis).zone, Zone::Battlefield);
    }

    /// #1531, case 1. Stasis is phased out as its controller's untap step
    /// begins, so the step happens. Stasis phases in during it, and what
    /// untaps in it still untaps (614.10). From then on Stasis works again.
    #[test]
    fn stasis_does_not_stop_the_untap_step_it_phases_in_during() {
        for owner in SEATS {
            let other = owner.opponent();
            let mut state = turn_of(other);
            let stasis = put(&mut state, owner, "Stasis", Zone::Battlefield);
            let island = put(&mut state, owner, "Island", Zone::Battlefield);
            let theirs = put(&mut state, other, "Island", Zone::Battlefield);
            for object in [island, theirs] {
                state.objects.get_mut(object).tapped = true;
            }
            // For Stasis's upkeep, whatever happens to the tapped one.
            put(&mut state, owner, "Island", Zone::Battlefield);
            stasis_phases_out(&mut state, other, stasis);

            in_step(&mut state, |game| {
                stasis_asks(game, owner, stasis);
                // Without the fix the Island is still tapped here.
                assert!(!game.objects.get(island).tapped, "{owner:?}");
            });
            in_step(&mut state, |game| {
                answer_stasis(game, owner, PAY);
                assert_eq!(game.objects.get(stasis).zone, Zone::Battlefield);
                run_until(game, upkeep_of(other));
                assert!(game.objects.get(theirs).tapped, "this step is skipped");
            });
        }
    }

    /// #1531, case 2. The same step returns an Undiscovered Paradise that was
    /// tapped for mana. After that Stasis skips the opponent's untap step.
    #[test]
    fn undiscovered_paradise_returns_in_the_untap_step_stasis_phases_in_during() {
        for owner in SEATS {
            let other = owner.opponent();
            let mut state = turn_of(other);
            let stasis = put(&mut state, owner, "Stasis", Zone::Battlefield);
            let paradise = put(
                &mut state,
                owner,
                "Undiscovered Paradise",
                Zone::Battlefield,
            );
            run_until(&mut state, priority_for(owner));
            act(
                &mut state,
                Action::ActivateManaAbilityChoice(paradise, ManaColor::R),
            );
            assert!(state.objects.get(paradise).tapped);
            put(&mut state, owner, "Island", Zone::Battlefield);
            let theirs = put(&mut state, other, "Island", Zone::Battlefield);
            state.objects.get_mut(theirs).tapped = true;
            stasis_phases_out(&mut state, other, stasis);

            in_step(&mut state, |game| {
                stasis_asks(game, owner, stasis);
                // Without the fix it is still on the battlefield, tapped.
                assert_eq!(game.objects.get(paradise).zone, Zone::Hand, "{owner:?}");
                assert!(game.players[owner.index()].hand.contains(&paradise));
            });
            in_step(&mut state, |game| {
                answer_stasis(game, owner, PAY);
                assert_eq!(game.objects.get(stasis).zone, Zone::Battlefield);
                run_until(game, upkeep_of(other));
                assert!(game.objects.get(theirs).tapped, "this step is skipped");
            });
        }
    }

    /// #1531, case 3. Sleep of the Dead: the creature "doesn't untap during
    /// its controller's next untap step". A skipped step is not that step
    /// (614.10a), so the creature stays tapped in the first one that happens.
    #[test]
    fn a_skipped_untap_step_is_not_the_next_untap_step() {
        for owner in SEATS {
            let other = owner.opponent();
            let mut state = turn_of(owner);
            put(&mut state, owner, "Stasis", Zone::Battlefield);
            let creature = put(&mut state, other, "Glaring Fleshraker", Zone::Battlefield);
            let theirs = put(&mut state, other, "Island", Zone::Battlefield);
            state.objects.get_mut(theirs).tapped = true;
            let sleep = put(&mut state, owner, "Sleep of the Dead", Zone::Hand);
            run_until(&mut state, priority_for(owner));
            pool(&mut state, owner, &[ManaColor::U], 0);
            act(&mut state, Action::CastSpell(sleep));
            chooses(&mut state, Target::Object(creature));
            settle(&mut state);
            assert!(state.objects.get(creature).tapped);
            assert!(state.objects.get(creature).v4.skip_next_untap);
            put(&mut state, owner, "Island", Zone::Battlefield);
            to_end_step(&mut state, owner);

            in_step(&mut state, |game| {
                run_until(game, upkeep_of(other));
                assert!(game.objects.get(theirs).tapped, "this step is skipped");
                assert!(game.objects.get(creature).tapped);
                // Without the fix the skipped step has used the effect up.
                assert!(game.objects.get(creature).v4.skip_next_untap, "{owner:?}");
            });
            in_step(&mut state, |game| {
                answer_stasis(game, owner, DECLINE);
                to_end_step(game, owner);
            });
            in_step(&mut state, |game| {
                run_until(game, upkeep_of(other));
                assert!(!game.objects.get(theirs).tapped, "this step happens");
                assert!(game.objects.get(creature).tapped);
                assert!(!game.objects.get(creature).v4.skip_next_untap);
            });
            in_step(&mut state, |game| {
                run_until(game, upkeep_of(owner));
                run_until(game, upkeep_of(other));
                assert!(!game.objects.get(creature).tapped);
            });
        }
    }

    /// #1531, case 4. Bender's Waterskin untaps "during each other player's
    /// untap step", but not in one that Stasis skips.
    #[test]
    fn benders_waterskin_stays_tapped_through_a_skipped_untap_step() {
        for owner in SEATS {
            let other = owner.opponent();
            let mut state = turn_of(owner);
            put(&mut state, owner, "Stasis", Zone::Battlefield);
            put(&mut state, owner, "Island", Zone::Battlefield);
            let waterskin = put(&mut state, owner, "Bender's Waterskin", Zone::Battlefield);
            state.objects.get_mut(waterskin).tapped = true;
            to_end_step(&mut state, owner);

            in_step(&mut state, |game| {
                run_until(game, upkeep_of(other));
                // Without the fix it has untapped here.
                assert!(game.objects.get(waterskin).tapped, "{owner:?}");
            });
            in_step(&mut state, |game| {
                answer_stasis(game, owner, DECLINE);
                to_end_step(game, owner);
                assert!(game.objects.get(waterskin).tapped);
            });
            in_step(&mut state, |game| {
                run_until(game, upkeep_of(other));
                assert!(!game.objects.get(waterskin).tapped, "this step happens");
            });
        }
    }

    /// The other side of case 4: the opponent's Stasis phases in during their
    /// untap step, which happens, so the Waterskin untaps in it.
    #[test]
    fn benders_waterskin_untaps_in_the_step_stasis_phases_in_during() {
        for holder in SEATS {
            let other = holder.opponent();
            let mut state = turn_of(holder);
            let stasis = put(&mut state, other, "Stasis", Zone::Battlefield);
            put(&mut state, other, "Island", Zone::Battlefield);
            let waterskin = put(&mut state, holder, "Bender's Waterskin", Zone::Battlefield);
            state.objects.get_mut(waterskin).tapped = true;
            stasis_phases_out(&mut state, holder, stasis);

            in_step(&mut state, |game| {
                stasis_asks(game, other, stasis);
                assert!(!game.objects.get(waterskin).tapped, "{holder:?}");
            });
        }
    }

    /// Skipping the untap step doesn't skip what begins with the turn: spells
    /// cast are counted from zero, and a creature that was there as the turn
    /// began can attack. A stun counter waits for a step that happens.
    #[test]
    fn a_turn_still_begins_when_its_untap_step_is_skipped() {
        for owner in SEATS {
            let other = owner.opponent();
            let mut state = turn_of(owner);
            put(&mut state, owner, "Stasis", Zone::Battlefield);
            let creature = put(&mut state, other, "Glaring Fleshraker", Zone::Battlefield);
            state.objects.get_mut(creature).summoning_sick = true;
            let stunned = put(&mut state, other, "Thraben Inspector", Zone::Battlefield);
            state.objects.get_mut(stunned).tapped = true;
            state.objects.get_mut(stunned).counters.stun = 1;
            let ring = put(&mut state, owner, "Sol Ring", Zone::Hand);
            run_until(&mut state, priority_for(owner));
            pool(&mut state, owner, &[], 1);
            act(&mut state, Action::CastSpell(ring));
            settle(&mut state);
            assert_eq!(state.players[owner.index()].spells_cast_this_turn, 1);

            in_step(&mut state, |game| {
                run_until(game, upkeep_of(other));
                assert_eq!(game.players[owner.index()].spells_cast_this_turn, 0);
                assert!(!game.objects.get(creature).summoning_sick);
                assert!(game.objects.get(stunned).tapped);
                assert_eq!(game.objects.get(stunned).counters.stun, 1);
            });
        }
    }

    /// In `owner`'s turn it is `before`, and they cast `spells` spells. Then
    /// their opponent's turn begins, with or without Stasis, and it is
    /// `after`. Outland Liberator shows the face for it (702.145).
    fn the_next_turn_begins(stasis: bool, before: DayNightV1, spells: u16, after: DayNightV1) {
        let shows = |state: &GameState, liberator: ObjectId, time: DayNightV1| {
            assert_eq!(state.day_night_v1, Some(time));
            let face = u8::from(time == DayNightV1::Night);
            assert_eq!(state.objects.get(liberator).v4.face_index, face);
        };
        for owner in SEATS {
            let other = owner.opponent();
            let mut state = turn_of(owner);
            if stasis {
                put(&mut state, owner, "Stasis", Zone::Battlefield);
            }
            let liberator = put(&mut state, owner, "Outland Liberator", Zone::Battlefield);
            state.day_night_v1 = Some(before);
            mtg_kernel::trigger::sba_fixed_point(&mut state);
            for _ in 0..spells {
                let ring = put(&mut state, owner, "Sol Ring", Zone::Hand);
                run_until(&mut state, priority_for(owner));
                pool(&mut state, owner, &[], 1);
                act(&mut state, Action::CastSpell(ring));
                settle(&mut state);
            }
            to_end_step(&mut state, owner);
            assert_eq!(state.players[owner.index()].spells_cast_this_turn, spells);
            shows(&state, liberator, before);

            in_step(&mut state, |game| {
                run_until(game, upkeep_of(other));
                shows(game, liberator, after);
                assert_eq!(game.players[owner.index()].spells_cast_this_turn, 0);
            });
        }
    }

    /// Day and night change only in an untap step that happens (502.2). A
    /// turn without a spell would make it night.
    #[test]
    fn day_stays_day_through_a_skipped_untap_step() {
        the_next_turn_begins(true, DayNightV1::Day, 0, DayNightV1::Day);
    }

    /// A turn with two spells would make it day.
    #[test]
    fn night_stays_night_through_a_skipped_untap_step() {
        the_next_turn_begins(true, DayNightV1::Night, 2, DayNightV1::Night);
    }

    #[test]
    fn day_and_night_still_change_without_stasis() {
        the_next_turn_begins(false, DayNightV1::Day, 0, DayNightV1::Night);
        the_next_turn_begins(false, DayNightV1::Night, 2, DayNightV1::Day);
    }
}

/// #1582. No player gets priority in the untap step (502.4), so whatever
/// triggers there is put on the stack in the upkeep, together with what
/// triggers as the upkeep begins (503.1a, 603.3b). Winter Orb's choice is part
/// of untapping, so it is still made in the untap step.
mod triggers_from_the_untap_step {
    use super::day_and_night_as_a_turn_begins::{land_choice, two_tapped_lands};
    use super::skipped_untap_steps::{in_step, to_end_step, turn_of, upkeep_of, SEATS};
    use super::*;

    /// `player` taps an Undiscovered Paradise for mana, so that it returns to
    /// their hand in their next untap step.
    fn tapped_paradise(state: &mut GameState, player: PlayerId) -> ObjectId {
        let paradise = put(state, player, "Undiscovered Paradise", Zone::Battlefield);
        run_until(state, priority_for(player));
        act(
            state,
            Action::ActivateManaAbilityChoice(paradise, ManaColor::R),
        );
        paradise
    }

    /// Goes on from the opponent's turn to the first time in `player`'s turn
    /// that somebody orders triggers or has priority. That must be in the
    /// upkeep. Without the fix it is in the untap step.
    fn first_in_the_upkeep(state: &mut GameState, player: PlayerId) -> Decision {
        let decision = run_until(state, |state, decision| {
            state.active_player == player
                && matches!(
                    decision,
                    Decision::OrderTriggers { .. } | Decision::CastSpellOrPass { .. }
                )
        });
        assert_eq!((state.active_player, state.step), (player, Step::Upkeep));
        decision
    }

    pub(super) fn on_the_stack(state: &GameState) -> Vec<ObjectId> {
        state.stack.iter().map(|item| item.source).collect()
    }

    /// `player` is asked to order the triggers of exactly these `sources`.
    /// Returns them as they are listed.
    pub(super) fn orders(
        decision: Decision,
        player: PlayerId,
        sources: &[ObjectId],
    ) -> Vec<ObjectId> {
        let Decision::OrderTriggers {
            player: asked,
            pending,
        } = decision
        else {
            panic!("expected {sources:?} to be ordered, got {decision:?}");
        };
        assert_eq!(asked, player);
        let listed = pending
            .iter()
            .map(|trigger| trigger.source)
            .collect::<Vec<_>>();
        let mut found = listed.clone();
        let mut expected = sources.to_vec();
        found.sort_unstable();
        expected.sort_unstable();
        assert_eq!(found, expected);
        listed
    }

    /// Goes on to `player`'s first main phase. By then every trigger has
    /// resolved.
    fn to_the_main_phase(state: &mut GameState, player: PlayerId) {
        run_until(state, |state, decision| {
            priority_for(player)(state, decision)
                && state.active_player == player
                && state.step == Step::Main1
                && state.stack.is_empty()
        });
    }

    /// Both players have Super Shredder ("Whenever another permanent leaves
    /// the battlefield, put a +1/+1 counter on Super Shredder"), and `player`
    /// has Delver of Secrets as well. When `player`'s Undiscovered Paradise
    /// returns to hand, they put their own two triggers in either order, and
    /// the opponent's goes on the stack above them. Each Shredder gets one
    /// counter.
    #[test]
    fn super_shredders_of_both_players_wait_for_the_upkeep() {
        for player in SEATS {
            for order in [[0, 1], [1, 0]] {
                let other = player.opponent();
                let mut state = turn_of(other);
                let [mine, theirs] = [player, other]
                    .map(|seat| put(&mut state, seat, "Super Shredder", Zone::Battlefield));
                let delver = put(&mut state, player, "Delver of Secrets", Zone::Battlefield);
                let paradise = tapped_paradise(&mut state, player);
                to_end_step(&mut state, other);
                let counters = |state: &GameState| {
                    [mine, theirs].map(|object| state.objects.get(object).counters.plus1_plus1)
                };
                assert_eq!(counters(&state), [0, 0]);

                in_step(&mut state, |game| {
                    let decision = first_in_the_upkeep(game, player);
                    assert_eq!(game.objects.get(paradise).zone, Zone::Hand);
                    orders(decision, player, &[mine, delver]);
                    assert!(game.stack.is_empty());
                });
                in_step(&mut state, |game| {
                    let listed = orders(next(game), player, &[mine, delver]);
                    act(game, Action::OrderTriggers(order.to_vec()));
                    let decision = next(game);
                    assert!(priority_for(player)(game, &decision), "{decision:?}");
                    let [first, second] = order.map(|index| listed[index]);
                    assert_eq!(on_the_stack(game), [first, second, theirs]);
                    to_the_main_phase(game, player);
                    assert_eq!(counters(game), [1, 1]);
                });
            }
        }
    }

    // CR 503.1a, 117.3b, 117.3d, 117.4. Resolve just the top ability and
    // stop at the next priority, even when the stack is now empty.
    fn resolve_one(state: &mut GameState, active: PlayerId, sources: &[ObjectId]) {
        for player in [active, active.opponent()] {
            let decision = next(state);
            assert_eq!((state.active_player, state.step), (active, Step::Upkeep));
            assert!(priority_for(player)(state, &decision), "{decision:?}");
            assert_eq!(on_the_stack(state), sources);
            assert!(state.engine.pending_triggers.is_empty());
            act(state, Action::Pass);
        }
        let decision = next(state);
        assert_eq!((state.active_player, state.step), (active, Step::Upkeep));
        assert!(priority_for(active)(state, &decision), "{decision:?}");
        assert_eq!(on_the_stack(state), sources[..sources.len() - 1]);
    }

    // CR 603.3d, 601.2c. The controller chooses one mandatory target
    // when placing the ability. Check the whole offer before answering.
    pub(super) fn choose_in_upkeep(
        game: &mut GameState,
        active: PlayerId,
        source: ObjectId,
        chosen: ObjectId,
        alternative: ObjectId,
    ) {
        let decision = next(game);
        assert_eq!(game.step, Step::Upkeep, "{decision:?}");
        let Decision::ChooseTargets {
            player,
            spell,
            remaining: 1,
            can_finish: false,
            legal_targets,
        } = decision
        else {
            panic!("expected a target for {source:?}, got {decision:?}");
        };
        assert_eq!((player, spell), (active, source));
        assert_eq!(legal_targets.len(), 2);
        for card in [chosen, alternative] {
            assert!(legal_targets.contains(&Target::Object(card)));
        }
        act(game, Action::ChooseTarget(Target::Object(chosen)));
    }

    /// CR 502.4, 503.1a, 603.3b, 101.4. Both players order a departure
    /// trigger with an upkeep trigger. Genesis needs a target during the
    /// active player's placement, before the opponent chooses their order.
    #[test]
    fn both_players_order_shredder_with_their_upkeep_trigger() {
        for active in SEATS {
            let other = active.opponent();
            let mut state = turn_of(other);
            let [mine, theirs] = [active, other]
                .map(|seat| put(&mut state, seat, "Super Shredder", Zone::Battlefield));
            let vortex = put(&mut state, other, "Sulfuric Vortex", Zone::Battlefield);
            let genesis = put(&mut state, active, "Genesis", Zone::Graveyard);
            let rats = put(&mut state, active, "Ravenous Rats", Zone::Graveyard);
            let paradise = tapped_paradise(&mut state, active);
            to_end_step(&mut state, other);
            let life = state.players[active.index()].life;

            in_step(&mut state, |game| {
                let first = run_until(game, |s, _| s.active_player == active);
                assert_eq!(game.step, Step::Upkeep, "{first:?}");
                assert_eq!(game.objects.get(paradise).zone, Zone::Hand);
                assert!(game.stack.is_empty());
                orders(first, active, &[mine, genesis]);
            });

            for ap in [[0, 1], [1, 0]] {
                let mut placing = state.clone();
                let listed = orders(next(&mut placing), active, &[mine, genesis]);
                let bottom = ap.map(|i| listed[i]);
                let slot = usize::from(bottom[0] != genesis);
                act(&mut placing, Action::OrderTriggers(ap.to_vec()));
                in_step(&mut placing, |game| {
                    // Only the earlier ability, if any, is on the stack.
                    assert_eq!(on_the_stack(game), bottom[..slot]);
                    choose_in_upkeep(game, active, genesis, rats, genesis);
                    orders(next(game), other, &[theirs, vortex]);
                    assert_eq!(on_the_stack(game), bottom);
                    assert_eq!(game.stack[slot].targets, [Target::Object(rats)]);
                });

                for nap in [[0, 1], [1, 0]] {
                    let mut ordered = placing.clone();
                    in_step(&mut ordered, |game| {
                        let listed = orders(next(game), other, &[theirs, vortex]);
                        let [third, fourth] = nap.map(|i| listed[i]);
                        act(game, Action::OrderTriggers(nap.to_vec()));
                        let stack = [bottom[0], bottom[1], third, fourth];
                        // CR 603.2c. One departure, one counter per Shredder.
                        // There is no mana for Genesis's optional payment.
                        for left in (1..=stack.len()).rev() {
                            resolve_one(game, active, &stack[..left]);
                        }
                        for source in [mine, theirs] {
                            assert_eq!(game.objects.get(source).counters.plus1_plus1, 1);
                        }
                        assert_eq!(game.players[active.index()].life, life - 2);
                        assert_eq!(game.objects.get(rats).zone, Zone::Graveyard);
                    });
                }
            }
        }
    }

    /// Only the opponent's Shredder triggers. `player` doesn't order anything,
    /// and Delver's trigger is below it on the stack.
    #[test]
    fn the_nonactive_players_trigger_goes_on_the_stack_last() {
        for player in SEATS {
            let other = player.opponent();
            let mut state = turn_of(other);
            let shredder = put(&mut state, other, "Super Shredder", Zone::Battlefield);
            let delver = put(&mut state, player, "Delver of Secrets", Zone::Battlefield);
            tapped_paradise(&mut state, player);
            to_end_step(&mut state, other);

            in_step(&mut state, |game| {
                let decision = first_in_the_upkeep(game, player);
                assert!(priority_for(player)(game, &decision), "{decision:?}");
                assert_eq!(on_the_stack(game), [delver, shredder]);
            });
            in_step(&mut state, |game| {
                to_the_main_phase(game, player);
                assert_eq!(game.objects.get(shredder).counters.plus1_plus1, 1);
            });
        }
    }

    /// Winter Orb asks for a land in the untap step, with nothing on the
    /// stack. The game is reloaded there. Paradise has left by then, and
    /// Super Shredder's trigger still waits for the upkeep after the answer.
    #[test]
    fn a_land_is_chosen_in_the_untap_step_before_anything_triggers() {
        for player in SEATS {
            let other = player.opponent();
            let mut state = turn_of(other);
            let orb = put(&mut state, other, "Winter Orb", Zone::Battlefield);
            let shredder = put(&mut state, player, "Super Shredder", Zone::Battlefield);
            let lands = two_tapped_lands(&mut state, player);
            let paradise = tapped_paradise(&mut state, player);
            to_end_step(&mut state, other);

            in_step(&mut state, |game| {
                land_choice(game, player, orb);
                assert_eq!(game.objects.get(paradise).zone, Zone::Hand);
            });
            in_step(&mut state, |game| {
                act(game, Action::ChooseEffectOption(1));
                let decision = first_in_the_upkeep(game, player);
                assert!(priority_for(player)(game, &decision), "{decision:?}");
                assert_eq!(on_the_stack(game), [shredder]);
                let tapped = lands.map(|land| game.objects.get(land).tapped);
                assert_eq!(tapped, [true, false], "the chosen land");
                to_the_main_phase(game, player);
                assert_eq!(game.objects.get(shredder).counters.plus1_plus1, 1);
            });
        }
    }

    /// Stasis skips the untap step, so Undiscovered Paradise stays and nothing
    /// triggers. The opponent can't pay for Stasis in their own upkeep. In the
    /// untap step after that Paradise returns, and Super Shredder triggers once
    /// for it.
    #[test]
    fn nothing_triggers_from_a_skipped_untap_step() {
        for player in SEATS {
            let other = player.opponent();
            let mut state = turn_of(other);
            let stasis = put(&mut state, other, "Stasis", Zone::Battlefield);
            let shredder = put(&mut state, player, "Super Shredder", Zone::Battlefield);
            let paradise = tapped_paradise(&mut state, player);
            to_end_step(&mut state, other);

            in_step(&mut state, |game| {
                let decision = run_until(game, |state, _| state.active_player == player);
                assert!(upkeep_of(player)(game, &decision), "{decision:?}");
                assert_eq!(game.objects.get(paradise).zone, Zone::Battlefield);
                assert!(game.objects.get(paradise).tapped);
                to_the_main_phase(game, player);
                assert_eq!(game.objects.get(shredder).counters.plus1_plus1, 0);
            });
            // Stasis leaves in the opponent's upkeep, and Shredder sees that.
            to_main_of(&mut state, other);
            assert_eq!(state.objects.get(stasis).zone, Zone::Graveyard);
            assert_eq!(state.objects.get(shredder).counters.plus1_plus1, 1);
            to_end_step(&mut state, other);
            in_step(&mut state, |game| {
                let decision = first_in_the_upkeep(game, player);
                assert!(priority_for(player)(game, &decision), "{decision:?}");
                assert_eq!(game.objects.get(paradise).zone, Zone::Hand);
                assert_eq!(on_the_stack(game), [shredder]);
                to_the_main_phase(game, player);
                assert_eq!(game.objects.get(shredder).counters.plus1_plus1, 2);
            });
        }
    }

    /// CR 614.10a, 502.2, 502.3, 502.4. Stasis skips the land choice, the return and
    /// the change to day. In the next real untap, Winter Orb asks even if
    /// the change to day also triggers Brutal Cathar.
    #[test]
    fn after_stasis_only_the_land_choice_belongs_in_untap() {
        use super::day_and_night_as_a_turn_begins::{cast_rings, make_it, shows};
        use mtg_kernel::state::DayNightV1::{Day, Night};

        for active in SEATS {
            let other = active.opponent();
            let mut state = turn_of(other);
            let stasis = put(&mut state, other, "Stasis", Zone::Battlefield);
            let orb = put(&mut state, other, "Winter Orb", Zone::Battlefield);
            let shredder = put(&mut state, other, "Super Shredder", Zone::Battlefield);
            let elves = put(&mut state, other, "Llanowar Elves", Zone::Battlefield);
            let cathar = put(&mut state, active, "Brutal Cathar", Zone::Battlefield);
            let lands = two_tapped_lands(&mut state, active);
            make_it(&mut state, Night);
            cast_rings(&mut state, other, 2);
            let paradise = tapped_paradise(&mut state, active);
            to_end_step(&mut state, other);

            in_step(&mut state, |game| {
                let first = run_until(game, |s, _| s.active_player == active);
                assert!(upkeep_of(active)(game, &first), "{first:?}");
                assert!(priority_for(active)(game, &first));
                shows(game, cathar, Night);
                assert_eq!(game.objects.get(paradise).zone, Zone::Battlefield);
                assert!(game.objects.get(paradise).tapped);
                assert!(lands.iter().all(|&id| game.objects.get(id).tapped));
                assert_eq!(game.objects.get(shredder).counters.plus1_plus1, 0);
            });
            // The opponent has no blue mana for Stasis. Its departure is
            // separate from Paradise's and gives Shredder its first counter.
            to_main_of(&mut state, other);
            assert_eq!(state.objects.get(stasis).zone, Zone::Graveyard);
            assert_eq!(state.objects.get(shredder).counters.plus1_plus1, 1);

            for (spells, time) in [(0, Night), (2, Day)] {
                let mut turn = state.clone();
                cast_rings(&mut turn, other, spells);
                to_end_step(&mut turn, other);
                in_step(&mut turn, |game| {
                    let first = run_until(game, |s, _| s.active_player == active);
                    assert_eq!(game.step, Step::Untap);
                    assert!(
                        matches!(
                            first,
                            Decision::ChooseEffectOption { player, source, option_count: 2 }
                                if player == active && source == orb
                        ),
                        "{first:?}"
                    );
                    assert!(game.stack.is_empty());
                    let waiting = &game.engine.pending_triggers;
                    assert!(waiting.iter().all(|t| t.targets.is_empty()));
                    shows(game, cathar, time);
                });
                for choice in [0, 1] {
                    let mut pending = turn.clone();
                    in_step(&mut pending, |game| {
                        act(game, Action::ChooseEffectOption(choice));
                        let first = next(game);
                        assert_eq!(game.step, Step::Upkeep, "{first:?}");
                        assert_eq!(game.objects.get(paradise).zone, Zone::Hand);
                        let tapped = lands.map(|id| game.objects.get(id).tapped);
                        assert_eq!(tapped, [choice != 0, choice != 1]);
                        // CR 503.1a, 603.3b, 101.4. The active player
                        // targets before the opponent places Shredder.
                        if time == Day {
                            assert!(game.stack.is_empty());
                            choose_in_upkeep(game, active, cathar, shredder, elves);
                            resolve_one(game, active, &[cathar, shredder]);
                            assert_eq!(game.objects.get(shredder).counters.plus1_plus1, 2);
                            resolve_one(game, active, &[cathar]);
                            assert_eq!(game.objects.get(shredder).zone, Zone::Exile);
                        } else {
                            resolve_one(game, active, &[shredder]);
                            assert_eq!(game.objects.get(shredder).counters.plus1_plus1, 2);
                        }
                    });
                }
            }
        }
    }

    /// A save from before this rule, with one ability left on the stack in the
    /// untap step. Reflection of Kiki-Jiki copies a second one, and the token
    /// turns over to its back face as it is made. After that nothing was put on
    /// the stack in the untap step before either (#1559). So Staff of the
    /// Storyteller's trigger waits, and `player` orders it with Delver's.
    ///
    /// The position is made by hand: the ability is activated in the main
    /// phase, and the step is set back.
    #[test]
    fn an_old_save_that_makes_a_transformed_token_waits_for_the_upkeep() {
        for player in SEATS {
            let mut state = turn_of(player);
            let [staff, delver] = ["Staff of the Storyteller", "Delver of Secrets"]
                .map(|name| put(&mut state, player, name, Zone::Battlefield));
            let [first, second] = [(); 2].map(|()| {
                let fable = put(
                    &mut state,
                    player,
                    "Fable of the Mirror-Breaker",
                    Zone::Battlefield,
                );
                propose_and_commit(&mut state, ProposedEvent::transform_in_place(fable, 1));
                fable
            });
            settle(&mut state);
            run_until(&mut state, priority_for(player));
            pool(&mut state, player, &[ManaColor::R], 0);
            act(&mut state, Action::ActivateAbility(first, 0));
            let target = Target::Object(second);
            match next(&mut state) {
                Decision::ChooseTargets { legal_targets, .. } => {
                    assert!(legal_targets.contains(&target), "{legal_targets:?}");
                    act(&mut state, Action::ChooseTarget(target));
                }
                other => panic!("expected a creature to copy, got {other:?}"),
            }
            next(&mut state);
            assert_eq!(on_the_stack(&state), [first]);
            state.step = Step::Untap;

            in_step(&mut state, |game| {
                let decision = run_until(game, |state, decision| match decision {
                    Decision::OrderTriggers { .. } => true,
                    Decision::CastSpellOrPass { .. } => on_the_stack(state) != [first],
                    _ => false,
                });
                // Without the fix the Staff's trigger is on the stack in the
                // untap step.
                assert_eq!((game.active_player, game.step), (player, Step::Upkeep));
                orders(decision, player, &[staff, delver]);
                assert!(game.stack.is_empty());
            });
            in_step(&mut state, |game| {
                act(game, Action::OrderTriggers(vec![1, 0]));
                to_the_main_phase(game, player);
                assert_eq!(game.objects.get(staff).counters.charge, 1);
            });
        }
    }
}

/// #1559. Whether it becomes day or night as a turn begins depends on the
/// spells cast by the player whose turn it was before (502.2). A turn that was
/// skipped is not a turn. Permanents with daybound or nightbound turn over at
/// once, before anything untaps (702.145), so Winter Orb's and Winter Moon's
/// choice is made with the new faces on the battlefield.
mod day_and_night_as_a_turn_begins {
    use super::skipped_untap_steps::{in_step, to_end_step, turn_of, upkeep_of, upkeeps, SEATS};
    use super::*;
    use mtg_kernel::event::CommittedEvent;
    use mtg_kernel::state::DayNightV1::{self, Day, Night};

    /// It is `time`, and every daybound permanent shows the face for it.
    pub(super) fn make_it(state: &mut GameState, time: DayNightV1) {
        state.day_night_v1 = Some(time);
        mtg_kernel::trigger::sba_fixed_point(state);
    }

    pub(super) fn shows(state: &GameState, werewolf: ObjectId, time: DayNightV1) {
        assert_eq!(state.day_night_v1, Some(time));
        let face = u8::from(time == Night);
        assert_eq!(state.objects.get(werewolf).v4.face_index, face, "{time:?}");
    }

    /// How often `werewolf` has turned over in this game.
    fn transforms(state: &GameState, werewolf: ObjectId) -> usize {
        state
            .engine
            .event_history
            .iter()
            .filter(|event| {
                matches!(event, CommittedEvent::Transformed { object, .. } if *object == werewolf)
            })
            .count()
    }

    /// `player` casts `spells` Sol Rings, one after the other.
    pub(super) fn cast_rings(state: &mut GameState, player: PlayerId, spells: u16) {
        for _ in 0..spells {
            let ring = put(state, player, "Sol Ring", Zone::Hand);
            run_until(state, priority_for(player));
            pool(state, player, &[], 1);
            act(state, Action::CastSpell(ring));
            settle(state);
        }
    }

    /// `player` casts `spells` Lightning Bolts at their opponent, whose turn
    /// it is.
    fn cast_bolts(state: &mut GameState, player: PlayerId, spells: u16) {
        let target = Target::Player(player.opponent());
        for _ in 0..spells {
            let bolt = put(state, player, "Lightning Bolt", Zone::Hand);
            run_until(state, priority_for(player));
            pool(state, player, &[ManaColor::R], 0);
            act(state, Action::CastSpell(bolt));
            match next(state) {
                Decision::ChooseTargets { legal_targets, .. } => {
                    assert!(legal_targets.contains(&target), "{legal_targets:?}");
                    act(state, Action::ChooseTarget(target));
                }
                other => panic!("expected the Bolt's target, got {other:?}"),
            }
            settle(state);
        }
    }

    /// `player` takes an extra turn after this one with Time Vault.
    fn takes_an_extra_turn(state: &mut GameState, player: PlayerId, vault: ObjectId) {
        run_until(state, priority_for(player));
        act(state, Action::ActivateAbility(vault, 0));
        settle(state);
        assert!(state.objects.get(vault).tapped);
        assert!(state.extra_turn_v1.is_some());
    }

    /// How play goes on after a player's turn. The opponent's turn comes next
    /// unless something is scheduled or skipped.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum After {
        /// The opponent's turn.
        Regular,
        /// An extra turn of the same player.
        Extra,
        /// The opponent skips their turn, so the same player has the next one.
        Skip,
        /// The opponent skips an extra turn, and then has their regular one.
        SkippedExtra,
    }

    /// By day or night, the player whose turn it is casts so many spells and
    /// their opponent so many. What it is in the next turn depends only on the
    /// first number.
    const CASES: [(DayNightV1, u16, u16, DayNightV1); 9] = [
        (Day, 0, 0, Night),
        (Day, 1, 0, Day),
        (Day, 2, 0, Day),
        (Day, 0, 2, Night),
        (Night, 0, 0, Night),
        (Night, 1, 0, Night),
        (Night, 2, 0, Day),
        (Night, 0, 2, Night),
        (Night, 1, 2, Night),
    ];

    /// Plays every case for both seats. With `stasis` the next untap step is
    /// skipped, and nothing changes.
    fn every_case(order: After, stasis: bool) {
        for owner in SEATS {
            for (before, own, theirs, after) in CASES {
                let other = owner.opponent();
                let case = (order, owner, before, own, theirs);
                let mut state = turn_of(owner);
                let vault_of = if order == After::Extra { owner } else { other };
                let vault = put(&mut state, vault_of, "Time Vault", Zone::Battlefield);
                let liberator = put(&mut state, owner, "Outland Liberator", Zone::Battlefield);
                if stasis {
                    put(&mut state, other, "Stasis", Zone::Battlefield);
                }
                make_it(&mut state, before);
                match order {
                    After::Regular => {}
                    After::Skip => state.objects.get_mut(vault).tapped = true,
                    After::Extra | After::SkippedExtra => {
                        takes_an_extra_turn(&mut state, vault_of, vault);
                    }
                }
                cast_rings(&mut state, owner, own);
                cast_bolts(&mut state, other, theirs);
                if order == After::Extra {
                    // Time Vault asks about the extra turn as well: take it.
                    run_until(&mut state, |_, decision| {
                        matches!(decision, Decision::ChooseEffectOption { .. })
                    });
                    act(&mut state, Action::ChooseEffectOption(1));
                }
                // Otherwise the routine answer is to skip the turn.
                to_end_step(&mut state, owner);
                let cast = |player: PlayerId| state.players[player.index()].spells_cast_this_turn;
                assert_eq!((cast(owner), cast(other)), (own, theirs), "{case:?}");
                shows(&state, liberator, before);
                let turned = transforms(&state, liberator);
                let begun = SEATS.map(|player| upkeeps(&state, player));
                let next_player = match order {
                    After::Extra | After::Skip => owner,
                    After::Regular | After::SkippedExtra => other,
                };
                let after = if stasis { before } else { after };

                in_step(&mut state, |game| {
                    run_until(game, upkeep_of(next_player));
                    for player in SEATS {
                        let expected = begun[player.index()] + usize::from(player == next_player);
                        assert_eq!(upkeeps(game, player), expected, "{case:?}");
                    }
                    if matches!(order, After::Skip | After::SkippedExtra) {
                        assert!(!game.objects.get(vault).tapped, "a turn was skipped");
                    }
                    assert_eq!(game.day_night_v1, Some(after), "{case:?}");
                    shows(game, liberator, after);
                    let expected = turned + usize::from(before != after);
                    assert_eq!(transforms(game, liberator), expected, "{case:?}");
                    for player in &game.players {
                        assert_eq!(player.spells_cast_this_turn, 0);
                    }
                });
            }
        }
    }

    #[test]
    fn a_regular_turn_looks_at_the_turn_before_it() {
        every_case(After::Regular, false);
    }

    #[test]
    fn an_extra_turn_looks_at_the_same_players_turn() {
        every_case(After::Extra, false);
    }

    /// Without the fix it looks at the player who skipped. In the second case
    /// they cast nothing, so it is night there instead of day.
    #[test]
    fn a_skipped_turn_does_not_count_as_the_turn_before() {
        every_case(After::Skip, false);
    }

    /// The same with an extra turn: without the fix the second case is night.
    #[test]
    fn a_skipped_extra_turn_does_not_count_either() {
        every_case(After::SkippedExtra, false);
    }

    /// `owner` takes an extra turn, and then the opponent skips their regular
    /// one. So `owner` has the next turn as well, and it looks at the extra
    /// turn, not at the player who skipped.
    #[test]
    fn an_extra_turn_before_a_skipped_one_counts() {
        for owner in SEATS {
            for (before, own, theirs, after) in CASES {
                let other = owner.opponent();
                let case = (owner, before, own, theirs);
                let mut state = turn_of(owner);
                let extra = put(&mut state, owner, "Time Vault", Zone::Battlefield);
                let skipped = put(&mut state, other, "Time Vault", Zone::Battlefield);
                state.objects.get_mut(skipped).tapped = true;
                let liberator = put(&mut state, owner, "Outland Liberator", Zone::Battlefield);
                let begun = SEATS.map(|player| upkeeps(&state, player));
                takes_an_extra_turn(&mut state, owner, extra);
                run_until(&mut state, |_, decision| {
                    matches!(decision, Decision::ChooseEffectOption { .. })
                });
                act(&mut state, Action::ChooseEffectOption(1));

                // The extra turn.
                run_until(&mut state, |state, decision| {
                    priority_for(owner)(state, decision) && state.step == Step::Main1
                });
                assert_eq!(state.active_player, owner);
                assert_eq!(upkeeps(&state, owner), begun[owner.index()] + 1);
                make_it(&mut state, before);
                cast_rings(&mut state, owner, own);
                cast_bolts(&mut state, other, theirs);
                // The routine answer is to skip the turn.
                to_end_step(&mut state, owner);
                let cast = |player: PlayerId| state.players[player.index()].spells_cast_this_turn;
                assert_eq!((cast(owner), cast(other)), (own, theirs), "{case:?}");
                let turned = transforms(&state, liberator);

                in_step(&mut state, |game| {
                    run_until(game, upkeep_of(owner));
                    assert!(!game.objects.get(skipped).tapped, "a turn was skipped");
                    assert_eq!(upkeeps(game, owner), begun[owner.index()] + 2, "{case:?}");
                    assert_eq!(upkeeps(game, other), begun[other.index()], "{case:?}");
                    // Without the fix this is what the other player's spells
                    // would make it.
                    assert_eq!(game.day_night_v1, Some(after), "{case:?}");
                    shows(game, liberator, after);
                    let expected = turned + usize::from(before != after);
                    assert_eq!(transforms(game, liberator), expected, "{case:?}");
                });
            }
        }
    }

    /// The turn after the skipped one has no untap step. It stays as it was.
    #[test]
    fn stasis_keeps_day_or_night_after_a_skipped_turn() {
        every_case(After::Skip, true);
    }

    /// Goes on to the choice of the one land that untaps for `player`, asked
    /// by `lock` in their untap step, with nothing waiting on the stack.
    pub(super) fn land_choice(state: &mut GameState, player: PlayerId, lock: ObjectId) {
        let decision = run_until(state, |_, decision| {
            matches!(decision, Decision::ChooseEffectOption { .. })
        });
        assert_eq!((state.active_player, state.step), (player, Step::Untap));
        assert!(
            matches!(
                decision,
                Decision::ChooseEffectOption { player: asked, source, option_count: 2 }
                    if asked == player && source == lock
            ),
            "{decision:?}"
        );
        assert!(state.stack.is_empty());
        assert!(state.engine.pending_triggers.is_empty());
    }

    /// Two tapped nonbasic lands, so that both locks ask about them.
    pub(super) fn two_tapped_lands(state: &mut GameState, player: PlayerId) -> [ObjectId; 2] {
        ["Ancient Tomb", "Wasteland"].map(|name| {
            let land = put(state, player, name, Zone::Battlefield);
            state.objects.get_mut(land).tapped = true;
            land
        })
    }

    /// The face of `object` in the public view at the current decision.
    fn public_face(state: &GameState, object: ObjectId) -> Value {
        let view = public_view(state);
        let sides = view["projection"]["battlefield"].as_array().unwrap();
        let card = sides
            .iter()
            .flat_map(|side| side.as_array().unwrap())
            .find(|card| card["stable"]["arena_id"] == object.0)
            .unwrap_or_else(|| panic!("{object:?} is not in {sides:?}"));
        card["face_index"].clone()
    }

    /// Both ways, for both seats: Outland Liberator has turned over, once,
    /// when `lock` asks its controller for a land. The game is reloaded at the
    /// choice, and nothing turns over again after it.
    fn faces_agree_at_the_choice(lock: &str) {
        for player in SEATS {
            for (before, spells, after) in [(Day, 0, Night), (Night, 2, Day), (Day, 1, Day)] {
                let other = player.opponent();
                let mut state = turn_of(other);
                let lock = put(&mut state, other, lock, Zone::Battlefield);
                let lands = two_tapped_lands(&mut state, player);
                let liberator = put(&mut state, player, "Outland Liberator", Zone::Battlefield);
                make_it(&mut state, before);
                cast_rings(&mut state, other, spells);
                to_end_step(&mut state, other);
                shows(&state, liberator, before);
                let expected = transforms(&state, liberator) + usize::from(before != after);

                in_step(&mut state, |game| {
                    land_choice(game, player, lock);
                    // Without the fix the old face still shows here.
                    shows(game, liberator, after);
                    assert_eq!(public_face(game, liberator), u8::from(after == Night));
                    assert_eq!(transforms(game, liberator), expected);
                    assert_eq!(game.players[other.index()].spells_cast_this_turn, 0);
                    for land in lands {
                        assert!(game.objects.get(land).tapped);
                    }
                });
                in_step(&mut state, |game| {
                    act(game, Action::ChooseEffectOption(1));
                    run_until(game, upkeep_of(player));
                    let tapped = lands.map(|land| game.objects.get(land).tapped);
                    assert_eq!(tapped, [true, false], "the chosen land");
                    shows(game, liberator, after);
                    assert_eq!(transforms(game, liberator), expected);
                });
            }
        }
    }

    #[test]
    fn faces_agree_at_winter_orbs_choice() {
        faces_agree_at_the_choice("Winter Orb");
    }

    #[cfg(feature = "popular-202612-fixtures")]
    #[test]
    fn popular_faces_agree_at_winter_moons_choice() {
        faces_agree_at_the_choice("Winter Moon");
    }

    /// With Stasis the step is skipped: no land is chosen, and nothing turns
    /// over.
    #[test]
    fn stasis_skips_the_land_choice_and_the_change() {
        for player in SEATS {
            let other = player.opponent();
            let mut state = turn_of(other);
            for lock in ["Winter Orb", "Stasis"] {
                put(&mut state, other, lock, Zone::Battlefield);
            }
            let lands = two_tapped_lands(&mut state, player);
            let liberator = put(&mut state, player, "Outland Liberator", Zone::Battlefield);
            make_it(&mut state, Day);
            to_end_step(&mut state, other);
            let turned = transforms(&state, liberator);
            in_step(&mut state, |game| {
                let decision = run_until(game, |state, decision| {
                    matches!(decision, Decision::ChooseEffectOption { .. })
                        || upkeep_of(player)(state, decision)
                });
                assert_eq!(game.step, Step::Upkeep, "{decision:?}");
                shows(game, liberator, Day);
                assert_eq!(transforms(game, liberator), turned);
                for land in lands {
                    assert!(game.objects.get(land).tapped);
                }
            });
        }
    }

    /// `player`'s opponent has two creatures for Brutal Cathar to choose from,
    /// so that a second trigger would ask as well.
    fn two_victims(state: &mut GameState, player: PlayerId) -> [ObjectId; 2] {
        ["Thraben Inspector", "Llanowar Elves"]
            .map(|name| put(state, player.opponent(), name, Zone::Battlefield))
    }

    /// Goes on from `player`'s untap step to their first main phase. Brutal
    /// Cathar triggers exactly once, in the upkeep, and exiles the first of
    /// `victims`.
    fn cathar_exiles_one(state: &mut GameState, player: PlayerId, victims: [ObjectId; 2]) {
        let decision = run_until(state, |state, decision| {
            matches!(decision, Decision::ChooseTargets { .. }) || upkeep_of(player)(state, decision)
        });
        // Nothing is put on the stack in an untap step (502.4).
        assert_eq!((state.active_player, state.step), (player, Step::Upkeep));
        let Decision::ChooseTargets { legal_targets, .. } = decision else {
            panic!("Brutal Cathar did not trigger");
        };
        assert_eq!(legal_targets.len(), 2, "{legal_targets:?}");
        for victim in victims {
            assert!(legal_targets.contains(&Target::Object(victim)));
        }
        act(state, Action::ChooseTarget(Target::Object(victims[0])));
        nothing_triggers_until_the_main_phase(state, player);
        assert_eq!(state.objects.get(victims[0]).zone, Zone::Exile);
        assert_eq!(state.objects.get(victims[1]).zone, Zone::Battlefield);
    }

    /// Goes on to `player`'s first main phase, and nothing asks for a target
    /// on the way.
    fn nothing_triggers_until_the_main_phase(state: &mut GameState, player: PlayerId) {
        let decision = run_until(state, |state, decision| {
            matches!(decision, Decision::ChooseTargets { .. })
                || (priority_for(player)(state, decision)
                    && state.active_player == player
                    && state.step == Step::Main1
                    && state.stack.is_empty())
        });
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{decision:?}"
        );
    }

    /// Brutal Cathar turns back to its front face before Winter Orb's choice.
    /// Its trigger waits for the upkeep. Without the fix the choice comes with
    /// the back face still showing.
    #[test]
    fn brutal_cathars_trigger_waits_for_the_upkeep() {
        for player in SEATS {
            let other = player.opponent();
            let mut state = turn_of(other);
            let orb = put(&mut state, other, "Winter Orb", Zone::Battlefield);
            let victims = two_victims(&mut state, player);
            two_tapped_lands(&mut state, player);
            let cathar = put(&mut state, player, "Brutal Cathar", Zone::Battlefield);
            make_it(&mut state, Night);
            cast_rings(&mut state, other, 2);
            to_end_step(&mut state, other);
            shows(&state, cathar, Night);
            in_step(&mut state, |game| {
                land_choice(game, player, orb);
                shows(game, cathar, Day);
            });
            in_step(&mut state, |game| {
                act(game, Action::ChooseEffectOption(0));
                cathar_exiles_one(game, player, victims);
                shows(game, cathar, Day);
            });
        }
    }

    /// At night `player` has Moonrage Brute, Delver of Secrets and an
    /// Undiscovered Paradise that returns in their next untap step. That step
    /// also makes it day. Nothing goes on the stack in it, so in the upkeep
    /// `player` puts Brutal Cathar's trigger and Delver's in order. No land
    /// choice is needed. With `after_a_skip` the turn before was their own, and
    /// the opponent skipped one in between.
    fn cathar_and_delver_wait_together(after_a_skip: bool) {
        for player in SEATS {
            let other = player.opponent();
            let before = if after_a_skip { player } else { other };
            let mut state = turn_of(before);
            let paradise = put(
                &mut state,
                player,
                "Undiscovered Paradise",
                Zone::Battlefield,
            );
            let [cathar, delver] = ["Brutal Cathar", "Delver of Secrets"]
                .map(|name| put(&mut state, player, name, Zone::Battlefield));
            let victims = two_victims(&mut state, player);
            if after_a_skip {
                let vault = put(&mut state, other, "Time Vault", Zone::Battlefield);
                state.objects.get_mut(vault).tapped = true;
            }
            make_it(&mut state, Night);
            cast_rings(&mut state, before, 2);
            run_until(&mut state, priority_for(player));
            act(
                &mut state,
                Action::ActivateManaAbilityChoice(paradise, ManaColor::R),
            );
            to_end_step(&mut state, before);
            shows(&state, cathar, Night);
            assert_eq!(state.objects.get(paradise).zone, Zone::Battlefield);
            let begun = upkeeps(&state, player);

            in_step(&mut state, |game| {
                let decision = run_until(game, |state, decision| {
                    matches!(
                        decision,
                        Decision::OrderTriggers { .. } | Decision::ChooseTargets { .. }
                    ) || upkeep_of(player)(state, decision)
                });
                assert_eq!(game.objects.get(paradise).zone, Zone::Hand);
                shows(game, cathar, Day);
                // Without the fix Brutal Cathar asks for its target in the
                // untap step.
                assert_eq!((game.active_player, game.step), (player, Step::Upkeep));
                assert_eq!(upkeeps(game, player), begun + 1);
                let Decision::OrderTriggers {
                    player: asked,
                    pending,
                } = decision
                else {
                    panic!("expected both triggers, got {decision:?}");
                };
                assert_eq!(asked, player);
                let sources = pending
                    .iter()
                    .map(|trigger| trigger.source)
                    .collect::<Vec<_>>();
                assert_eq!(sources.len(), 2, "{sources:?}");
                assert!(sources.contains(&cathar) && sources.contains(&delver));
            });
            in_step(&mut state, |game| {
                act(game, Action::OrderTriggers(vec![1, 0]));
                cathar_exiles_one(game, player, victims);
            });
        }
    }

    /// Two spells in the opponent's turn make it day. No turn is skipped.
    #[test]
    fn brutal_cathar_waits_when_undiscovered_paradise_returns() {
        cathar_and_delver_wait_together(false);
    }

    /// `player`'s own two spells make it day, because the turn in between was
    /// skipped.
    #[test]
    fn brutal_cathar_waits_when_paradise_returns_after_a_skipped_turn() {
        cathar_and_delver_wait_together(true);
    }

    /// Dress Down suppressed Painter's Servant's choice as it entered.
    /// Phasing in is no new entry (614.12a, 702.26d). Only Winter Orb asks
    /// a question during untap. Cathar and Delver wait together (502.4, 503.1a).
    #[test]
    fn painter_phases_in_without_a_color_and_cathar_waits_for_upkeep() {
        use super::triggers_from_the_untap_step::{choose_in_upkeep, on_the_stack, orders};

        for player in SEATS {
            let other = player.opponent();
            let mut state = turn_of(player);
            let orb = put(&mut state, other, "Winter Orb", Zone::Battlefield);
            let lands = two_tapped_lands(&mut state, player);
            let [cathar, delver] = ["Brutal Cathar", "Delver of Secrets"]
                .map(|name| put(&mut state, player, name, Zone::Battlefield));
            let victims = two_victims(&mut state, player);
            make_it(&mut state, Night);
            let dress = put(&mut state, other, "Dress Down", Zone::Hand);
            run_until(&mut state, priority_for(other));
            pool(&mut state, other, &[ManaColor::U], 1);
            act(&mut state, Action::CastSpell(dress));
            settle(&mut state);
            assert_eq!(state.objects.get(dress).zone, Zone::Battlefield);
            let painter = put(&mut state, player, "Painter's Servant", Zone::Hand);
            run_until(&mut state, priority_for(player));
            pool(&mut state, player, &[], 2);
            act(&mut state, Action::CastSpell(painter));
            settle(&mut state);
            assert_eq!(state.objects.get(painter).zone, Zone::Battlefield);
            assert_eq!(state.objects.get(painter).v4.chosen_color, None);
            let incarnation = state.objects.get(painter).zone_change_count;
            phase_out_with_gates(&mut state, player, painter);
            to_end_step(&mut state, player);
            assert_eq!(state.objects.get(dress).zone, Zone::Graveyard);

            run_until(&mut state, |state, decision| {
                priority_for(other)(state, decision)
                    && state.active_player == other
                    && state.step == Step::Main1
            });
            shows(&state, cathar, Night);
            cast_rings(&mut state, other, 2);
            to_end_step(&mut state, other);
            assert!(phased_out(&state, painter));

            let orb_choice = Decision::ChooseEffectOption {
                player,
                source: orb,
                option_count: 2,
            };
            in_step(&mut state, |game| {
                // Stop at the first decision, even a target or priority.
                let decision = run_until(game, |s, _| s.active_player == player);
                assert_eq!(game.step, Step::Untap, "{decision:?}");
                assert_eq!(decision, orb_choice, "only Winter Orb may ask during untap");
                assert!(game.stack.is_empty());
                let waiting = &game.engine.pending_triggers;
                assert!(waiting.iter().all(|t| t.targets.is_empty()));
                assert!(!phased_out(game, painter));
                let live = game.objects.get(painter);
                assert_eq!(live.zone, Zone::Battlefield);
                assert_eq!(live.zone_change_count, incarnation);
                assert_eq!(live.v4.chosen_color, None);
                shows(game, cathar, Day);
            });
            in_step(&mut state, |game| {
                assert_eq!(next(game), orb_choice);
                act(game, Action::ChooseEffectOption(1));
                let decision = next(game);
                assert_eq!(game.step, Step::Upkeep, "{decision:?}");
                assert_eq!(lands.map(|id| game.objects.get(id).tapped), [true, false]);
                assert_eq!(game.objects.get(painter).v4.chosen_color, None);
                assert!(game.stack.is_empty());
                let listed = orders(decision, player, &[cathar, delver]);
                let waiting = &game.engine.pending_triggers;
                assert!(waiting.iter().all(|t| t.targets.is_empty()));
                act(game, Action::OrderTriggers(vec![1, 0]));
                choose_in_upkeep(game, player, cathar, victims[0], victims[1]);
                let first = next(game);
                assert!(priority_for(player)(game, &first), "{first:?}");
                assert_eq!(game.step, Step::Upkeep);
                assert_eq!(on_the_stack(game), [listed[1], listed[0]]);

                // Delver may offer a reveal. Never answer a late color choice.
                run_until(game, |s, decision| {
                    assert_eq!(s.objects.get(painter).v4.chosen_color, None);
                    assert!(
                        !matches!(decision, Decision::ChooseEffectOption { source, .. }
                            if *source == painter),
                        "Painter asked for a color after phasing in"
                    );
                    assert!(!matches!(decision, Decision::ChooseTargets { .. }));
                    s.step == Step::Main1 && priority_for(player)(s, decision)
                });
                assert_eq!(game.objects.get(victims[0]).zone, Zone::Exile);
                assert_eq!(game.objects.get(victims[1]).zone, Zone::Battlefield);
            });
        }
    }

    /// It is `time` when `player`'s Brutal Cathar phases out. While it is away
    /// that changes, and the step in which it phases in changes it back. So it
    /// turns over as it phases in, and once more in the same step. One of the
    /// two is the turn to its front face, which triggers once.
    fn turns_over_twice_as_it_phases_in(time: DayNightV1) {
        for player in SEATS {
            for with_orb in [false, true] {
                let other = player.opponent();
                let (away, own, theirs) = match time {
                    Day => (Night, 0, 2),
                    Night => (Day, 2, 0),
                };
                let mut state = turn_of(player);
                let cathar = put(&mut state, player, "Brutal Cathar", Zone::Battlefield);
                make_it(&mut state, time);
                shows(&state, cathar, time);
                phase_out_with_gates(&mut state, player, cathar);
                settle(&mut state);
                cast_rings(&mut state, player, own);
                to_end_step(&mut state, player);
                run_until(&mut state, upkeep_of(other));
                assert_eq!(state.day_night_v1, Some(away));
                assert!(phased_out(&state, cathar));
                let face = state.objects.get(cathar).v4.face_index;
                assert_eq!(face, u8::from(time == Night), "nothing turns it over");

                let victims = two_victims(&mut state, player);
                let orb = with_orb.then(|| {
                    two_tapped_lands(&mut state, player);
                    put(&mut state, other, "Winter Orb", Zone::Battlefield)
                });
                run_until(&mut state, |state, decision| {
                    priority_for(other)(state, decision) && state.step == Step::Main1
                });
                cast_rings(&mut state, other, theirs);
                to_end_step(&mut state, other);
                let turned = transforms(&state, cathar);

                if let Some(orb) = orb {
                    in_step(&mut state, |game| {
                        land_choice(game, player, orb);
                        shows(game, cathar, time);
                        // Without the fix it has not turned over at all.
                        assert_eq!(transforms(game, cathar), turned + 2);
                    });
                    in_step(&mut state, |game| {
                        act(game, Action::ChooseEffectOption(0));
                        cathar_exiles_one(game, player, victims);
                    });
                } else {
                    in_step(&mut state, |game| cathar_exiles_one(game, player, victims));
                }
                shows(&state, cathar, time);
                assert_eq!(transforms(&state, cathar), turned + 2);
            }
        }
    }

    /// Front, back, front.
    #[test]
    fn brutal_cathar_turns_over_twice_as_it_phases_in() {
        turns_over_twice_as_it_phases_in(Day);
    }

    /// Back, front, back. It triggers although its back face shows again by
    /// the time the trigger goes on the stack.
    #[test]
    fn moonrage_brute_turns_over_twice_as_it_phases_in() {
        turns_over_twice_as_it_phases_in(Night);
    }

    /// Phasing in is not entering the battlefield, and nothing turns over
    /// here, so Brutal Cathar does not trigger.
    #[test]
    fn brutal_cathar_phases_in_without_a_trigger() {
        for player in SEATS {
            let other = player.opponent();
            let mut state = turn_of(player);
            let cathar = put(&mut state, player, "Brutal Cathar", Zone::Battlefield);
            make_it(&mut state, Day);
            two_victims(&mut state, player);
            phase_out_with_gates(&mut state, player, cathar);
            settle(&mut state);
            cast_rings(&mut state, player, 1);
            to_end_step(&mut state, player);
            run_until(&mut state, |state, decision| {
                priority_for(other)(state, decision)
                    && state.active_player == other
                    && state.step == Step::Main1
            });
            cast_rings(&mut state, other, 1);
            to_end_step(&mut state, other);
            assert!(phased_out(&state, cathar));
            let turned = transforms(&state, cathar);
            in_step(&mut state, |game| {
                nothing_triggers_until_the_main_phase(game, player);
                assert_eq!(game.objects.get(cathar).zone, Zone::Battlefield);
                shows(game, cathar, Day);
                assert_eq!(transforms(game, cathar), turned);
            });
        }
    }

    /// Moonrage Brute turns to its front face, leaves and comes back, all by
    /// hand and before anything looks for triggers. It is night, so it comes
    /// back with its back face up. The new permanent never turned over, and it
    /// does not trigger for the old one.
    #[test]
    fn a_new_permanent_does_not_trigger_for_the_old_one() {
        for player in SEATS {
            let mut state = turn_of(player);
            let cathar = put(&mut state, player, "Brutal Cathar", Zone::Battlefield);
            two_victims(&mut state, player);
            make_it(&mut state, Night);
            settle(&mut state);
            shows(&state, cathar, Night);
            let old = tidebinder_incarnation(&state, cathar);
            for event in [
                ProposedEvent::transform_in_place(cathar, 0),
                ProposedEvent::zone_change(cathar, Zone::Exile),
                ProposedEvent::zone_change(cathar, Zone::Battlefield),
            ] {
                propose_and_commit(&mut state, event);
            }
            assert_ne!(tidebinder_incarnation(&state, cathar), old);
            shows(&state, cathar, Night);
            let decision = next(&mut state);
            assert!(
                matches!(decision, Decision::CastSpellOrPass { .. }),
                "{decision:?}"
            );
            assert!(state.stack.is_empty());
        }
    }
}

/// Spells with "mana value X or less" check the event in which they targeted
/// a permanent. If it is no longer there, they also want the event in which
/// it left. A permanent that phased out has none, because phasing is not a
/// zone change (702.26d). It is an illegal target all the same (702.26b,
/// 608.2b).
mod x_spells {
    use super::*;

    type Spell = (&'static str, &'static [ManaColor], u8);

    /// Each with exactly the mana for X = 1, the mana value of Llanowar Elves.
    const DOMINATE: Spell = ("Dominate", &[ManaColor::U, ManaColor::U], 2);
    const TWILIGHT: Spell = ("Blue Sun's Twilight", &[ManaColor::U, ManaColor::U], 1);
    const COMMAND: Spell = ("Kozilek's Command", &[ManaColor::C, ManaColor::C], 1);

    /// `caster`'s first main phase. The other player has Llanowar Elves.
    fn against_elves(caster: PlayerId) -> (GameState, ObjectId) {
        let mut state = game(true);
        state.active_player = caster;
        state.priority_player = caster;
        let elves = put(
            &mut state,
            caster.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        (state, elves)
    }

    /// `player` casts `spell` at `targets`. Returns it once it waits on the
    /// stack.
    fn cast(
        state: &mut GameState,
        player: PlayerId,
        (name, colored, colorless): Spell,
        targets: &[Target],
    ) -> ObjectId {
        let spell = put(state, player, name, Zone::Hand);
        run_until(state, priority_for(player));
        pool(state, player, colored, colorless);
        act(state, Action::CastSpell(spell));
        let mut targets = targets.iter();
        loop {
            let action = match next(state) {
                Decision::CastSpellOrPass { .. } => break,
                // Create Eldrazi Spawn, and exile a creature.
                Decision::ChooseSpellMode { .. } => Action::ChooseSpellMode(1),
                Decision::ChooseTargets { legal_targets, .. } => {
                    let target = *targets.next().unwrap();
                    assert!(legal_targets.contains(&target), "{name}: {legal_targets:?}");
                    Action::ChooseTarget(target)
                }
                other => panic!("{name}: {other:?}"),
            };
            act(state, action);
        }
        assert!(targets.next().is_none(), "{name}");
        assert_eq!(state.objects.get(spell).zone, Zone::Stack);
        spell
    }

    /// `player` answers the one waiting spell with `spell` at `object`, which
    /// is in `zone` afterwards.
    fn respond(
        state: &mut GameState,
        player: PlayerId,
        spell: Spell,
        object: ObjectId,
        zone: Zone,
    ) {
        let answer = cast(state, player, spell, &[Target::Object(object)]);
        run_until(state, |state, decision| {
            matches!(decision, Decision::CastSpellOrPass { .. })
                && state.stack.len() == 1
                && state.objects.get(answer).zone != Zone::Stack
        });
        assert_eq!(state.objects.get(object).zone, zone, "{}", spell.0);
    }

    fn reload(state: &GameState) -> GameState {
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
    }

    fn assert_in_play(state: &GameState, object: ObjectId, player: PlayerId, count: u32) {
        let live = state.objects.get(object);
        assert_eq!(
            (live.zone, live.controller, live.zone_change_count),
            (Zone::Battlefield, player, count)
        );
        assert!(state.players[player.index()].battlefield.contains(&object));
    }

    /// The Elves phase out in response, and the spell does nothing. They come
    /// back as the same permanent in their controller's next untap step, and
    /// the same kind of spell can take them then.
    #[test]
    fn issue1787_an_x_spell_does_nothing_to_a_creature_that_phased_out() {
        for caster in [P0, P1] {
            for spell in [DOMINATE, TWILIGHT] {
                let at = format!("{}, {caster:?}", spell.0);
                let owner = caster.opponent();
                let (mut state, elves) = against_elves(caster);
                let count = state.objects.get(elves).zone_change_count;
                let waiting = cast(&mut state, caster, spell, &[Target::Object(elves)]);
                phase_out_with_gates(&mut state, owner, elves);
                assert_eq!(state.stack.len(), 1, "{at}");
                let seen = public_view(&state);
                assert_eq!(
                    seen["projection"]["stack"][0]["targets"][0]["object"],
                    battlefield_ref(&state, elves),
                    "{at}"
                );

                for mut state in [reload(&state), state] {
                    settle(&mut state);
                    assert_eq!(state.objects.get(waiting).zone, Zone::Graveyard, "{at}");
                    assert!(phased_out(&state, elves), "{at}");
                    to_main_of(&mut state, owner);
                    assert_in_play(&state, elves, owner, count);

                    to_main_of(&mut state, caster);
                    cast(&mut state, caster, spell, &[Target::Object(elves)]);
                    settle(&mut state);
                    assert_in_play(&state, elves, caster, count);
                }
            }
        }
    }

    /// March of Otherworldly Light uses the same bound on its target's mana
    /// value, and does nothing to a phased-out creature either.
    #[cfg(feature = "popular-202612-fixtures")]
    #[test]
    fn issue1787_popular_march_does_nothing_to_a_creature_that_phased_out() {
        let march: Spell = ("March of Otherworldly Light", &[ManaColor::W], 1);
        for caster in [P0, P1] {
            let owner = caster.opponent();
            let (mut state, elves) = against_elves(caster);
            let count = state.objects.get(elves).zone_change_count;
            let waiting = cast(&mut state, caster, march, &[Target::Object(elves)]);
            phase_out_with_gates(&mut state, owner, elves);

            for mut state in [reload(&state), state] {
                settle(&mut state);
                assert_eq!(state.objects.get(waiting).zone, Zone::Graveyard);
                assert!(phased_out(&state, elves), "{caster:?}");
                to_main_of(&mut state, owner);
                assert_in_play(&state, elves, owner, count);
            }
        }
    }

    /// Only the creature is an illegal target, so Kozilek's Command still
    /// creates its Eldrazi Spawn (608.2b).
    #[test]
    fn issue1787_kozileks_command_still_does_its_other_mode() {
        for caster in [P0, P1] {
            let owner = caster.opponent();
            let (mut state, elves) = against_elves(caster);
            let count = state.objects.get(elves).zone_change_count;
            let targets = [Target::Player(caster), Target::Object(elves)];
            let command = cast(&mut state, caster, COMMAND, &targets);
            phase_out_with_gates(&mut state, owner, elves);

            for mut state in [reload(&state), state] {
                settle(&mut state);
                assert_eq!(state.objects.get(command).zone, Zone::Graveyard);
                let spawn = id("Eldrazi Spawn Token");
                let created = state.players[caster.index()]
                    .battlefield
                    .iter()
                    .filter(|&&object| state.objects.get(object).card_def == spawn)
                    .count();
                assert_eq!(created, 1, "{caster:?}");
                assert!(phased_out(&state, elves), "{caster:?}");
                to_main_of(&mut state, owner);
                assert_in_play(&state, elves, owner, count);
            }
        }
    }

    /// A creature that really left stays an illegal target. That also holds
    /// for the new permanent it became, on the battlefield or phased out
    /// (400.7).
    #[test]
    fn issue1787_an_x_spell_still_ignores_a_creature_that_left() {
        let blink: Spell = ("Ephemerate", &[ManaColor::W], 0);
        let exile: Spell = ("Swords to Plowshares", &[ManaColor::W], 0);
        let bounce: Spell = ("Chain of Vapor", &[ManaColor::U], 0);
        for caster in [P0, P1] {
            let owner = caster.opponent();
            for (answer, zone, phases) in [
                (blink, Zone::Battlefield, false),
                (blink, Zone::Battlefield, true),
                (exile, Zone::Exile, false),
                (bounce, Zone::Hand, false),
            ] {
                let (mut state, elves) = against_elves(caster);
                let waiting = cast(&mut state, caster, DOMINATE, &[Target::Object(elves)]);
                let targeted = state.objects.get(elves).zone_change_count;
                respond(&mut state, owner, answer, elves, zone);
                let count = state.objects.get(elves).zone_change_count;
                assert!(count > targeted);
                if phases {
                    phase_out_with_gates(&mut state, owner, elves);
                }
                settle(&mut state);
                assert_eq!(state.objects.get(waiting).zone, Zone::Graveyard);
                assert_eq!(phased_out(&state, elves), phases);
                if phases {
                    // Checked before Ephemerate rebounds and can blink them
                    // again.
                    run_until(&mut state, |state, _| !phased_out(state, elves));
                }
                if zone == Zone::Battlefield {
                    assert_in_play(&state, elves, owner, count);
                } else {
                    assert_eq!(state.objects.get(elves).zone, zone);
                }
            }
        }
    }
}
