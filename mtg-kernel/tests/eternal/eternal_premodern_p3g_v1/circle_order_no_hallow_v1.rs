//! Observable paid-Circle consumption without Hallow.
use super::prevention_order_no_hallow_v1::choose_public;
use super::{
    act, activate, activate_paying, cast, decoy, give_priority, life, link, next, pool, put,
    restored, settle, settled, shield, shields, turn_of, Action, CircleColorV1, Decision,
    GameState, ManaColor, ObjectId, Target, Zone, BLUE_CIRCLE, P0, P1, RED_CIRCLE,
};
use mtg_kernel::ids::PlayerId;
use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
use mtg_kernel::rl::{policy_legal_action_candidates_v5, ActionSemanticV1, CardStableRefV1};

fn menu(state: &mut GameState, actor: PlayerId, source: ObjectId, count: u16) {
    let decision = settle(state);
    assert!(
        matches!(decision, Some(Decision::ChooseEffectOption {
        player, source: actual, option_count,
    }) if player == actor && actual == source && option_count == count),
        "{decision:?}"
    );
}

fn spell(
    state: &mut GameState,
    actor: PlayerId,
    name: &str,
    colors: &[ManaColor],
    generic: u8,
    target: Target,
) {
    give_priority(state, actor);
    let source = put(state, actor, name, Zone::Hand);
    pool(state, actor, colors, generic);
    cast(state, source, &[target]);
}

fn protected_pillar(actor: PlayerId, name: &str) -> (GameState, ObjectId, ObjectId) {
    let mut state = turn_of(actor);
    let pillar = put(
        &mut state,
        actor.opponent(),
        "Pyrostatic Pillar",
        Zone::Battlefield,
    );
    let circle = put(&mut state, actor, RED_CIRCLE, Zone::Battlefield);
    decoy(&mut state, actor.opponent(), CircleColorV1::Red);
    let protection = if name == "The One Ring" {
        let ring = put(&mut state, actor, name, Zone::Hand);
        pool(&mut state, actor, &[], 4);
        cast(&mut state, ring, &[]);
        settled(&mut state);
        ring
    } else {
        put(&mut state, actor, name, Zone::Battlefield)
    };
    let source = link(&state, pillar);
    shield(&mut state, actor, circle, source);
    (state, pillar, protection)
}

#[test]
fn confinement_can_save_the_exact_circle_for_damage_after_it_leaves_both_seats() {
    for actor in [P0, P1] {
        let (mut start, pillar, confinement) = protected_pillar(actor, "Solitary Confinement");
        spell(
            &mut start,
            actor,
            "Disenchant",
            &[ManaColor::W],
            1,
            Target::Object(confinement),
        );
        menu(&mut start, actor, pillar, 2);
        for option in 0..2 {
            let mut state = restored(&start);
            super::prevention_order_no_hallow_v1::choose_public_with_shroud_refusal(
                &mut state, actor, pillar, option, 2,
            );
            settled(&mut state);
            assert_eq!(state.objects.get(confinement).zone, Zone::Graveyard);
            assert_eq!(life(&state, actor), 20);
            assert_eq!(shields(&state), usize::from(option == 1));
            spell(
                &mut state,
                actor,
                "Lightning Bolt",
                &[ManaColor::R],
                0,
                Target::Player(actor.opponent()),
            );
            settled(&mut state);
            assert_eq!(life(&state, actor), if option == 1 { 20 } else { 18 });
            assert_eq!(life(&state, actor.opponent()), 17);
            assert_eq!(shields(&state), 0);
        }
    }
}

#[test]
fn ring_protection_persists_after_a_bounce_and_the_saved_circle_is_offered_again() {
    for actor in [P0, P1] {
        let (mut start, pillar, ring) = protected_pillar(actor, "The One Ring");
        // The Ring is indestructible; bounce it with a real cheap spell.
        spell(
            &mut start,
            actor,
            "Echoing Truth",
            &[ManaColor::U],
            1,
            Target::Object(ring),
        );
        menu(&mut start, actor, pillar, 2);
        for option in 0..2 {
            let mut state = restored(&start);
            choose_public(&mut state, actor, pillar, option, 2);
            settled(&mut state);
            assert_eq!(state.objects.get(ring).zone, Zone::Hand);
            assert!(mtg_kernel::engine::damage_is_prevented_by_protection(
                &state,
                pillar,
                Target::Player(actor)
            ));
            spell(
                &mut state,
                actor,
                "Lightning Bolt",
                &[ManaColor::R],
                0,
                Target::Player(actor.opponent()),
            );
            if option == 1 {
                menu(&mut state, actor, pillar, 2);
                choose_public(&mut state, actor, pillar, 0, 2);
            }
            settled(&mut state);
            assert_eq!(life(&state, actor), 20);
            assert_eq!(life(&state, actor.opponent()), 17);
            assert_eq!(shields(&state), 0);
        }
    }
}

#[test]
fn a_sphere_can_save_the_circle_for_a_later_packet_after_the_sphere_leaves() {
    for actor in [P0, P1] {
        let attacker = actor.opponent();
        let mut start = turn_of(attacker);
        let source = put(
            &mut start,
            attacker,
            "Goblin Bombardment",
            Zone::Battlefield,
        );
        let sphere = put(&mut start, actor, "Sphere of Law", Zone::Battlefield);
        let circle = put(&mut start, actor, RED_CIRCLE, Zone::Battlefield);
        let first = put(&mut start, attacker, "Wild Mongrel", Zone::Battlefield);
        let second = put(&mut start, attacker, "Wild Mongrel", Zone::Battlefield);
        decoy(&mut start, attacker, CircleColorV1::Red);
        let binding = link(&start, source);
        shield(&mut start, actor, circle, binding);
        give_priority(&mut start, attacker);
        activate_paying(&mut start, source, 0, &[Target::Player(actor)], Some(first));
        menu(&mut start, actor, source, 2);
        for option in 0..2 {
            let mut state = restored(&start);
            choose_public(&mut state, actor, source, option, 2);
            settled(&mut state);
            assert_eq!(shields(&state), usize::from(option == 1));
            spell(
                &mut state,
                actor,
                "Disenchant",
                &[ManaColor::W],
                1,
                Target::Object(sphere),
            );
            settled(&mut state);
            assert_eq!(state.objects.get(sphere).zone, Zone::Graveyard);
            give_priority(&mut state, attacker);
            activate_paying(
                &mut state,
                source,
                0,
                &[Target::Player(actor)],
                Some(second),
            );
            settled(&mut state);
            assert_eq!(life(&state, actor), if option == 1 { 20 } else { 19 });
            assert_eq!(shields(&state), 0);
        }
    }
}

#[test]
fn distinct_paid_colors_are_independent_after_painter_is_sacrificed() {
    for attacker in [P0, P1] {
        let actor = attacker.opponent();
        let mut start = turn_of(attacker);
        let red = put(&mut start, actor, RED_CIRCLE, Zone::Battlefield);
        let blue = put(&mut start, actor, BLUE_CIRCLE, Zone::Battlefield);
        let spare = decoy(&mut start, attacker, CircleColorV1::Red).object;
        let painter = put(&mut start, attacker, "Painter's Servant", Zone::Hand);
        pool(&mut start, attacker, &[], 2);
        cast(&mut start, painter, &[]);
        super::settle_option(&mut start, 1);
        let source = put(&mut start, attacker, "Goblin Bombardment", Zone::Hand);
        pool(&mut start, attacker, &[ManaColor::R], 1);
        cast(&mut start, source, &[]);
        settled(&mut start);
        let binding = link(&start, source);
        for circle in [red, blue, blue] {
            shield(&mut start, actor, circle, binding);
        }
        give_priority(&mut start, attacker);
        activate_paying(&mut start, source, 0, &[Target::Player(actor)], Some(spare));
        // Equal blue records are coalesced, but red and blue remain distinct.
        menu(&mut start, actor, source, 2);
        for option in 0..2 {
            let mut state = restored(&start);
            choose_public(&mut state, actor, source, option, 2);
            settled(&mut state);
            assert_eq!(shields(&state), 2);
            give_priority(&mut state, attacker);
            activate_paying(
                &mut state,
                source,
                0,
                &[Target::Player(actor)],
                Some(painter),
            );
            settled(&mut state);
            assert_eq!(state.objects.get(painter).zone, Zone::Graveyard);
            assert_eq!(life(&state, actor), if option == 0 { 19 } else { 20 });
            assert_eq!(shields(&state), if option == 0 { 2 } else { 1 });
        }
    }
}

#[test]
fn an_inevitable_single_circle_does_not_offer_irrelevant_numeric_orders() {
    for attacker in [P0, P1] {
        let actor = attacker.opponent();
        let mut state = turn_of(attacker);
        put(&mut state, actor, "Sphere of Law", Zone::Battlefield);
        put(
            &mut state,
            attacker,
            "Ojer Axonil, Deepest Might",
            Zone::Battlefield,
        );
        let circle = put(&mut state, actor, RED_CIRCLE, Zone::Battlefield);
        decoy(&mut state, attacker, CircleColorV1::Red);
        let source = put(&mut state, attacker, "Lightning Bolt", Zone::Hand);
        pool(&mut state, attacker, &[ManaColor::R], 0);
        cast(&mut state, source, &[Target::Player(actor)]);
        let binding = link(&state, source);
        shield(&mut state, actor, circle, binding);
        settled(&mut state);
        assert_eq!(life(&state, actor), 20);
        assert_eq!(shields(&state), 0);
        assert!(state.engine.linked_aura_operation_v1.is_empty());
    }
}

#[test]
fn a_full_or_partial_registered_shield_can_be_consumed_before_the_circle() {
    use mtg_kernel::event::{ActiveReplacement, ReplacementEffectKind};
    for initial in [1, 3] {
        let actor = P0;
        let mut start = turn_of(actor);
        let pillar = put(&mut start, P1, "Pyrostatic Pillar", Zone::Battlefield);
        let circle = put(&mut start, actor, RED_CIRCLE, Zone::Battlefield);
        decoy(&mut start, P1, CircleColorV1::Red);
        let source = link(&start, pillar);
        shield(&mut start, actor, circle, source);
        // Existing private representation; no printed card producer is claimed.
        start.engine.active_replacements.push(ActiveReplacement {
            id: 900,
            source: pillar,
            kind: ReplacementEffectKind::PreventNextDamage {
                target: Target::Player(actor),
                remaining: initial,
            },
        });
        spell(
            &mut start,
            actor,
            "Lightning Bolt",
            &[ManaColor::R],
            0,
            Target::Player(P1),
        );
        menu(&mut start, actor, pillar, 2);
        for option in 0..2 {
            let mut state = restored(&start);
            choose_public(&mut state, actor, pillar, option, 2);
            settled(&mut state);
            assert_eq!(life(&state, actor), 20);
            assert_eq!(shields(&state), usize::from(option == 1 && initial >= 2));
            let remaining = state
                .engine
                .active_replacements
                .iter()
                .find(|replacement| replacement.id == 900)
                .map(|replacement| match replacement.kind {
                    ReplacementEffectKind::PreventNextDamage { remaining, .. } => remaining,
                    _ => panic!("wrong registered shield"),
                })
                .unwrap_or(0);
            assert_eq!(
                remaining,
                if option == 0 {
                    initial
                } else {
                    (initial - 2).max(0)
                }
            );
        }
    }
}

#[test]
fn several_spheres_can_save_a_circle_without_an_equivalent_first_menu_entry() {
    for attacker in [P0, P1] {
        let actor = attacker.opponent();
        let mut start = turn_of(attacker);
        for _ in 0..2 {
            put(&mut start, actor, "Sphere of Law", Zone::Battlefield);
        }
        let circle = put(&mut start, actor, RED_CIRCLE, Zone::Battlefield);
        decoy(&mut start, attacker, CircleColorV1::Red);
        let source = put(&mut start, attacker, "Lightning Bolt", Zone::Hand);
        pool(&mut start, attacker, &[ManaColor::R], 0);
        cast(&mut start, source, &[Target::Player(actor)]);
        let binding = link(&start, source);
        shield(&mut start, actor, circle, binding);
        menu(&mut start, actor, source, 2);
        for option in 0..2 {
            let mut state = restored(&start);
            choose_public(&mut state, actor, source, option, 2);
            if option == 1 {
                menu(&mut state, actor, source, 2);
                choose_public(&mut state, actor, source, 1, 2);
            }
            settled(&mut state);
            assert_eq!(life(&state, actor), 20);
            assert_eq!(shields(&state), usize::from(option == 1));
        }
    }
}

/// `actor` returns `creature` to their hand with Snap, and then casts
/// Brainstorm. Only they know whether it is one of the two cards that they put
/// back. The ability below still waits.
fn hide_creature(state: &mut GameState, actor: PlayerId, creature: ObjectId, zone: Zone) {
    let card = Target::Object(creature);
    for (name, generic) in [("Snap", 1), ("Brainstorm", 0)] {
        give_priority(state, actor);
        let spell = put(state, actor, name, Zone::Hand);
        pool(state, actor, &[ManaColor::U], generic);
        if name == "Snap" {
            cast(state, spell, &[card]);
        } else {
            cast(state, spell, &[]);
        }
        loop {
            let action = match next(state) {
                Decision::CastSpellOrPass { .. } if state.stack.len() == 1 => break,
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::ChooseEffectTargets {
                    can_finish: true, ..
                } => Action::FinishEffectSelection,
                Decision::ChooseEffectTargets { legal_targets, .. } => {
                    if zone == Zone::Library && legal_targets.contains(&card) {
                        Action::ChooseEffectTarget(card)
                    } else {
                        let other = legal_targets.iter().find(|&&target| target != card);
                        Action::ChooseEffectTarget(*other.unwrap())
                    }
                }
                other => panic!("unexpected choice {other:?}"),
            };
            act(state, action);
        }
    }
    assert_eq!(state.objects.get(creature).zone, zone);
}

/// The public records of the current decision's answers.
fn answers(mut state: GameState) -> Vec<ActionSemanticV1> {
    let mut surface = PolicySurfaceV5::new();
    let decision = surface.next_decision(&mut state).unwrap();
    policy_legal_action_candidates_v5(&decision, &surface, &state)
        .unwrap()
        .into_iter()
        .map(|candidate| candidate.record.semantic)
        .collect()
}

/// Circle of Protection and Sphere of Law can both prevent Goblin
/// Sharpshooter's damage. The answers name it as the permanent that it was, so
/// the damaged player doesn't learn where it is now.
#[test]
fn issue1777_circle_answers_do_not_tell_where_the_source_went() {
    for actor in [P0, P1] {
        let defender = actor.opponent();
        let [in_hand, in_library] = [Zone::Hand, Zone::Library].map(|zone| {
            let mut state = turn_of(actor);
            let circle = put(&mut state, defender, RED_CIRCLE, Zone::Battlefield);
            put(&mut state, defender, "Sphere of Law", Zone::Battlefield);
            decoy(&mut state, actor, CircleColorV1::Red);
            let goblin = put(&mut state, actor, "Goblin Sharpshooter", Zone::Battlefield);
            let source = link(&state, goblin);
            let permanent = CardStableRefV1 {
                arena_id: goblin.0,
                card_db_id: state.objects.get(goblin).card_def,
                owner: actor.into(),
                controller: actor.into(),
                zone: Zone::Battlefield,
                zone_change_count: source.zone_change_count,
            };
            shield(&mut state, defender, circle, source);
            give_priority(&mut state, actor);
            activate(&mut state, goblin, 0, &[Target::Player(defender)]);
            hide_creature(&mut state, actor, goblin, zone);
            menu(&mut state, defender, goblin, 2);

            let shown = answers(state.clone());
            assert_eq!(answers(restored(&state)), shown, "{zone:?}");
            assert_eq!(shown.len(), 2, "{zone:?}");
            for answer in &shown {
                assert!(
                    matches!(answer, ActionSemanticV1::ChooseEffectOption { source, .. }
                        if *source == permanent),
                    "{zone:?}: {answer:?}"
                );
            }
            for option in 0..2 {
                let mut state = restored(&state);
                act(&mut state, Action::ChooseEffectOption(option));
                settled(&mut state);
                assert_eq!(life(&state, defender), 20);
            }
            shown
        });
        assert_eq!(in_hand, in_library, "{actor:?}");
    }
}
