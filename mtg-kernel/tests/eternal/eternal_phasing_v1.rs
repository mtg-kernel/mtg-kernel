//! Phasing (702.26) with Talon Gates of Madara (#946): a phased-out permanent
//! keeps its battlefield incarnation (702.26d) but is treated as though it
//! does not exist (702.26b). Stack items whose source or target phased out,
//! permanents with Auras and Equipment (indirect phasing, 702.26g), linked
//! exile, last known information and the schema 5 public record
//! (`phased_out`) are followed through real engine play. So is an effect
//! that lasts "for as long as" a permanent remains on the battlefield
//! (Tishana's Tidebinder, #1214): it ends for good when that permanent
//! phases out (702.26f, 611.2b).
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

/// `player` casts Lightning Bolt at `creature` at their next priority and it
/// dies: an ordinary departure from the battlefield.
fn tidebinder_bolted(state: &mut GameState, player: PlayerId, creature: ObjectId) {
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
