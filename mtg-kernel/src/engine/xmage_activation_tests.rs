//! Four public XMage projections. No sampled deal or future game record enters this fixture.
use super::*;
use crate::{
    policy_observation_v6::tests::ready_state,
    policy_surface_v5::LimitedAppendixV1,
    rl::{self, ActionSemanticV1, PlayerSeatV1, TargetRefV1},
    rl_session::{FastActorSessionV1, KaitoSessionV75},
};
use serde_json::{json, Value};

const P: PlayerId = PlayerId::P0;
const Q: PlayerId = PlayerId::P1;

fn session(s: &GameState) -> KaitoSessionV75 {
    KaitoSessionV75::from_session(FastActorSessionV1::from_kaito_v75_fixture_state_scoped(
        s.clone(),
        LimitedAppendixV1::FullPool,
    ))
    .unwrap()
}

fn frame(s: &GameState) -> Value {
    let native = session(s);
    let decision = native.decision_v75().unwrap();
    let view = &decision.observation().common.common;
    let public = &view.projection.surface;
    assert_eq!(view.acting_player, PlayerSeatV1::P0);
    assert_eq!(public.phase, rl::ZoneIndependentStepV1::Main1);
    assert_eq!(public.active_player, PlayerSeatV1::P0);
    assert_eq!(public.priority_player, PlayerSeatV1::P0);
    assert_eq!(public.mana_pools, [[0; 6]; 2]);
    assert!(public.exile.is_empty());
    assert!(view.known_hand_cards[1].is_empty());
    assert!(view.known_library_cards.iter().all(Vec::is_empty));
    let mut own = view
        .own_hand
        .iter()
        .map(|c| &c.card_name)
        .collect::<Vec<_>>();
    own.sort_unstable();
    let mut attachments = vec![];
    let players = [0, 1].map(|i| {
        let mut board = vec![];
        for c in &public.battlefield[i] {
            let stats = &c.characteristics;
            board.push((&c.card_name, c.tapped, stats.effective_power, stats.effective_toughness));
            for id in &c.attachments {
                let aura = public.battlefield.iter().flatten()
                    .find(|a| a.stable.arena_id == *id).unwrap();
                attachments.push(json!([[aura.stable.controller, aura.card_name],
                                        [c.stable.controller, c.card_name]]));
            }
        }
        board.sort_unstable();
        let mut graveyard = public.graveyards[i].iter().map(|c| &c.card_name).collect::<Vec<_>>();
        graveyard.sort_unstable();
        json!({"life":public.life_totals[i], "hand_count":public.hand_counts[i],
               "library_count":public.library_counts[i], "graveyard":graveyard, "battlefield":board})
    });

    // Spellbench puts the pending announcement on the visible stack. In the
    // engine it remains separate until the actor commits a target and pays.
    let pending = rl::spellbench_pending_activation_public_v2(s, P).unwrap();
    let mut stack = vec![];
    for item in public
        .stack
        .iter()
        .chain(pending.iter().map(|(_, item)| item))
    {
        assert_eq!(item.controller, PlayerSeatV1::P0);
        let targets = item
            .targets
            .iter()
            .map(|target| {
                let TargetRefV1::Object { object } = target else {
                    panic!("non-permanent target")
                };
                assert!(public
                    .battlefield
                    .iter()
                    .flatten()
                    .any(|c| c.stable == *object));
                (object.controller, rl::card_name(object.card_db_id))
            })
            .collect::<Vec<_>>();
        stack.push(json!([
            item.stack_item_kind,
            rl::card_name(item.source.card_db_id),
            targets
        ]));
    }
    json!({"own_hand":own,"players":players,"attachments":attachments,"stack":stack})
}

fn pass_pair(s: &mut GameState) {
    for actor in [P, Q] {
        priority(s, actor);
        issue_and_step_for_test(s, Action::Pass).unwrap();
    }
    priority(s, P);
}

fn prefix(hidden: &str, expected: &Value) -> (GameState, [ObjectId; 3], ObjectId) {
    let mut s = ready_state();
    FastActorSessionV1::enable_limited_native_modes_v1(&mut s, LimitedAppendixV1::FullPool);
    let first = put(&mut s, P, "Island", Zone::Battlefield);
    let host = put(&mut s, P, "Mountain", Zone::Battlefield);
    let second = put(&mut s, P, "Island", Zone::Battlefield);
    moon(&mut s, P, host);
    // Stage an earlier turn's enchanted land, before either prowess creature.
    // Everything from the Distraction cast onward uses the ordinary rules.
    for land in [first, host, second] {
        s.objects.get_mut(land).tapped = false;
    }
    let source = put(&mut s, P, "Heartfire Immolator", Zone::Battlefield);
    let cliffs = put(&mut s, P, "Swiftwater Cliffs", Zone::Battlefield);
    put(&mut s, P, "Island", Zone::Battlefield);
    let sailor = put(&mut s, Q, "Spectral Sailor", Zone::Battlefield);
    for name in ["Island", "Swiftwater Cliffs", "Mountain"] {
        let land = put(&mut s, Q, name, Zone::Battlefield);
        s.objects.get_mut(land).tapped = name != "Mountain";
    }
    s.players[0].life = 21;
    s.players[1].life = 16;
    put(&mut s, P, "Essence Scatter", Zone::Graveyard);
    put(&mut s, Q, "Drakuseth, Maw of Flames", Zone::Graveyard);
    put(&mut s, Q, "Brineborn Cutthroat", Zone::Graveyard);
    put(&mut s, P, "Island", Zone::Hand);
    put(&mut s, P, "Tolarian Terror", Zone::Hand);
    let spell = put(&mut s, P, "Fleeting Distraction", Zone::Hand);
    let adept = put(&mut s, P, "Elementalist Adept", Zone::Library);
    for _ in 0..5 {
        put(&mut s, Q, hidden, Zone::Hand);
    }
    for (owner, count) in [(P, 28), (Q, 29)] {
        for _ in 0..count {
            put(&mut s, owner, hidden, Zone::Library);
        }
    }

    issue_and_step_for_test(&mut s, Action::ActivateManaAbility(first)).unwrap();
    issue_and_step_for_test(&mut s, Action::CastSpell(spell)).unwrap();
    issue_and_step_for_test(&mut s, Action::ChooseTarget(Target::Object(sailor))).unwrap();
    priority(&mut s, P);
    assert_eq!(frame(&s), expected[0]);
    pass_pair(&mut s);
    assert_eq!(frame(&s), expected[1]);
    pass_pair(&mut s);
    assert_eq!(frame(&s), expected[2]);

    // The Moon grants colorless. Spend it and U on the newly drawn Adept.
    for land in [host, second] {
        issue_and_step_for_test(&mut s, Action::ActivateManaAbility(land)).unwrap();
    }
    issue_and_step_for_test(&mut s, Action::CastSpell(adept)).unwrap();
    pass_pair(&mut s);
    s.engine.spellbench_neutral_v1.choices = true;
    issue_and_step_for_test(&mut s, Action::ActivateAbility(source, 0)).unwrap();
    let Decision::ChooseTargets {
        player: P,
        spell: producer,
        remaining: 1,
        legal_targets,
        can_finish: false,
    } = next(&mut s)
    else {
        panic!("expected one mandatory target")
    };
    assert_eq!(producer, source);
    let targets = [source, adept, sailor];
    assert_eq!(legal_targets, targets.map(Target::Object));
    assert!(s.stack.is_empty());
    assert!(!s.objects.get(cliffs).tapped);
    assert_eq!(frame(&s), expected[3]);
    (s, targets, cliffs)
}

#[test]
fn xmage_activation_views_targets_and_kernel_continuations() {
    let expected: Value = serde_json::from_str(include_str!(
        "../../../data/paper_v1/xmage_activation_v1.json"
    ))
    .unwrap();
    let mut previous = None;
    for hidden in ["Island", "Mountain"] {
        let (s, targets, cliffs) = prefix(hidden, &expected["frames"]);
        let source = targets[0];
        let native = session(&s);
        let d = native.decision_v75().unwrap();
        let announced = rl::spellbench_pending_activation_public_v2(&s, P)
            .unwrap()
            .unwrap()
            .1;
        assert_eq!(announced.source.arena_id, source.0);
        let board = &d.observation().common.common.projection.surface.battlefield;
        let mut rows = vec![];
        for action in d.actions() {
            let ActionSemanticV1::ChooseTarget {
                actor: PlayerSeatV1::P0,
                source: producer,
                remaining: 1,
                target: TargetRefV1::Object { object },
            } = action
            else {
                panic!("unexpected action {action:?}")
            };
            assert_eq!(producer, &announced.source);
            assert!(board.iter().flatten().any(|c| c.stable == *object));
            rows.push((object.controller, rl::card_name(object.card_db_id)));
        }
        assert_eq!(json!(rows), expected["targets"]);
        if let Some((prior, actions)) = previous.take() {
            assert_ne!(prior, s.state_hash());
            assert_eq!(actions, d.actions());
        }
        previous = Some((s.state_hash(), d.actions().to_vec()));

        for (i, target) in targets.into_iter().enumerate() {
            let mut branch = session(&s);
            let decision = branch.decision_v75().unwrap();
            branch.step_v75(&decision, i as u32).unwrap();
            let mut committed = branch.fixture_state_v75().clone();
            assert_eq!(committed.objects.get(source).zone, Zone::Graveyard);
            assert!(committed.objects.get(cliffs).tapped);
            assert_eq!(committed.players[0].mana_pool, [0; 6]);
            assert_eq!(committed.stack.len(), 1);
            assert_eq!(committed.stack[0].targets, [Target::Object(target)]);
            assert!(committed
                .engine
                .event_history
                .iter()
                .any(|event| matches!(event,
                CommittedEvent::SourcePowerActivationCommittedV1 {item, power:3, toughness:3,..}
                    if item.source == source)));
            let mut replay = restore(&s);
            issue_and_step_for_test(&mut replay, Action::ChooseTarget(Target::Object(target)))
                .unwrap();
            finish(&mut replay);
            finish(&mut committed);
            assert_eq!(committed, replay);
            for creature in targets {
                let expected_zone = if creature == source || creature == target {
                    Zone::Graveyard
                } else {
                    Zone::Battlefield
                };
                assert_eq!(committed.objects.get(creature).zone, expected_zone);
            }
        }
    }
}
