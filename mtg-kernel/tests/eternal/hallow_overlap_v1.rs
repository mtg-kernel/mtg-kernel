//! CR 616.1 and Hallow: the affected player or permanent's controller chooses prevention.
#![cfg(feature = "eternal-fixtures")]

use mtg_kernel::card_def::{card_id_by_name, CARD_DEFS};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::event::{propose_and_commit, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
use mtg_kernel::rl::{
    observe_policy_v5, policy_legal_action_candidates_v5, ActionSemanticV1, CardStableRefV1,
    TargetRefV1,
};
use mtg_kernel::state::{GameState, Step, Target, Zone};

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];

fn board(active: PlayerId) -> GameState {
    board_with(
        active,
        [
            "Lightning Bolt",
            "Crypt Rats",
            "Mogg Fanatic",
            "Ephemerate",
            "Hallow",
            "Hallow",
            "Plains",
            "Plains",
        ],
    )
}

/// `active`'s first main phase. Both libraries hold `deck`.
fn board_with<const N: usize>(active: PlayerId, deck: [&str; N]) -> GameState {
    let deck = deck.map(|name| card_id_by_name(name).unwrap());
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &deck,
        &deck,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x48414C4C,
        active,
    );
    state.step = Step::Main1;
    state
}

fn give(state: &mut GameState, seat: PlayerId, name: &str) -> ObjectId {
    let card = card_id_by_name(name).unwrap();
    let object = *state.players[seat.index()]
        .library
        .iter()
        .find(|&&id| state.objects.get(id).card_def == card)
        .unwrap();
    propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Hand));
    assert_eq!(state.objects.get(object).zone, Zone::Hand);
    object
}

fn act(state: &mut GameState, action: Action) {
    engine::step(state, action).unwrap();
}

fn cast(state: &mut GameState, caster: PlayerId, name: &str, target: Option<Target>) -> ObjectId {
    let spell = give(state, caster, name);
    let Decision::CastSpellOrPass {
        player,
        castable_spells,
        ..
    } = engine::advance_until_decision(state)
    else {
        panic!("expected priority before casting {name}")
    };
    assert_eq!(player, caster);
    assert!(castable_spells.contains(&spell), "{name} is not castable");
    act(state, Action::CastSpell(spell));
    if let Some(target) = target {
        match engine::advance_until_decision(state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&target));
                act(state, Action::ChooseTarget(target));
            }
            Decision::ChooseEffectTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&target));
                act(state, Action::ChooseEffectTarget(target));
            }
            decision => panic!("expected target of {name}, got {decision:?}"),
        }
    }
    spell
}

fn pass(state: &mut GameState, expected: PlayerId) {
    let Decision::CastSpellOrPass { player, .. } = engine::advance_until_decision(state) else {
        panic!("expected priority")
    };
    assert_eq!(player, expected);
    act(state, Action::Pass);
}

fn shields(state: &mut GameState, source: ObjectId, casters: &[PlayerId]) {
    for &caster in casters {
        let holder = state.priority_player;
        if holder != caster {
            pass(state, holder);
        }
        state.players[caster.index()].mana_pool[ManaColor::W.pool_index()] += 1;
        cast(state, caster, "Hallow", Some(Target::Object(source)));
    }
}

fn settle(state: &mut GameState, mut choice: impl FnMut(&mut GameState, Decision)) {
    for _ in 0..80 {
        match engine::advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return,
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            decision @ Decision::ChooseEffectTargets { .. } => choice(state, decision),
            other => panic!("unexpected decision {other:?}"),
        }
    }
    panic!("stack did not settle");
}

fn choose(
    state: &mut GameState,
    decision: Decision,
    source: ObjectId,
    recipient: PlayerId,
    beneficiary: PlayerId,
) {
    let Decision::ChooseEffectTargets {
        player,
        source: actual_source,
        selected_count: 0,
        min_targets: 1,
        max_targets: 1,
        can_finish: false,
        legal_targets,
    } = decision
    else {
        panic!("expected one mandatory prevention choice")
    };
    assert_eq!((player, actual_source), (recipient, source));
    assert_eq!(legal_targets, SEATS.map(Target::Player));
    // Restore at the pending choice and submit the public schema-5 action on the restored state.
    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(restored.state_hash(), state.state_hash());
    let mut restored_surface = PolicySurfaceV5::new();
    let restored_decision = restored_surface.next_decision(&mut restored).unwrap();
    let mut surface = PolicySurfaceV5::new();
    let live_decision = surface.next_decision(state).unwrap();
    let observation = observe_policy_v5(state, &surface, player, 0, 0, 0, 1).unwrap();
    assert_eq!(observation.schema_version, 5);
    assert_eq!(observation.acting_player, player.into());
    assert_eq!(
        observation,
        observe_policy_v5(&restored, &restored_surface, player, 0, 0, 0, 1).unwrap()
    );
    let live = policy_legal_action_candidates_v5(&live_decision, &surface, state).unwrap();
    let replay =
        policy_legal_action_candidates_v5(&restored_decision, &restored_surface, &restored)
            .unwrap();
    assert_eq!(live.len(), 2);
    assert_eq!(replay.len(), 2);
    for ((original, restored), seat) in live.iter().zip(&replay).zip(SEATS) {
        assert_eq!(original.record, restored.record);
        assert_eq!(original.record.schema_version, 5);
        let ActionSemanticV1::ChooseEffectTarget {
            actor,
            source: reference,
            target: TargetRefV1::Player { player: target },
            selected_count: 0,
            min_targets: 1,
            max_targets: 1,
        } = &original.record.semantic
        else {
            panic!("expected a public seat target")
        };
        assert_eq!(*actor, recipient.into());
        assert_eq!(reference.arena_id, source.0);
        assert_eq!(*target, seat.into());
    }
    restored_surface
        .apply(
            &mut restored,
            replay[beneficiary.index()].policy_action.clone(),
        )
        .unwrap();
    act(
        state,
        Action::ChooseEffectTarget(Target::Player(beneficiary)),
    );
    assert_eq!(state.state_hash(), restored.state_hash());
}

fn bolt(active: PlayerId, target: PlayerId, controllers: &[PlayerId]) -> (GameState, ObjectId) {
    let mut state = board(active);
    state.players[active.index()].mana_pool[ManaColor::R.pool_index()] = 1;
    let source = cast(
        &mut state,
        active,
        "Lightning Bolt",
        Some(Target::Player(target)),
    );
    shields(&mut state, source, controllers);
    (state, source)
}

#[test]
fn opposing_hallows_allow_either_beneficiary_on_bolt_and_restore_the_choice() {
    for active in SEATS {
        for target in SEATS {
            for beneficiary in SEATS {
                let (mut state, source) = bolt(active, target, &[active, active.opponent()]);
                let mut count = 0;
                settle(&mut state, |state, decision| {
                    choose(state, decision, source, target, beneficiary);
                    count += 1;
                });
                assert_eq!(count, 1);
                assert_eq!(state.players[beneficiary.index()].life, 23);
                assert_eq!(state.players[beneficiary.opponent().index()].life, 20);
            }
        }
    }
}

#[test]
fn no_prevention_menu_for_zero_one_or_two_identical_beneficiaries() {
    for active in SEATS {
        let other = active.opponent();
        for count in 0..=2 {
            let (mut state, _) = bolt(active, other, &[active; 2][..count]);
            settle(&mut state, |_, decision| {
                panic!("unexpected prevention menu {decision:?}")
            });
            assert_eq!(
                state.players[active.index()].life,
                if count == 0 { 20 } else { 23 }
            );
            assert_eq!(
                state.players[other.index()].life,
                if count == 0 { 17 } else { 20 }
            );
            let bytes = serde_json::to_vec(&state).unwrap();
            let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert!(value
                .pointer("/engine/linked_aura_operation_v1/pending_hallow_v1")
                .is_none());
            let restored: GameState = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(restored.state_hash(), state.state_hash());
            assert_eq!(serde_json::to_vec(&restored).unwrap(), bytes);
        }
    }
}

#[test]
fn restored_hallow_checkpoint_rejects_a_changed_affected_player() {
    for active in SEATS {
        let target = active.opponent();
        let (mut state, source) = bolt(active, target, &[active, target]);
        let mut count = 0;
        settle(&mut state, |state, decision| {
            let mut value = serde_json::to_value(&*state).unwrap();
            value["engine"]["linked_aura_operation_v1"]["pending_hallow_v1"]["choice"]["chooser"] =
                serde_json::to_value(active).unwrap();
            let mut tampered: GameState = serde_json::from_value(value).unwrap();
            let before = serde_json::to_vec(&tampered).unwrap();
            let mut advanced = tampered.clone();
            assert!(matches!(
                engine::advance_until_decision(&mut advanced),
                Decision::Halted {
                    mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation,
                    source: ObjectId(0),
                }
            ));
            assert_eq!(
                advanced.engine.halted.take(),
                Some((
                    engine::UnsupportedMechanic::InvalidEffectContinuation,
                    ObjectId(0)
                ))
            );
            assert_eq!(serde_json::to_vec(&advanced).unwrap(), before);
            assert!(engine::step(
                &mut tampered,
                Action::ChooseEffectTarget(Target::Player(active))
            )
            .is_err());
            assert_eq!(serde_json::to_vec(&tampered).unwrap(), before);
            choose(state, decision, source, target, target);
            count += 1;
        });
        assert_eq!(count, 1);
        assert_eq!(state.players[target.index()].life, 23);
    }
}

#[test]
fn opposing_hallows_follow_a_sacrificed_source_but_exclude_its_blinked_incarnation() {
    for active in SEATS {
        for blink in [false, true] {
            let other = active.opponent();
            let mut state = board(active);
            state.players[active.index()].mana_pool[ManaColor::R.pool_index()] = 1;
            let fanatic = cast(&mut state, active, "Mogg Fanatic", None);
            shields(&mut state, fanatic, &[active, other]);
            settle(&mut state, |_, decision| {
                panic!("unexpected entry choice {decision:?}")
            });
            assert_eq!(state.objects.get(fanatic).zone, Zone::Battlefield);
            let original = state.objects.get(fanatic).zone_change_count;
            if blink {
                state.players[active.index()].mana_pool[ManaColor::W.pool_index()] += 1;
                cast(
                    &mut state,
                    active,
                    "Ephemerate",
                    Some(Target::Object(fanatic)),
                );
                settle(&mut state, |_, decision| {
                    panic!("unexpected blink choice {decision:?}")
                });
                assert!(state.objects.get(fanatic).zone_change_count > original);
            }
            let Decision::CastSpellOrPass {
                player,
                activatable_abilities,
                ..
            } = engine::advance_until_decision(&mut state)
            else {
                panic!("expected Fanatic priority");
            };
            assert_eq!(player, active);
            assert!(activatable_abilities.contains(&(fanatic, 0)));
            act(&mut state, Action::ActivateAbility(fanatic, 0));
            let Decision::ChooseTargets { legal_targets, .. } =
                engine::advance_until_decision(&mut state)
            else {
                panic!("expected Fanatic target");
            };
            assert!(legal_targets.contains(&Target::Player(other)));
            act(&mut state, Action::ChooseTarget(Target::Player(other)));
            // Finalizing the announcement commits the sacrifice cost before
            // priority is returned and before the ability can resolve.
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::CastSpellOrPass { .. }
            ));
            assert_eq!(state.objects.get(fanatic).zone, Zone::Graveyard);
            let mut count = 0;
            settle(&mut state, |state, decision| {
                assert!(!blink, "a later incarnation must not offer its old shields");
                choose(state, decision, fanatic, other, other);
                count += 1;
            });
            assert_eq!(count, usize::from(!blink));
            assert_eq!(
                state.players[other.index()].life,
                if blink { 19 } else { 21 }
            );
            assert_eq!(state.players[active.index()].life, 20);
        }
    }
}

#[test]
fn opposing_hallows_choose_separately_for_each_crypt_rats_damage_recipient() {
    for active in SEATS {
        let other = active.opponent();
        let mut state = board(active);
        state.players[active.index()].mana_pool[ManaColor::B.pool_index()] = 1;
        state.players[active.index()].mana_pool[ManaColor::C.pool_index()] = 2;
        let rats = cast(&mut state, active, "Crypt Rats", None);
        shields(&mut state, rats, &[active, other]);
        settle(&mut state, |_, decision| {
            panic!("unexpected choice before activation {decision:?}")
        });
        assert_eq!(state.objects.get(rats).zone, Zone::Battlefield);
        for activation in 1..=2 {
            state.players[active.index()].mana_pool[ManaColor::B.pool_index()] += 1;
            let Decision::CastSpellOrPass {
                player,
                activatable_abilities,
                ..
            } = engine::advance_until_decision(&mut state)
            else {
                panic!("expected priority for Rats")
            };
            assert_eq!(player, active);
            assert!(activatable_abilities.contains(&(rats, 0)));
            act(&mut state, Action::ActivateAbility(rats, 0));
            let mut seen = [0; 2];
            settle(&mut state, |state, decision| {
                let Decision::ChooseEffectTargets { player, .. } = &decision else {
                    unreachable!()
                };
                let player = *player;
                seen[player.index()] += 1;
                // On the first activation the controller of Rats chooses a different
                // beneficiary for each of their two events. On the second,
                // each chooser gives the life to the opposing player.
                let beneficiary = if activation == 1 {
                    if player == active && seen[player.index()] == 1 {
                        other
                    } else {
                        active
                    }
                } else {
                    player.opponent()
                };
                choose(state, decision, rats, player, beneficiary);
            });
            assert_eq!(seen[active.index()], 2, "Rats and their controller");
            assert_eq!(seen[other.index()], 1);
            let totals = (
                state.players[active.index()].life,
                state.players[other.index()].life,
            );
            assert_eq!(totals, if activation == 1 { (22, 21) } else { (23, 23) });
            assert_eq!(state.objects.get(rats).zone, Zone::Battlefield);
            assert_eq!(state.objects.get(rats).damage, 0);
        }
    }
}

/// The public records of the current decision's answers.
fn answers(state: &GameState) -> Vec<ActionSemanticV1> {
    let mut state = state.clone();
    let mut surface = PolicySurfaceV5::new();
    let decision = surface.next_decision(&mut state).unwrap();
    policy_legal_action_candidates_v5(&decision, &surface, &state)
        .unwrap()
        .into_iter()
        .map(|candidate| candidate.record.semantic)
        .collect()
}

/// `active` cast Crypt Rats, both players cast Hallow on it, and its ability
/// waits with X = 1. Returns the game, the Rats and the reference to them on
/// the battlefield.
fn waiting_rats(active: PlayerId) -> (GameState, ObjectId, CardStableRefV1) {
    let deck = [
        "Crypt Rats",
        "Hallow",
        "Snap",
        "Brainstorm",
        "Plains",
        "Island",
        "Swamp",
        "Mountain",
        "Forest",
    ];
    let mut state = board_with(active, deck);
    let black = ManaColor::B.pool_index();
    state.players[active.index()].mana_pool[black] = 1;
    state.players[active.index()].mana_pool[ManaColor::C.pool_index()] = 2;
    let rats = cast(&mut state, active, "Crypt Rats", None);
    shields(&mut state, rats, &[active, active.opponent()]);
    settle(&mut state, |_, decision| {
        panic!("unexpected choice before activation {decision:?}")
    });
    state.players[active.index()].mana_pool[black] = 1;
    engine::advance_until_decision(&mut state);
    let on_battlefield = state.objects.get(rats);
    assert_eq!(on_battlefield.zone, Zone::Battlefield);
    let permanent = CardStableRefV1 {
        arena_id: rats.0,
        card_db_id: on_battlefield.card_def,
        owner: active.into(),
        controller: active.into(),
        zone: Zone::Battlefield,
        zone_change_count: on_battlefield.zone_change_count,
    };
    act(&mut state, Action::ActivateAbility(rats, 0));
    engine::advance_until_decision(&mut state);
    assert_eq!(state.stack.len(), 1);
    (state, rats, permanent)
}

/// `active` has Pyrogoyf and cast Nethergoyf, and both players cast Hallow on
/// it. Pyrogoyf's ability waits, and lets Nethergoyf deal 1 damage to the
/// opponent. Returns the game, Nethergoyf and the reference to it on the
/// battlefield.
fn waiting_goyf(active: PlayerId) -> (GameState, ObjectId, CardStableRefV1) {
    let deck = [
        "Pyrogoyf",
        "Nethergoyf",
        "Hallow",
        "Snap",
        "Brainstorm",
        "Plains",
        "Island",
        "Swamp",
        "Mountain",
        "Forest",
    ];
    let mut state = board_with(active, deck);
    first_pyrogoyf(&mut state, active);

    state.players[active.index()].mana_pool[ManaColor::B.pool_index()] = 1;
    let goyf = cast(&mut state, active, "Nethergoyf", None);
    shields(&mut state, goyf, &[active, active.opponent()]);
    aim_pyrogoyf(&mut state, active.opponent(), 1);
    let on_battlefield = state.objects.get(goyf);
    assert_eq!(on_battlefield.zone, Zone::Battlefield);
    let permanent = CardStableRefV1 {
        arena_id: goyf.0,
        card_db_id: on_battlefield.card_def,
        owner: active.into(),
        controller: active.into(),
        zone: Zone::Battlefield,
        zone_change_count: on_battlefield.zone_change_count,
    };
    (state, goyf, permanent)
}

/// `name`, a card of `owner`, in the hidden `zone` where `object` is now.
fn hidden_card(
    state: &GameState,
    object: ObjectId,
    name: &str,
    owner: PlayerId,
    zone: Zone,
) -> CardStableRefV1 {
    CardStableRefV1 {
        arena_id: object.0,
        card_db_id: card_id_by_name(name).unwrap(),
        owner: owner.into(),
        controller: owner.into(),
        zone,
        zone_change_count: state.objects.get(object).zone_change_count,
    }
}

/// `active` casts Phyrexian Metamorph, and both players cast Hallow on it. It
/// enters as a copy of `model`.
fn copy_arrives(state: &mut GameState, active: PlayerId, model: ObjectId) -> ObjectId {
    state.players[active.index()].mana_pool[ManaColor::U.pool_index()] = 1;
    state.players[active.index()].mana_pool[ManaColor::C.pool_index()] = 3;
    let copy = cast(state, active, "Phyrexian Metamorph", None);
    shields(state, copy, &[active, active.opponent()]);
    loop {
        match engine::advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } => act(state, Action::Pass),
            Decision::ChooseEffectTargets { source, .. } => {
                assert_eq!(source, copy);
                break;
            }
            other => panic!("unexpected decision {other:?}"),
        }
    }
    act(state, Action::ChooseEffectTarget(Target::Object(model)));
    copy
}

/// `active` casts their first Pyrogoyf. Its own arrival deals no damage,
/// because every graveyard is empty.
fn first_pyrogoyf(state: &mut GameState, active: PlayerId) {
    state.players[active.index()].mana_pool[ManaColor::R.pool_index()] = 1;
    state.players[active.index()].mana_pool[ManaColor::C.pool_index()] = 3;
    cast(state, active, "Pyrogoyf", None);
    aim_pyrogoyf(state, active.opponent(), 1);
    settle(state, |_, decision| {
        panic!("unexpected choice {decision:?}")
    });
}

/// Resolves the stack until `count` abilities of Pyrogoyf wait there, and
/// targets `player` with each.
fn aim_pyrogoyf(state: &mut GameState, player: PlayerId, count: usize) {
    let target = Target::Player(player);
    let mut aimed = 0;
    for _ in 0..20 {
        let action = match engine::advance_until_decision(state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&target));
                aimed += 1;
                Action::ChooseTarget(target)
            }
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            Decision::CastSpellOrPass { .. } if aimed > 0 => {
                assert_eq!((aimed, state.stack.len()), (count, count));
                return;
            }
            Decision::CastSpellOrPass { .. } => Action::Pass,
            other => panic!("unexpected decision {other:?}"),
        };
        act(state, action);
    }
    panic!("Pyrogoyf never triggered");
}

/// Resolves the spell above the waiting abilities. `pick` chooses a card when
/// one is needed.
fn resolve_spell(state: &mut GameState, pick: impl Fn(&[Target]) -> Target) {
    engine::advance_until_decision(state);
    let waiting = state.stack.len() - 1;
    for _ in 0..40 {
        let action = match engine::advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } if state.stack.len() == waiting => return,
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::ChooseEffectTargets {
                can_finish: true, ..
            } => Action::FinishEffectSelection,
            Decision::ChooseEffectTargets { legal_targets, .. } => {
                Action::ChooseEffectTarget(pick(&legal_targets))
            }
            other => panic!("unexpected decision {other:?}"),
        };
        act(state, action);
    }
    panic!("the spell never resolved");
}

/// `active` returns the creature to their hand with Snap, and then casts
/// Brainstorm. Only they know whether it is one of the two cards that they
/// put back.
fn creature_goes_to(state: &mut GameState, active: PlayerId, creature: ObjectId, zone: Zone) {
    let pool = &mut state.players[active.index()].mana_pool;
    pool[ManaColor::U.pool_index()] = 2;
    pool[ManaColor::C.pool_index()] = 1;
    cast(state, active, "Snap", Some(Target::Object(creature)));
    resolve_spell(state, |cards| panic!("unexpected choice {cards:?}"));
    cast(state, active, "Brainstorm", None);
    resolve_spell(state, |cards| {
        let creature = Target::Object(creature);
        if zone == Zone::Library && cards.contains(&creature) {
            return creature;
        }
        *cards.iter().find(|&&card| card != creature).unwrap()
    });
    assert_eq!(state.objects.get(creature).zone, zone);
}

/// Lets the ability resolve. Returns who was asked which Hallow prevents the
/// damage, and their answers, which must survive a reload. `active` always
/// gains the life.
fn prevention_choices(
    state: &mut GameState,
    active: PlayerId,
) -> Vec<(PlayerId, Vec<ActionSemanticV1>)> {
    let mut asked = Vec::new();
    settle(state, |state, decision| {
        let Decision::ChooseEffectTargets { player, .. } = decision else {
            panic!("unexpected choice {decision:?}")
        };
        let shown = answers(state);
        let saved = serde_json::to_vec(state).unwrap();
        let reloaded: GameState = serde_json::from_slice(&saved).unwrap();
        assert_eq!(answers(&reloaded), shown);
        asked.push((player, shown));
        act(state, Action::ChooseEffectTarget(Target::Player(active)));
    });
    asked
}

fn sources(answers: &[ActionSemanticV1]) -> Vec<&CardStableRefV1> {
    answers
        .iter()
        .map(|answer| match answer {
            ActionSemanticV1::ChooseEffectTarget { source, .. } => source,
            other => panic!("unexpected answer {other:?}"),
        })
        .collect()
}

/// Both answers name Crypt Rats as the permanent that they were when the
/// ability was activated. So the opponent doesn't learn from them where the
/// Rats are now.
#[test]
fn issue1777_hallow_answers_do_not_tell_where_the_source_went() {
    for active in SEATS {
        let [in_hand, in_library] = [Zone::Hand, Zone::Library].map(|zone| {
            let (mut state, rats, permanent) = waiting_rats(active);
            creature_goes_to(&mut state, active, rats, zone);
            let asked = prevention_choices(&mut state, active);
            let players: Vec<PlayerId> = asked.iter().map(|(player, _)| *player).collect();
            assert_eq!(players, [active, active.opponent()], "{zone:?}");
            for (player, answers) in &asked {
                assert_eq!(
                    sources(answers),
                    [&permanent, &permanent],
                    "{player:?}, {zone:?}"
                );
            }
            asked
        });
        assert_eq!(in_hand, in_library, "{active:?}");
    }
}

/// Pyrogoyf's ability lets another creature deal the damage. That creature
/// isn't the source of the ability, and the answers name it the same way.
#[test]
fn issue1777_hallow_answers_do_not_tell_where_another_lhurgoyf_went() {
    for active in SEATS {
        let [in_hand, in_library] = [Zone::Hand, Zone::Library].map(|zone| {
            let (mut state, goyf, permanent) = waiting_goyf(active);
            creature_goes_to(&mut state, active, goyf, zone);
            let asked = prevention_choices(&mut state, active);
            let [(player, answers)] = &asked[..] else {
                panic!("only one player is dealt damage: {asked:?}")
            };
            assert_eq!(*player, active.opponent(), "{zone:?}");
            assert_eq!(sources(answers), [&permanent, &permanent], "{zone:?}");
            asked
        });
        assert_eq!(in_hand, in_library, "{active:?}");
    }
}

/// A second Pyrogoyf arrives, and both trigger, so its own ability waits too.
/// Then the opponent takes it with Dominate, and it goes back to its owner. It
/// was the opponent's creature when it left. The answers don't call it that,
/// and still name the card where it is now.
#[test]
fn issue1777_hallow_answers_say_nothing_new_about_a_stolen_lhurgoyf() {
    let deck = [
        "Pyrogoyf",
        "Pyrogoyf",
        "Hallow",
        "Dominate",
        "Snap",
        "Brainstorm",
        "Plains",
        "Island",
        "Swamp",
        "Mountain",
        "Forest",
    ];
    for active in SEATS {
        let thief = active.opponent();
        for zone in [Zone::Hand, Zone::Library] {
            let mut state = board_with(active, deck);
            first_pyrogoyf(&mut state, active);
            state.players[active.index()].mana_pool[ManaColor::R.pool_index()] = 1;
            state.players[active.index()].mana_pool[ManaColor::C.pool_index()] = 3;
            let goyf = cast(&mut state, active, "Pyrogoyf", None);
            shields(&mut state, goyf, &[active, thief]);
            aim_pyrogoyf(&mut state, thief, 2);

            // Exactly enough mana for X = 4, Pyrogoyf's mana value.
            pass(&mut state, active);
            state.players[thief.index()].mana_pool[ManaColor::U.pool_index()] = 2;
            state.players[thief.index()].mana_pool[ManaColor::C.pool_index()] = 5;
            cast(&mut state, thief, "Dominate", Some(Target::Object(goyf)));
            resolve_spell(&mut state, |cards| panic!("unexpected choice {cards:?}"));
            let stolen = state.objects.get(goyf);
            assert_eq!(stolen.zone, Zone::Battlefield);
            assert_eq!(stolen.controller, thief);

            creature_goes_to(&mut state, active, goyf, zone);
            let card = hidden_card(&state, goyf, "Pyrogoyf", active, zone);
            let asked = prevention_choices(&mut state, active);
            assert_eq!(asked.len(), 2, "{zone:?}");
            for (player, answers) in &asked {
                assert_eq!(*player, thief, "{zone:?}");
                assert_eq!(sources(answers), [&card, &card], "{zone:?}");
            }
        }
    }
}

/// Phyrexian Metamorph arrives as a copy of Nethergoyf and leaves again. No
/// Metamorph was on the battlefield, so the answers don't say that. They still
/// name the card where it is now.
#[test]
fn issue1777_hallow_answers_say_nothing_new_about_a_copied_lhurgoyf() {
    let deck = [
        "Pyrogoyf",
        "Nethergoyf",
        "Phyrexian Metamorph",
        "Hallow",
        "Snap",
        "Brainstorm",
        "Plains",
        "Island",
        "Swamp",
        "Mountain",
        "Forest",
    ];
    for active in SEATS {
        for zone in [Zone::Hand, Zone::Library] {
            let mut state = board_with(active, deck);
            first_pyrogoyf(&mut state, active);
            state.players[active.index()].mana_pool[ManaColor::B.pool_index()] = 1;
            let goyf = cast(&mut state, active, "Nethergoyf", None);
            aim_pyrogoyf(&mut state, active.opponent(), 1);
            settle(&mut state, |_, decision| {
                panic!("unexpected choice {decision:?}")
            });

            let copy = copy_arrives(&mut state, active, goyf);
            aim_pyrogoyf(&mut state, active.opponent(), 1);
            let copied = state.objects.get(copy);
            assert_eq!(copied.zone, Zone::Battlefield);
            assert_eq!(copied.card_def, state.objects.get(goyf).card_def);

            creature_goes_to(&mut state, active, copy, zone);
            let card = hidden_card(&state, copy, "Phyrexian Metamorph", active, zone);
            let asked = prevention_choices(&mut state, active);
            let [(player, answers)] = &asked[..] else {
                panic!("only one player is dealt damage: {asked:?}")
            };
            assert_eq!(*player, active.opponent(), "{zone:?}");
            assert_eq!(sources(answers), [&card, &card], "{zone:?}");
        }
    }
}

/// The same for a Phyrexian Metamorph that is a copy of Crypt Rats when its
/// ability is activated. The original Rats stay and are dealt damage too.
#[test]
fn issue1777_hallow_answers_say_nothing_new_about_copied_crypt_rats() {
    let deck = [
        "Crypt Rats",
        "Phyrexian Metamorph",
        "Hallow",
        "Snap",
        "Brainstorm",
        "Plains",
        "Island",
        "Swamp",
        "Mountain",
        "Forest",
    ];
    let black = ManaColor::B.pool_index();
    for active in SEATS {
        for zone in [Zone::Hand, Zone::Library] {
            let mut state = board_with(active, deck);
            state.players[active.index()].mana_pool[black] = 1;
            state.players[active.index()].mana_pool[ManaColor::C.pool_index()] = 2;
            let rats = cast(&mut state, active, "Crypt Rats", None);
            settle(&mut state, |_, decision| {
                panic!("unexpected choice {decision:?}")
            });

            let copy = copy_arrives(&mut state, active, rats);
            engine::advance_until_decision(&mut state);
            let copied = state.objects.get(copy);
            assert_eq!(copied.zone, Zone::Battlefield);
            assert_eq!(copied.card_def, state.objects.get(rats).card_def);
            state.players[active.index()].mana_pool[black] = 1;
            act(&mut state, Action::ActivateAbility(copy, 0));
            engine::advance_until_decision(&mut state);
            assert_eq!(state.stack.len(), 1);

            creature_goes_to(&mut state, active, copy, zone);
            let card = hidden_card(&state, copy, "Phyrexian Metamorph", active, zone);
            let asked = prevention_choices(&mut state, active);
            for player in SEATS {
                assert!(asked.iter().any(|(asked, _)| *asked == player), "{zone:?}");
            }
            for (player, answers) in &asked {
                assert_eq!(sources(answers), [&card, &card], "{player:?}, {zone:?}");
            }
        }
    }
}

/// While Crypt Rats are still on the battlefield, the answers name them there.
#[test]
fn issue1777_hallow_answers_name_a_source_that_stayed() {
    for active in SEATS {
        let (mut state, _, permanent) = waiting_rats(active);
        let asked = prevention_choices(&mut state, active);
        assert!(!asked.is_empty());
        for (player, answers) in &asked {
            assert_eq!(sources(answers), [&permanent, &permanent], "{player:?}");
        }
    }
}
