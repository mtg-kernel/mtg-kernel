//! Spell and battlefield colors at announcement, trigger placement and resolution.

use super::*;
use mtg_kernel::card_def::mana_color_mask;
use mtg_kernel::effect::{
    validate_pending_effect_choice, EffectTargetCandidate, EffectTargetSelectionPurpose,
    PendingEffectChoice,
};
use mtg_kernel::standard_cards_v1::StandardTargetV1;
use mtg_kernel::state::{AbilitySourceContractV4, StackTargetContractV4};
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
                    if lattice_last {
                        // The copy can also target the colorless original (#1454).
                        targets.push(Target::Object(consign));
                    }
                    assert_eq!(
                        prompt,
                        Decision::ChooseEffectTargets {
                            player: opponent,
                            source: consign,
                            selected_count: 0,
                            min_targets: 0,
                            max_targets: 1,
                            legal_targets: targets,
                            can_finish: true,
                        }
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
    bolt_cat_and_transform(state, player, ajani);
    settled(state);
    assert_eq!(state.objects.get(ajani).v4.face_index, 1);
    assert!(named(state, player, "Cat Warrior Token").is_empty());
    ajani
}

fn bolt_cat_and_transform(state: &mut GameState, player: PlayerId, ajani: ObjectId) {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reload {
    Live,
    BeforeZero,
    Targeting,
    Targeted,
    AfterFlicker,
    AfterStifle,
}

// Each replay crosses exactly one JSON boundary.
fn check_reloads(state: &GameState, cuts: &[Reload], play: impl Fn(&mut GameState, Reload)) {
    let mut live = state.clone();
    play(&mut live, Reload::Live);
    for &cut in cuts {
        let mut copy = state.clone();
        play(&mut copy, cut);
        assert_eq!(copy.state_hash(), live.state_hash(), "{cut:?}");
    }
}

fn activate_zero(state: &mut GameState, ajani: ObjectId) -> AbilitySourceContractV4 {
    let original = AbilitySourceContractV4::capture(state, ajani);
    activate(state, ajani, 1, &[]);
    priority_checkpoint(state, false);
    assert_eq!(state.stack.len(), 1);
    let zero = &state.stack[0];
    assert_eq!(zero.kind, StackItemKind::ActivatedAbility);
    assert_eq!(zero.v4.activated_ability_index, Some(1));
    assert_eq!(zero.v4.ability_source_contract, Some(original));
    original
}

fn target_ajani_damage(
    state: &mut GameState,
    original: AbilitySourceContractV4,
    reload: Reload,
) -> ObjectId {
    let player = original.controller;
    let ajani = original.source;
    let prompt = settle(state);
    let cats = named(state, player, "Cat Warrior Token");
    assert_eq!(cats.len(), 1);
    let cat = cats[0];
    assert!(state.objects.get(cat).v4.is_token);
    let mut targets = vec![Target::Player(P0), Target::Player(P1)];
    for seat in [P0, P1] {
        if seat == player {
            targets.extend([Target::Object(ajani), Target::Object(cat)]);
        } else {
            targets.extend(named(state, seat, PAINTER).into_iter().map(Target::Object));
        }
    }
    assert_eq!(prompt, Some(target_prompt(player, ajani, targets)));
    assert_eq!(Some(checkpoint(state, reload == Reload::Targeting)), prompt);
    assert_eq!(state.engine.pending_triggers.len(), 1);
    assert_eq!(
        state.engine.pending_triggers[0].source_contract,
        Some(original)
    );
    let target = Target::Player(player.opponent());
    act(state, Action::ChooseTarget(target));
    priority_checkpoint(state, reload == Reload::Targeted);
    assert_eq!(state.stack.len(), 1);
    let damage = &state.stack[0];
    assert_eq!(damage.kind, StackItemKind::TriggeredAbility);
    assert_eq!(damage.source, ajani);
    assert_eq!(damage.targets, [target]);
    assert_eq!(damage.v4.ability_source_contract, Some(original));
    cat
}

// Leave the original activation or damage trigger on the stack.
fn resolve_response(state: &mut GameState, reload: bool) {
    act(state, Action::Pass);
    act(state, Action::Pass);
    priority_checkpoint(state, reload);
}

fn flicker_ajani(
    state: &mut GameState,
    original: AbilitySourceContractV4,
    other: ObjectId,
    reload: Reload,
) -> Target {
    let ajani = original.source;
    let pending = state.stack[0].clone();
    let flicker = put(state, original.controller, "Ghostly Flicker", Zone::Hand);
    let targets = [Target::Object(ajani), Target::Object(other)];
    cast(state, flicker, &targets);
    priority_checkpoint(state, false);
    assert_eq!(state.stack.last().unwrap().targets, targets);
    resolve_response(state, reload == Reload::AfterFlicker);
    assert_eq!(zone(state, flicker), Zone::Graveyard);
    assert_eq!(state.objects.get(ajani).v4.face_index, 0);
    assert_eq!(power_toughness(state, ajani), (1, 2));
    let returned = AbilitySourceContractV4 {
        zone_change_count: original.zone_change_count + 2,
        ..original
    };
    assert_eq!(AbilitySourceContractV4::capture(state, ajani), returned);
    assert_eq!(state.stack.len(), 2);
    assert_eq!(state.stack[0], pending);
    let entry = &state.stack[1];
    assert_eq!(entry.source, ajani);
    assert!(entry.targets.is_empty());
    assert_eq!(entry.v4.ability_source_contract, Some(returned));
    let entry_id = top_trigger(state).unwrap();
    assert_ne!(entry_id, Target::StackItem(pending.v4.stack_item_id));
    entry_id
}

fn disenchant(state: &mut GameState, target: ObjectId) {
    let player = state.active_player;
    let spell = put(state, player, "Disenchant", Zone::Hand);
    pool(state, player, &[W], 1);
    cast(state, spell, &[Target::Object(target)]);
    resolve_response(state, false);
    assert_eq!(zone(state, target), Zone::Graveyard);
    assert_eq!(state.players[player.index()].mana_pool, [0; 6]);
}

fn check_ajani_damage(state: &mut GameState, original: AbilitySourceContractV4, amount: i32) {
    let player = original.controller;
    let opponent = player.opponent();
    let start = state.engine.event_history.len();
    settled(state);
    let damage: Vec<_> = state.engine.event_history[start..]
        .iter()
        .filter_map(|event| match event {
            CommittedEvent::Damage {
                source,
                target,
                amount,
            } => Some((*source, *target, *amount)),
            _ => None,
        })
        .collect();
    let expected = (amount > 0).then_some((original.source, Target::Player(opponent), amount));
    assert_eq!(damage, expected.as_slice());
    assert_eq!(state.players[player.index()].life, 20);
    assert_eq!(state.players[opponent.index()].life, 20 - amount);
    assert!(state.stack.is_empty());
}

#[test]
fn ajani_damage_counts_a_returned_pariah_after_stifling_only_the_new_trigger() {
    use Reload::*;
    for player in [P0, P1] {
        let opponent = player.opponent();
        let mut state = with_sources(opponent, &[LATTICE, PAINTER]);
        pass_until(&mut state, |s| {
            s.active_player == player && s.step == Step::Main1
        });
        let painter = named(&state, opponent, PAINTER)[0];
        let lattice = named(&state, opponent, LATTICE)[0];
        let ajani = transform_ajani(&mut state, player);

        // The original Avenger alone cannot satisfy the intervening condition.
        check_reloads(&state, &[Targeting, Targeted], |s, reload| {
            let original = activate_zero(s, ajani);
            let cat = target_ajani_damage(s, original, reload);
            disenchant(s, painter);
            disenchant(s, lattice);
            assert_eq!(AbilitySourceContractV4::capture(s, ajani), original);
            assert_eq!(
                engine::object_color_mask(s, ajani),
                mana_color_mask(R) | mana_color_mask(W)
            );
            assert_eq!(engine::object_color_mask(s, cat), mana_color_mask(W));
            check_ajani_damage(s, original, 0);
        });

        // The damage trigger does not require Ajani to remain on the battlefield.
        check_reloads(&state, &[Targeting, Targeted], |s, reload| {
            let original = activate_zero(s, ajani);
            let cat = target_ajani_damage(s, original, reload);
            disenchant(s, ajani);
            assert_eq!(s.players[player.index()].battlefield, [cat]);
            assert_eq!(engine::object_color_mask(s, cat), mana_color_mask(R));
            check_ajani_damage(s, original, 1);
        });

        for name in ["Black Lotus", "Lotus Petal"] {
            let artifact = put(&mut state, player, name, Zone::Hand);
            cast(&mut state, artifact, &[]);
            settled(&mut state);
            act(&mut state, Action::ActivateManaAbilityChoice(artifact, U));
            assert_eq!(zone(&state, artifact), Zone::Graveyard);
        }
        assert_eq!(state.players[player.index()].battlefield, [ajani]);
        assert_eq!(state.players[player.index()].mana_pool[U.pool_index()], 4);
        let original = activate_zero(&mut state, ajani);
        for (stifle, remove_painter, amount) in
            [(true, false, 1), (false, false, 2), (true, true, 0)]
        {
            let mut cuts = vec![Targeting, Targeted, AfterFlicker];
            if stifle {
                cuts.push(AfterStifle);
            }
            check_reloads(&state, &cuts, |s, reload| {
                let cat = target_ajani_damage(s, original, reload);
                assert_eq!(engine::object_color_mask(s, cat), mana_color_mask(R));
                let damage = s.stack[0].clone();
                let damage_id = top_trigger(s).unwrap();
                let entry_id = flicker_ajani(s, original, cat, reload);
                assert_eq!(s.players[player.index()].mana_pool[U.pool_index()], 1);
                assert_eq!(s.players[player.index()].battlefield, [ajani]);
                // A ceased token retains its last zone marker outside the live exile list.
                assert_eq!(zone(s, cat), Zone::Exile);
                assert!(!s.exile.contains(&cat));
                assert_eq!(engine::object_color_mask(s, ajani), mana_color_mask(R));

                if stifle {
                    let spell = put(s, player, "Stifle", Zone::Hand);
                    cast(s, spell, &[]);
                    assert_eq!(
                        next(s),
                        target_prompt(player, spell, vec![damage_id, entry_id])
                    );
                    act(s, Action::ChooseTarget(entry_id));
                    priority_checkpoint(s, false);
                    assert_eq!(s.stack.last().unwrap().targets, [entry_id]);
                    assert_eq!(s.players[player.index()].mana_pool, [0; 6]);
                    resolve_response(s, reload == AfterStifle);
                    assert_eq!(zone(s, spell), Zone::Graveyard);
                    assert_eq!(s.players[player.index()].battlefield, [ajani]);
                } else {
                    resolve_response(s, false);
                    let cats = named(s, player, "Cat Warrior Token");
                    assert_eq!(cats.len(), 1);
                    assert_ne!(cats[0], cat);
                    assert_eq!(s.players[player.index()].battlefield, [ajani, cats[0]]);
                }
                if remove_painter {
                    disenchant(s, painter);
                    assert_eq!(zone(s, lattice), Zone::Battlefield);
                    assert_eq!(engine::object_color_mask(s, ajani), 0);
                }
                assert_eq!(s.stack, [damage]);
                check_ajani_damage(s, original, amount);
            });
        }
    }
}

#[test]
fn ajani_zero_counts_a_returned_avenger_before_creating_the_damage_trigger() {
    use Reload::*;
    for player in [P0, P1] {
        let mut state = with_sources(player, &[LATTICE]);
        let lattice = named(&state, player, LATTICE)[0];
        let ajani = transform_ajani(&mut state, player);
        let original = activate_zero(&mut state, ajani);
        let zero = state.stack[0].clone();

        // The same physical card and face, with or without two trips through exile.
        for (returned, changes, damage) in [(false, 0, 0), (true, 4, 1)] {
            let cuts = if returned {
                &[AfterFlicker, BeforeZero, Targeting, Targeted][..]
            } else {
                &[BeforeZero]
            };
            check_reloads(&state, cuts, |s, reload| {
                if returned {
                    pool(s, player, &[U], 2);
                    flicker_ajani(s, original, lattice, reload);
                    assert_eq!(zone(s, lattice), Zone::Battlefield);
                    assert_eq!(s.players[player.index()].mana_pool, [0; 6]);
                    resolve_response(s, false);
                    bolt_cat_and_transform(s, player, ajani);
                    priority_checkpoint(s, false);
                }
                disenchant(s, lattice);
                priority_checkpoint(s, reload == BeforeZero);
                assert_eq!(s.stack.len(), 1);
                assert_eq!(s.stack[0], zero);
                assert_eq!(s.players[player.index()].battlefield, [ajani]);
                let live = s.objects.get(ajani);
                assert_eq!(live.v4.face_index, 1);
                assert_eq!(live.zone_change_count, original.zone_change_count + changes);
                assert_eq!(
                    engine::object_color_mask(s, ajani),
                    mana_color_mask(R) | mana_color_mask(W)
                );
                if returned {
                    target_ajani_damage(s, original, reload);
                }
                check_ajani_damage(s, original, damage);
                let cats = named(s, player, "Cat Warrior Token");
                assert_eq!(cats.len(), 1);
                assert_eq!(engine::object_color_mask(s, cats[0]), mana_color_mask(W));
            });
        }
    }
}

// ---- The Replicate copy of Consign to Memory and its original (#1454) ----------

/// `player` casts Up the Beanstalk. Returns its entry trigger, alone on the
/// stack, and the card that trigger would draw.
fn beanstalk_entry(state: &mut GameState, player: PlayerId) -> (Target, ObjectId) {
    let bean = put(state, player, "Up the Beanstalk", Zone::Hand);
    pool(state, player, &[G], 1);
    cast(state, bean, &[]);
    pass_until(state, |s| top_trigger(s).is_some());
    assert_eq!(state.stack.len(), 1);
    let top = state.players[player.index()].library[0];
    (top_trigger(state).unwrap(), top)
}

/// The player with priority casts `consign` and pays Replicate `copies`
/// times. `menu` is the whole announcement, which never lists the spell
/// itself; its first entry becomes the target.
fn replicate_consign(state: &mut GameState, consign: ObjectId, menu: &[Target], copies: u8) {
    let Decision::CastSpellOrPass { player, .. } = next(state) else {
        panic!("expected priority");
    };
    pool(state, player, &[U], copies);
    cast(state, consign, &[]);
    assert_eq!(next(state), target_prompt(player, consign, menu.to_vec()));
    act(state, Action::ChooseTarget(menu[0]));
    assert_eq!(
        next(state),
        Decision::ChooseEffectOption {
            player,
            source: consign,
            option_count: u16::from(copies) + 1,
        }
    );
    act(state, Action::ChooseEffectOption(u16::from(copies)));
}

/// Passes to the target choice of the next copy, which `source`'s ability
/// makes for `player`, and checks the exact menu in order.
fn expect_copy_menu(
    state: &mut GameState,
    reload: bool,
    player: PlayerId,
    source: ObjectId,
    menu: &[Target],
) {
    let prompt = settle(state).expect("the copy's target choice");
    assert_eq!(
        prompt,
        Decision::ChooseEffectTargets {
            player,
            source,
            selected_count: 0,
            min_targets: 0,
            max_targets: 1,
            legal_targets: menu.to_vec(),
            can_finish: true,
        }
    );
    assert_eq!(checkpoint(state, reload), prompt);
}

fn stack_target(state: &GameState, index: usize) -> Target {
    Target::StackItem(state.stack[index].v4.stack_item_id)
}

/// Both players pass and the top stack item resolves.
fn resolve_top(state: &mut GameState, reload: bool) {
    act(state, Action::Pass);
    act(state, Action::Pass);
    priority_checkpoint(state, reload);
}

fn draws_of(state: &GameState, player: PlayerId, card: ObjectId) -> usize {
    let draw = CommittedEvent::Draw {
        player,
        object: Some(card),
    };
    let history = &state.engine.event_history;
    history.iter().filter(|event| **event == draw).count()
}

#[test]
fn issue1454_replicate_copy_may_counter_its_colorless_original() {
    for player in [P0, P1] {
        let opponent = player.opponent();
        for counter_original in [true, false] {
            let mut state = with_sources(player, &[LATTICE]);
            let (trigger, top) = beanstalk_entry(&mut state, player);
            let consign = put(&mut state, opponent, "Consign to Memory", Zone::Hand);
            let original_target = Target::Object(consign);
            act(&mut state, Action::Pass);
            replicate_consign(&mut state, consign, &[trigger], 1);
            play_both(state, |s, reload| {
                priority_checkpoint(s, reload);
                assert_eq!(s.priority_player, opponent);
                assert_eq!(s.players[opponent.index()].mana_pool, [0; 6]);
                assert_eq!(s.stack.len(), 3);
                assert_eq!(stack_target(s, 0), trigger);
                let original = s.stack[1].clone();
                assert_eq!(original.kind, StackItemKind::Spell);
                assert_eq!(original.source, consign);
                assert_eq!(s.stack[2].kind, StackItemKind::TriggeredAbility);
                assert_eq!(s.stack[2].source, consign);
                let replicate = s.stack[2].v4.stack_item_id;
                assert_eq!(engine::object_color_mask(s, consign), 0);

                expect_copy_menu(s, reload, opponent, consign, &[trigger, original_target]);
                let objects = s.objects.len();
                assert_eq!(s.engine.next_stack_item_id, replicate.0);
                let target = if counter_original {
                    act(s, Action::ChooseEffectTarget(original_target));
                    original_target
                } else {
                    act(s, Action::FinishEffectSelection);
                    trigger
                };
                priority_checkpoint(s, reload);
                assert_eq!(s.stack.len(), 3);
                assert_eq!(stack_target(s, 0), trigger);
                assert_eq!(s.stack[1], original);
                let copy = s.stack[2].clone();
                assert!(copy.is_copy);
                assert_eq!(copy.controller, opponent);
                assert_eq!(copy.v4.stack_item_id.0, replicate.0 + 1);
                assert_eq!(s.engine.next_stack_item_id, replicate.0 + 1);
                assert_eq!(copy.source.0 as usize, objects);
                assert_eq!(s.objects.len(), objects + 1);
                assert_eq!(copy.targets, [target]);
                assert_eq!(copy.v4.target_contracts.len(), 1);
                assert_eq!(
                    copy.v4.target_contracts.first().copied(),
                    StackTargetContractV4::try_capture(s, target)
                );

                resolve_top(s, reload);
                assert_eq!(s.stack.len(), 1);
                if counter_original {
                    assert_eq!(stack_target(s, 0), trigger);
                    assert_eq!(zone(s, consign), Zone::Graveyard);
                } else {
                    let left = s.stack[0].v4.stack_item_id;
                    assert_eq!(left, original.v4.stack_item_id);
                    assert_eq!(zone(s, consign), Zone::Stack);
                }
                assert_eq!(draws_of(s, player, top), 0);

                settled(s);
                assert_eq!(zone(s, consign), Zone::Graveyard);
                assert_eq!(hand_contains(s, player, top), counter_original);
                assert_eq!(draws_of(s, player, top), usize::from(counter_original));
                assert_eq!(s.objects.len(), objects + 1);
                assert_eq!(s.engine.next_stack_item_id, replicate.0 + 1);
            });
        }
    }
}

#[test]
fn issue1454_each_replicate_copy_sees_the_original_below_earlier_copies() {
    for player in [P0, P1] {
        let opponent = player.opponent();
        let mut state = with_sources(player, &[LATTICE]);
        let (trigger, top) = beanstalk_entry(&mut state, player);
        let consign = put(&mut state, opponent, "Consign to Memory", Zone::Hand);
        let original = Target::Object(consign);
        act(&mut state, Action::Pass);
        replicate_consign(&mut state, consign, &[trigger], 2);
        play_both(state, |s, reload| {
            expect_copy_menu(s, reload, opponent, consign, &[trigger, original]);
            act(s, Action::FinishEffectSelection);
            let _ = next(s);
            // The first copy is on the stack above the original.
            assert!(s.stack[2].is_copy);
            let first = s.stack[2].source;
            let menu = [trigger, original, Target::Object(first)];
            expect_copy_menu(s, reload, opponent, consign, &menu);
            act(s, Action::ChooseEffectTarget(original));
            priority_checkpoint(s, reload);
            assert_eq!(s.stack.len(), 4);
            assert_eq!(s.stack[2].source, first);
            assert_eq!(s.stack[2].targets, [trigger]);
            assert!(s.stack[3].is_copy);
            assert_eq!(s.stack[3].targets, [original]);

            resolve_top(s, reload);
            assert_eq!(s.stack.len(), 2);
            assert_eq!(stack_target(s, 0), trigger);
            assert_eq!(s.stack[1].source, first);
            assert_eq!(zone(s, consign), Zone::Graveyard);
            settled(s);
            assert_eq!(zone(s, top), Zone::Library, "the first copy countered it");
        });
    }
}

/// The active player answers their own entry trigger with Consign to Memory
/// while controlling Chandra, Hope's Beacon. Both abilities copy the same
/// spell, but only its own Replicate trigger offers the original.
///
/// When Chandra's ability resolves first, the original is still on the stack
/// and colorless, so by the rules her copy could target it. This test pins
/// today's answer, a known gap (#1505). When the Replicate copy resolves
/// first, the original is already gone and her menu is right.
#[test]
fn issue1454_original_keeps_its_stack_place_and_chandra_never_offers_it() {
    for player in [P0, P1] {
        let opponent = player.opponent();
        for chandra_first in [true, false] {
            let mut state = with_sources(player, &[LATTICE]);
            let chandra = put(&mut state, player, "Chandra, Hope's Beacon", Zone::Hand);
            pool(&mut state, player, &[R, R], 4);
            cast(&mut state, chandra, &[]);
            settled(&mut state);
            assert_eq!(zone(&state, chandra), Zone::Battlefield);
            let (trigger, top) = beanstalk_entry(&mut state, player);
            act(&mut state, Action::Pass);
            let burn = put(&mut state, opponent, "Lightning Bolt", Zone::Hand);
            pool(&mut state, opponent, &[R], 0);
            cast(&mut state, burn, &[Target::Player(player)]);
            let burn_target = Target::Object(burn);
            priority_checkpoint(&mut state, false);
            act(&mut state, Action::Pass);
            let consign = put(&mut state, player, "Consign to Memory", Zone::Hand);
            let original = Target::Object(consign);
            replicate_consign(&mut state, consign, &[trigger, burn_target], 1);
            play_both(state, |s, reload| {
                let Decision::OrderTriggers { pending, .. } = next(s) else {
                    panic!("expected both copy triggers");
                };
                assert_eq!(pending.len(), 2);
                let replicate = usize::from(pending[1].source == consign);
                assert_eq!(pending[replicate].source, consign);
                assert_eq!(pending[1 - replicate].source, chandra);
                // The first listed trigger goes on the stack first.
                let order = if chandra_first {
                    vec![replicate, 1 - replicate]
                } else {
                    vec![1 - replicate, replicate]
                };
                act(s, Action::OrderTriggers(order));
                priority_checkpoint(s, reload);
                assert_eq!(s.stack.len(), 5);
                assert_eq!(stack_target(s, 0), trigger);
                assert_eq!(s.stack[1].source, burn);
                assert_eq!(s.stack[2].source, consign);
                let waiting = stack_target(s, 3);

                if chandra_first {
                    let menu = [trigger, burn_target, waiting];
                    expect_copy_menu(s, reload, player, chandra, &menu);
                    act(s, Action::FinishEffectSelection);
                    // Chandra's copy counters the entry trigger, then the
                    // Replicate trigger resolves.
                    expect_copy_menu(s, reload, player, consign, &[burn_target, original]);
                    act(s, Action::ChooseEffectTarget(original));
                } else {
                    let menu = [trigger, burn_target, original, waiting];
                    expect_copy_menu(s, reload, player, consign, &menu);
                    act(s, Action::ChooseEffectTarget(original));
                    // The copy counters the original before Chandra's trigger
                    // resolves.
                    expect_copy_menu(s, reload, player, chandra, &[trigger, burn_target]);
                    assert_eq!(zone(s, consign), Zone::Graveyard);
                    act(s, Action::FinishEffectSelection);
                }
                priority_checkpoint(s, reload);
                settled(s);
                assert_eq!(zone(s, consign), Zone::Graveyard);
                assert_eq!(zone(s, burn), Zone::Graveyard);
                assert_eq!(zone(s, top), Zone::Library, "entry draw was countered");
                assert_eq!(s.players[player.index()].life, 17);
                assert_eq!(s.players[player.index()].mana_pool, [0; 6]);
            });
        }
    }
}

#[test]
fn issue1454_original_is_offered_only_while_it_is_colorless() {
    for player in [P0, P1] {
        let opponent = player.opponent();
        for (order, remove, offered) in [
            (&[][..], None, false),
            (&[PAINTER, LATTICE], None, true),
            (&[LATTICE, PAINTER], None, false),
            (&[LATTICE], Some(LATTICE), false),
            (&[LATTICE, PAINTER], Some(PAINTER), true),
        ] {
            let mut state = with_sources(player, order);
            let (trigger, top) = beanstalk_entry(&mut state, player);
            let consign = put(&mut state, opponent, "Consign to Memory", Zone::Hand);
            act(&mut state, Action::Pass);
            replicate_consign(&mut state, consign, &[trigger], 1);
            play_both(state, |s, reload| {
                priority_checkpoint(s, reload);
                if let Some(name) = remove {
                    remove_in_response(s, name, reload);
                }
                let mut menu = vec![trigger];
                if offered {
                    menu.push(Target::Object(consign));
                }
                expect_copy_menu(s, reload, opponent, consign, &menu);
                assert_eq!(
                    engine::object_color_mask(s, consign) == 0,
                    offered,
                    "{order:?} {remove:?}"
                );
                act(s, Action::FinishEffectSelection);
                priority_checkpoint(s, reload);
                assert_eq!(s.stack[2].targets, [trigger]);
                settled(s);
                assert_eq!(zone(s, consign), Zone::Graveyard);
                assert_eq!(zone(s, top), Zone::Library, "entry draw was countered");
            });
        }
    }
}

#[test]
fn issue1454_countered_original_is_not_offered() {
    for player in [P0, P1] {
        let opponent = player.opponent();
        let mut state = with_sources(player, &[LATTICE]);
        let (trigger, top) = beanstalk_entry(&mut state, player);
        let consign = put(&mut state, opponent, "Consign to Memory", Zone::Hand);
        act(&mut state, Action::Pass);
        replicate_consign(&mut state, consign, &[trigger], 1);
        let counter = put(&mut state, player, "Counterspell", Zone::Hand);
        pool(&mut state, player, &[U, U], 0);
        play_both(state, |s, reload| {
            priority_checkpoint(s, reload);
            act(s, Action::Pass);
            cast(s, counter, &[Target::Object(consign)]);
            priority_checkpoint(s, reload);
            resolve_top(s, reload);
            assert_eq!(s.stack.len(), 2);
            assert_eq!(zone(s, consign), Zone::Graveyard);
            expect_copy_menu(s, reload, opponent, consign, &[trigger]);
            act(s, Action::FinishEffectSelection);
            settled(s);
            assert_eq!(zone(s, top), Zone::Library, "entry draw was countered");
        });
    }
}

/// Remand returns Consign to Memory while its first Replicate trigger waits,
/// and the same card is cast again (CR 400.7). Each trigger may offer only
/// the exact spell that produced it.
#[test]
fn issue1454_recast_original_belongs_only_to_its_own_replicate_trigger() {
    for player in [P0, P1] {
        let opponent = player.opponent();
        let mut state = with_sources(player, &[LATTICE]);
        let (trigger, _) = beanstalk_entry(&mut state, player);
        act(&mut state, Action::Pass);
        let burn = put(&mut state, opponent, "Lightning Bolt", Zone::Hand);
        pool(&mut state, opponent, &[R], 0);
        cast(&mut state, burn, &[Target::Player(player)]);
        let burn_target = Target::Object(burn);
        let consign = put(&mut state, opponent, "Consign to Memory", Zone::Hand);
        let recast = Target::Object(consign);
        replicate_consign(&mut state, consign, &[trigger, burn_target], 1);
        let remand = put(&mut state, player, "Remand", Zone::Hand);
        pool(&mut state, player, &[U], 1);
        play_both(state, |s, reload| {
            priority_checkpoint(s, reload);
            assert_eq!(s.stack.len(), 4);
            let first = s.stack[2].v4.stack_item_id;
            let first_generation = s.objects.get(consign).zone_change_count;
            let first_replicate = stack_target(s, 3);
            act(s, Action::Pass);
            cast(s, remand, &[recast]);
            priority_checkpoint(s, reload);
            resolve_top(s, reload);
            assert!(hand_contains(s, opponent, consign));
            assert_eq!(s.stack.len(), 3);
            assert_eq!(stack_target(s, 2), first_replicate);
            let top = s.players[player.index()].library[0];

            act(s, Action::Pass);
            let menu = [trigger, burn_target, first_replicate];
            replicate_consign(s, consign, &menu, 1);
            priority_checkpoint(s, reload);
            assert_eq!(s.stack.len(), 5);
            assert_eq!(s.stack[3].source, consign);
            assert_ne!(s.stack[3].v4.stack_item_id, first);
            assert!(s.objects.get(consign).zone_change_count > first_generation);

            // The first trigger's menu while the second cast is on the stack.
            // That cast always goes above the first trigger, so play never
            // reaches this: a separate copy of the game moves the trigger up.
            let mut early = s.clone();
            let row = early.stack.remove(2);
            early.stack.push(row);
            assert_eq!(stack_target(&early, 4), first_replicate);
            let menu = [trigger, burn_target, stack_target(&early, 3)];
            expect_copy_menu(&mut early, reload, opponent, consign, &menu);
            assert_eq!(zone(&early, consign), Zone::Stack);

            // The second trigger's copy counters the second cast.
            let menu = [trigger, burn_target, first_replicate, recast];
            expect_copy_menu(s, reload, opponent, consign, &menu);
            act(s, Action::ChooseEffectTarget(recast));
            priority_checkpoint(s, reload);
            resolve_top(s, reload);
            assert_eq!(zone(s, consign), Zone::Graveyard);
            assert_eq!(s.stack.len(), 3);
            assert_eq!(stack_target(s, 2), first_replicate);

            // The first trigger's spell is gone. Its copy keeps the entry
            // trigger as its target.
            expect_copy_menu(s, reload, opponent, consign, &[trigger, burn_target]);
            act(s, Action::FinishEffectSelection);
            settled(s);
            assert_eq!(zone(s, top), Zone::Library, "entry draw was countered");
            assert_eq!(s.players[player.index()].life, 17);
        });
    }
}

/// Saves the game at its copy prompt with the prompt changed by `change`, and
/// loads it.
fn with_saved_prompt(
    state: &GameState,
    change: impl FnOnce(&mut PendingEffectChoice),
) -> GameState {
    let mut saved = state.clone();
    let pending = saved.engine.pending_effect.as_mut().unwrap();
    change(pending.choice.as_mut().unwrap());
    restored(&saved)
}

/// `with_saved_prompt`, changing only the selected candidates and the menu.
fn with_saved_menu(
    state: &GameState,
    change: impl FnOnce(&mut Vec<EffectTargetCandidate>, &mut Vec<EffectTargetCandidate>),
) -> GameState {
    with_saved_prompt(state, |prompt| {
        let PendingEffectChoice::SelectTargets {
            selected, legal, ..
        } = prompt
        else {
            panic!("expected the copy's target choice");
        };
        change(selected, legal);
    })
}

/// A save at the copy prompt loads only with every current candidate, each
/// as often as the game offers it, and none already selected: the first
/// answer completes this prompt. The menu's order does not matter. A prompt
/// whose copy already has its target is refused too: it has no answer.
#[test]
fn issue1454_saved_copy_menu_needs_each_candidate_once() {
    for player in [P0, P1] {
        let opponent = player.opponent();
        let mut state = with_sources(player, &[LATTICE]);
        let (trigger, _) = beanstalk_entry(&mut state, player);
        let consign = put(&mut state, opponent, "Consign to Memory", Zone::Hand);
        let original = Target::Object(consign);
        act(&mut state, Action::Pass);
        replicate_consign(&mut state, consign, &[trigger], 1);
        expect_copy_menu(&mut state, false, opponent, consign, &[trigger, original]);

        let trigger_twice = with_saved_menu(&state, |_, menu| menu[1] = menu[0].clone());
        let original_twice = with_saved_menu(&state, |_, menu| menu[0] = menu[1].clone());
        // The menu this prompt had before the original was offered.
        let trigger_only = with_saved_menu(&state, |_, menu| menu.truncate(1));
        let both_selected = with_saved_menu(&state, |selected, menu| selected.append(menu));
        let one_selected = with_saved_menu(&state, |selected, menu| selected.push(menu.remove(0)));
        // The copy's one target already filled in, so the menu is empty and
        // the choice could not be finished.
        let contract = StackTargetContractV4::try_capture(&state, original).unwrap();
        let already_filled = with_saved_prompt(&state, |prompt| {
            let PendingEffectChoice::SelectTargets {
                selected,
                legal,
                min_targets,
                max_targets,
                ordered,
                purpose: EffectTargetSelectionPurpose::CopyTarget { choice },
                ..
            } = prompt
            else {
                panic!("expected the copy's target choice");
            };
            choice.targets = vec![original];
            choice.contracts = vec![contract];
            selected.clear();
            legal.clear();
            *min_targets = 1;
            *max_targets = 1;
            *ordered = false;
        });
        for mut changed in [
            trigger_twice,
            original_twice,
            trigger_only,
            both_selected,
            one_selected,
            already_filled,
        ] {
            assert_eq!(
                validate_pending_effect_choice(&changed),
                Err("copy target candidates changed".to_string())
            );
            let decision = engine::advance_until_decision(&mut changed);
            assert!(
                matches!(
                    decision,
                    Decision::Halted {
                        mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation,
                        ..
                    }
                ),
                "{decision:?}"
            );
        }

        let mut unchanged = with_saved_menu(&state, |_, _| {});
        assert_eq!(next(&mut unchanged), next(&mut state));
        let mut reordered = with_saved_menu(&state, |_, menu| menu.swap(0, 1));
        assert_eq!(validate_pending_effect_choice(&reordered), Ok(()));
        for branch in [&mut state, &mut unchanged, &mut reordered] {
            act(branch, Action::ChooseEffectTarget(original));
            settled(branch);
            assert_eq!(zone(branch, consign), Zone::Graveyard);
        }
        assert_eq!(unchanged.state_hash(), state.state_hash());
        assert_eq!(reordered.state_hash(), state.state_hash());
    }
}

/// Lutri copies an unreplicated Consign to Memory. Today the entry trigger is
/// the copy's only offered target, so there is no choice.
///
/// The original is still on the stack and colorless, so by the rules Lutri's
/// copy could target it. This test pins today's answer, the same known gap
/// as Chandra's (#1505).
#[test]
fn issue1454_lutri_copy_still_excludes_the_original() {
    for player in [P0, P1] {
        let opponent = player.opponent();
        let mut state = with_sources(player, &[LATTICE]);
        let (trigger, top) = beanstalk_entry(&mut state, player);
        let consign = put(&mut state, opponent, "Consign to Memory", Zone::Hand);
        let lutri = put(&mut state, opponent, "Lutri, the Spellchaser", Zone::Hand);
        pool(&mut state, opponent, &[U], 0);
        act(&mut state, Action::Pass);
        cast(&mut state, consign, &[trigger]);
        play_both(state, |s, reload| {
            priority_checkpoint(s, reload);
            assert_eq!(s.stack.len(), 2);
            pool(s, opponent, &[U, U], 1);
            cast(s, lutri, &[]);
            let Some(Decision::ChooseTargets { legal_targets, .. }) = settle(s) else {
                panic!("expected the target of Lutri's trigger");
            };
            assert_eq!(legal_targets, [Target::Object(consign)]);
            act(s, Action::ChooseTarget(Target::Object(consign)));
            priority_checkpoint(s, reload);
            assert_eq!(s.stack.len(), 3);
            assert_eq!(s.stack[2].source, lutri);
            resolve_top(s, reload);
            assert_eq!(s.stack.len(), 3);
            assert_eq!(s.stack[1].source, consign);
            assert!(s.stack[2].is_copy);
            assert_eq!(s.stack[2].targets, [trigger]);
            settled(s);
            assert_eq!(zone(s, consign), Zone::Graveyard);
            assert_eq!(zone(s, top), Zone::Library, "entry draw was countered");
        });
    }
}

/// Another Replicate card, whose printed targets already include every spell
/// on the stack, keeps its menu: the burn spell and the original, once each.
#[test]
fn issue1454_lose_focus_replicate_menu_is_unchanged() {
    for player in [P0, P1] {
        let opponent = player.opponent();
        let mut state = with_sources(player, &[]);
        let burn = bolt(&mut state, Target::Player(opponent));
        let burn_target = Target::Object(burn);
        let focus = put(&mut state, opponent, "Lose Focus", Zone::Hand);
        pool(&mut state, opponent, &[U, U], 1);
        priority_checkpoint(&mut state, false);
        act(&mut state, Action::Pass);
        cast(&mut state, focus, &[burn_target]);
        assert_eq!(
            next(&mut state),
            Decision::ChooseEffectOption {
                player: opponent,
                source: focus,
                option_count: 2,
            }
        );
        act(&mut state, Action::ChooseEffectOption(1));
        play_both(state, |s, reload| {
            priority_checkpoint(s, reload);
            let menu = [burn_target, Target::Object(focus)];
            expect_copy_menu(s, reload, opponent, focus, &menu);
            act(s, Action::FinishEffectSelection);
            settle_first(s);
            assert_eq!(zone(s, burn), Zone::Graveyard);
            assert_eq!(zone(s, focus), Zone::Graveyard);
            assert_eq!(s.players[opponent.index()].life, 20);
        });
    }
}
