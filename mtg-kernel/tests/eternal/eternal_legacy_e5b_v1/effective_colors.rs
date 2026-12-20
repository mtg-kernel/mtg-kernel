//! Spell and battlefield colors at announcement, trigger placement and resolution.

use super::*;
use mtg_kernel::standard_cards_v1::StandardTargetV1;
use ManaColor::{G, R, U, W};

const LATTICE: &str = "Mycosynth Lattice";
const PAINTER: &str = "Painter's Servant";

fn with_sources(player: PlayerId, order: &[&str]) -> GameState {
    let mut state = islands();
    state.active_player = player;
    state.priority_player = player;
    for &name in order {
        let source = put(&mut state, player, name, Zone::Hand);
        pool(&mut state, player, &[], if name == PAINTER { 2 } else { 6 });
        cast(&mut state, source, &[]);
        if name == PAINTER {
            assert_eq!(
                settle(&mut state),
                Some(Decision::ChooseEffectOption {
                    player,
                    source,
                    option_count: 5,
                })
            );
            act(&mut state, Action::ChooseEffectOption(3)); // Red in WUBRG order.
            assert_eq!(state.objects.get(source).v4.chosen_color, Some(R));
        }
        settled(&mut state);
        assert_eq!(zone(&state, source), Zone::Battlefield);
        assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
    }
    state
}

// Keep one play uninterrupted and reload the other at each decision under test.
fn play_both(mut state: GameState, play: impl Fn(&mut GameState, bool)) {
    let mut copy = state.clone();
    play(&mut state, false);
    play(&mut copy, true);
    assert_eq!(next(&mut state), next(&mut copy));
    assert_eq!(state.state_hash(), copy.state_hash());
}

fn checkpoint(state: &mut GameState, reload: bool) -> Decision {
    let decision = next(state);
    if reload {
        *state = restored(state);
        assert_eq!(next(state), decision);
    }
    decision
}

fn priority_checkpoint(state: &mut GameState, reload: bool) {
    let decision = checkpoint(state, reload);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { .. }),
        "{decision:?}"
    );
}

fn target_prompt(player: PlayerId, spell: ObjectId, legal_targets: Vec<Target>) -> Decision {
    Decision::ChooseTargets {
        player,
        spell,
        remaining: 1,
        legal_targets,
        can_finish: false,
    }
}

fn bolt(state: &mut GameState, target: Target) -> ObjectId {
    let player = state.active_player;
    let spell = put(state, player, "Lightning Bolt", Zone::Hand);
    pool(state, player, &[R], 0);
    cast(state, spell, &[target]);
    spell
}

// Resolve just the response. The same spell or ability must still be pending.
fn remove_in_response(state: &mut GameState, name: &str, reload: bool) {
    let pending = state.stack.last().unwrap().v4.stack_item_id;
    let target = named(state, state.active_player, name)[0];
    let player = state.priority_player.opponent();
    let spell = put(state, player, "Disenchant", Zone::Hand);
    pool(state, player, &[W], 1);
    act(state, Action::Pass);
    cast(state, spell, &[Target::Object(target)]);
    priority_checkpoint(state, reload);
    assert_eq!(state.stack.last().unwrap().source, spell);
    act(state, Action::Pass);
    act(state, Action::Pass);
    priority_checkpoint(state, reload);
    assert_eq!(zone(state, target), Zone::Graveyard);
    assert_eq!(state.stack.last().unwrap().v4.stack_item_id, pending);
}

#[test]
fn consign_checks_bolts_color_at_announcement_and_resolution() {
    for player in [P0, P1] {
        let opponent = player.opponent();
        for (order, offered, remove, life) in [
            (&[][..], false, None, 17),
            (&[LATTICE], true, None, 20),
            (&[PAINTER, LATTICE], true, None, 20),
            (&[LATTICE, PAINTER], false, None, 17),
            (&[LATTICE], true, Some(LATTICE), 17),
            (&[PAINTER, LATTICE], true, Some(LATTICE), 17),
            (&[PAINTER, LATTICE], true, Some(PAINTER), 20),
        ] {
            let mut state = with_sources(player, order);
            let consign = put(&mut state, opponent, "Consign to Memory", Zone::Hand);
            pool(&mut state, opponent, &[U], 0);
            let spell = bolt(&mut state, Target::Player(opponent));
            act(&mut state, Action::Pass);
            play_both(state, |s, reload| {
                priority_checkpoint(s, reload);
                assert_eq!(s.priority_player, opponent);
                assert_eq!(castable(s, consign), offered, "{order:?}");
                if offered {
                    let bolt_id = s.stack[0].v4.stack_item_id;
                    act(s, Action::CastSpell(consign));
                    assert_eq!(
                        checkpoint(s, reload),
                        target_prompt(opponent, consign, vec![Target::Object(spell)])
                    );
                    act(s, Action::ChooseTarget(Target::Object(spell)));
                    priority_checkpoint(s, reload);
                    assert_eq!(s.players[opponent.index()].mana_pool, [0; 6]);
                    if let Some(name) = remove {
                        remove_in_response(s, name, reload);
                    }
                    assert_eq!(s.stack.len(), 2);
                    assert_eq!(s.stack[0].v4.stack_item_id, bolt_id);
                    assert_eq!(s.stack[1].source, consign);
                    assert_eq!(s.stack[1].targets, [Target::Object(spell)]);
                }
                settled(s);
                assert_eq!(zone(s, spell), Zone::Graveyard);
                assert_eq!(
                    zone(s, consign),
                    if offered { Zone::Graveyard } else { Zone::Hand }
                );
                assert_eq!(
                    s.players[opponent.index()].life,
                    life,
                    "{order:?} {remove:?}"
                );
            });
        }
    }
}

#[test]
fn consign_keeps_the_trigger_and_can_replicate_onto_a_colorless_bolt() {
    for player in [P0, P1] {
        let opponent = player.opponent();
        for (order, replicate) in [
            ([PAINTER, LATTICE], true),
            ([LATTICE, PAINTER], true),
            ([LATTICE, PAINTER], false),
        ] {
            let lattice_last = order[1] == LATTICE;
            let mut state = with_sources(player, &order);
            let bean = put(&mut state, player, "Up the Beanstalk", Zone::Hand);
            pool(&mut state, player, &[G], 1);
            cast(&mut state, bean, &[]);
            pass_until(&mut state, |s| top_trigger(s).is_some());
            let trigger = top_trigger(&state).unwrap();
            assert_eq!(state.stack[0].source, bean);
            let top = state.players[player.index()].library[0];
            let spell = bolt(&mut state, Target::Player(opponent));
            let bolt_target = Target::Object(spell);
            let consign = put(&mut state, opponent, "Consign to Memory", Zone::Hand);
            pool(&mut state, opponent, &[U], u8::from(replicate));
            act(&mut state, Action::Pass);
            cast(&mut state, consign, &[]);
            play_both(state, |s, reload| {
                let mut targets = vec![trigger];
                if lattice_last {
                    targets.push(bolt_target);
                }
                assert_eq!(
                    checkpoint(s, reload),
                    target_prompt(opponent, consign, targets.clone())
                );
                let spec =
                    TargetSpec::StandardV1(StandardTargetV1::TriggeredAbilityOrColorlessSpellV1);
                assert_eq!(
                    engine::legal_targets_for(spec, &[trigger], s),
                    &targets[1..]
                );
                if lattice_last {
                    assert_eq!(
                        engine::legal_targets_for(spec, &[bolt_target], s),
                        [trigger]
                    );
                }
                act(s, Action::ChooseTarget(trigger));
                if replicate {
                    assert_eq!(
                        checkpoint(s, reload),
                        Decision::ChooseEffectOption {
                            player: opponent,
                            source: consign,
                            option_count: 2,
                        }
                    );
                    act(s, Action::ChooseEffectOption(1));
                    let prompt = settle(s).expect("replicate target");
                    assert_eq!(checkpoint(s, reload), prompt);
                    let color = if lattice_last {
                        0
                    } else {
                        mtg_kernel::card_def::mana_color_mask(R)
                    };
                    assert_eq!(engine::object_color_mask(s, spell), color);
                    assert_eq!(engine::object_color_mask(s, consign), color);
                    let copy_prompt = |legal_targets| Decision::ChooseEffectTargets {
                        player: opponent,
                        source: consign,
                        selected_count: 0,
                        min_targets: 0,
                        max_targets: 1,
                        legal_targets,
                        can_finish: true,
                    };
                    // #1454 tracks whether the copy can also target the colorless original.
                    let with_original = vec![trigger, bolt_target, Target::Object(consign)];
                    assert!(
                        prompt == copy_prompt(targets)
                            || (lattice_last && prompt == copy_prompt(with_original)),
                        "{prompt:?}"
                    );
                    let copy_target = if lattice_last { bolt_target } else { trigger };
                    act(s, Action::ChooseEffectTarget(copy_target));
                    priority_checkpoint(s, reload);
                    assert_eq!(s.stack.len(), 4);
                    assert_eq!(Target::StackItem(s.stack[0].v4.stack_item_id), trigger);
                    assert_eq!(s.stack[1].source, spell);
                    assert_eq!(s.stack[2].source, consign);
                    assert_eq!(s.stack[2].v4.x_value, 1);
                    assert_eq!(s.stack[2].targets, [trigger]);
                    assert!(s.stack[3].is_copy);
                    assert_ne!(s.stack[3].source, consign);
                    assert_ne!(s.stack[3].v4.stack_item_id, s.stack[2].v4.stack_item_id);
                    assert_eq!(s.stack[3].targets, [copy_target]);
                    act(s, Action::Pass);
                    act(s, Action::Pass);
                    priority_checkpoint(s, reload);
                    assert_eq!(s.stack.len(), 2);
                    assert_eq!(s.stack[0].source, if lattice_last { bean } else { spell });
                    assert_eq!(s.stack[1].source, consign);
                }
                settled(s);
                assert_eq!(s.players[opponent.index()].mana_pool, [0; 6]);
                assert_eq!(zone(s, consign), Zone::Graveyard);
                assert_eq!(zone(s, spell), Zone::Graveyard);
                assert_eq!(zone(s, top), Zone::Library, "entry draw was countered");
                assert_eq!(
                    s.players[opponent.index()].life,
                    if lattice_last { 20 } else { 17 }
                );
            });
        }
    }
}

#[test]
fn herald_boosts_only_other_currently_colorless_creatures_you_control() {
    for player in [P0, P1] {
        for (order, remove, elf_size, seer_size) in [
            (&[][..], None, 1, 5),
            (&[PAINTER], None, 1, 4),
            (&[LATTICE], None, 2, 5),
            (&[PAINTER, LATTICE], None, 2, 5),
            (&[LATTICE, PAINTER], None, 1, 4),
            (&[LATTICE], Some(LATTICE), 1, 5),
            (&[LATTICE, PAINTER], Some(PAINTER), 2, 5),
        ] {
            let mut state = with_sources(player, order);
            let elf = put(&mut state, player, "Llanowar Elves", Zone::Battlefield);
            let other = put(
                &mut state,
                player.opponent(),
                "Llanowar Elves",
                Zone::Battlefield,
            );
            let seer = put(&mut state, player, "Thought-Knot Seer", Zone::Battlefield);
            let herald = put(&mut state, player, "It That Heralds the End", Zone::Hand);
            pool(&mut state, player, &[], 2);
            cast(&mut state, herald, &[]);
            play_both(state, |s, reload| {
                priority_checkpoint(s, reload);
                assert_eq!(power_toughness(s, elf), (1, 1));
                if let Some(name) = remove {
                    remove_in_response(s, name, reload);
                }
                settled(s);
                priority_checkpoint(s, reload);
                assert_eq!(zone(s, herald), Zone::Battlefield);
                assert_eq!(power_toughness(s, herald), (2, 2));
                assert_eq!(power_toughness(s, other), (1, 1));
                assert_eq!(
                    power_toughness(s, elf),
                    (elf_size, elf_size),
                    "{order:?} {remove:?}"
                );
                assert_eq!(power_toughness(s, seer), (seer_size, seer_size));
                bolt(s, Target::Object(herald));
                settled(s);
                assert_eq!(zone(s, herald), Zone::Graveyard);
                assert_eq!(power_toughness(s, elf), (1, 1));
                assert_eq!(power_toughness(s, seer), (4, 4));
            });
        }
    }
}

fn transform_ajani(state: &mut GameState, player: PlayerId) -> ObjectId {
    let ajani = put(state, player, "Ajani, Nacatl Pariah", Zone::Hand);
    pool(state, player, &[W], 1);
    cast(state, ajani, &[]);
    settled(state);
    let first_cat = named(state, player, "Cat Warrior Token")[0];
    bolt(state, Target::Object(first_cat));
    assert_eq!(
        settle(state),
        Some(Decision::ChooseEffectOption {
            player,
            source: ajani,
            option_count: 2,
        })
    );
    act(state, Action::ChooseEffectOption(0));
    settled(state);
    assert_eq!(state.objects.get(ajani).v4.face_index, 1);
    assert!(named(state, player, "Cat Warrior Token").is_empty());
    ajani
}

#[test]
fn ajani_zero_checks_another_red_permanent_at_creation_and_after_targeting() {
    for player in [P0, P1] {
        let opponent = player.opponent();
        // None means no trigger. Some(0) means a target was chosen but the
        // intervening condition failed when the trigger resolved.
        for (order, raptor_owner, before_token, after_target, damage) in [
            (&[][..], Some(player), None, None, Some(2)),
            (&[], Some(opponent), None, None, None),
            (&[PAINTER], None, None, None, Some(2)),
            (&[LATTICE], Some(player), None, None, None),
            (&[PAINTER, LATTICE], Some(player), None, None, None),
            (&[LATTICE, PAINTER], Some(player), None, None, Some(3)),
            (&[LATTICE, PAINTER], None, None, None, Some(2)),
            (&[LATTICE], Some(player), Some(LATTICE), None, Some(2)),
            (&[LATTICE], None, Some(LATTICE), None, None),
            (&[PAINTER, LATTICE], None, Some(LATTICE), None, Some(2)),
            (&[LATTICE, PAINTER], None, None, Some(LATTICE), Some(2)),
            (
                &[LATTICE, PAINTER],
                Some(player),
                None,
                Some(LATTICE),
                Some(3),
            ),
            (
                &[LATTICE, PAINTER],
                Some(player),
                None,
                Some(PAINTER),
                Some(0),
            ),
        ] {
            let mut state = with_sources(player, order);
            let ajani = transform_ajani(&mut state, player);
            let raptor =
                raptor_owner.map(|owner| put(&mut state, owner, "Amped Raptor", Zone::Battlefield));
            let painter = named(&state, player, PAINTER);
            play_both(state, |s, reload| {
                priority_checkpoint(s, reload);
                activate(s, ajani, 1, &[]);
                priority_checkpoint(s, reload);
                assert_eq!(s.stack.len(), 1);
                assert_eq!(s.stack[0].kind, StackItemKind::ActivatedAbility);
                assert_eq!(s.stack[0].source, ajani);
                assert!(s.stack[0].targets.is_empty());
                if let Some(name) = before_token {
                    remove_in_response(s, name, reload);
                }
                let prompt = settle(s);
                let cats = named(s, player, "Cat Warrior Token");
                assert_eq!(cats.len(), 1);
                assert_eq!(power_toughness(s, cats[0]), (2, 1));
                assert_eq!(s.players[opponent.index()].life, 20);
                if let Some(amount) = damage {
                    let mut targets = vec![Target::Player(P0), Target::Player(P1)];
                    targets.extend(painter.iter().copied().map(Target::Object));
                    targets.push(Target::Object(ajani));
                    targets.extend(raptor.map(Target::Object));
                    targets.push(Target::Object(cats[0]));
                    assert_eq!(prompt, Some(target_prompt(player, ajani, targets)));
                    assert_eq!(Some(checkpoint(s, reload)), prompt);
                    act(s, Action::ChooseTarget(Target::Player(opponent)));
                    priority_checkpoint(s, reload);
                    assert_eq!(s.stack.len(), 1);
                    assert!(top_trigger(s).is_some());
                    assert_eq!(s.stack[0].source, ajani);
                    assert_eq!(s.stack[0].targets, [Target::Player(opponent)]);
                    if let Some(name) = after_target {
                        remove_in_response(s, name, reload);
                        if name == PAINTER {
                            assert_eq!(named(s, player, LATTICE).len(), 1);
                            assert_eq!(zone(s, raptor.unwrap()), Zone::Battlefield);
                        }
                    }
                    settled(s);
                    assert_eq!(
                        s.players[opponent.index()].life,
                        20 - amount,
                        "{order:?} {after_target:?}"
                    );
                } else {
                    assert_eq!(prompt, None, "{order:?} {raptor_owner:?}");
                }
                assert_eq!(s.players[player.index()].life, 20);
                assert_eq!(zone(s, cats[0]), Zone::Battlefield);
                assert!(s.stack.is_empty());
            });
        }
    }
}
