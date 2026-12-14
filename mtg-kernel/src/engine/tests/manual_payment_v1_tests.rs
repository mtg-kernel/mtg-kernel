use super::{card_id_by_name, put_in_hand, put_on_battlefield};
use crate::engine::manual_payment_v1::{choices, commit, Choice};
use crate::engine::{advance_until_decision, step, Action, Decision};
use crate::event::CommittedEvent;
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor::{self, B, R, U};
use crate::state::{GameState, Step, Target, Zone};
use crate::step_bound_v1;

fn main_phase(actor: PlayerId) -> GameState {
    let forest = card_id_by_name("Forest").unwrap();
    let mut game = GameState::new_from_libraries_with_starting_player_v1(
        &[forest; 20],
        &[forest; 20],
        crate::rl::card_name,
        1243,
        actor,
    );
    game.step = Step::Main1;
    game
}

fn priority(game: &mut GameState, actor: PlayerId) -> Vec<ObjectId> {
    let decision = advance_until_decision(game);
    let Decision::CastSpellOrPass {
        player,
        castable_spells,
        ..
    } = decision
    else {
        panic!("expected priority, got {decision:?}");
    };
    assert_eq!(player, actor);
    castable_spells
}

fn tap(game: &GameState, source: ObjectId, color: ManaColor) -> Choice {
    Choice::Tap {
        source,
        zone_change_count: game.objects.get(source).zone_change_count,
        color,
    }
}

fn assert_refused(game: &mut GameState, choice: Choice) {
    let before = game.clone();
    let work = game.engine.event_history.step_budget_v1();
    assert!(commit(game, choice).is_err(), "accepted {choice:?}");
    assert_eq!(*game, before);
    assert_eq!(game.engine.event_history.step_budget_v1(), work);
    assert!(matches!(
        game.engine.event_history.issuance_v1(),
        step_bound_v1::IssuanceV1::Unissued
    ));
}

#[derive(Clone, Copy)]
struct Response {
    land: ObjectId,
    color: ManaColor,
    spell: ObjectId,
    target: Option<Target>,
}

// The caller has just obtained priority. Try both payments from the same
// staged spell, including the two ways to mix a floating unit and a land.
fn exercise_spellbomb(game: &GameState, bomb: ObjectId, responses: [Response; 2]) {
    let actor = game.priority_player;
    for floating in [[false, false], [true, false], [false, true], [true, true]] {
        let mut staged = game.clone();
        for (i, response) in responses.iter().enumerate() {
            if floating[i] {
                step(&mut staged, Action::ActivateManaAbility(response.land)).unwrap();
                assert!(priority(&mut staged, actor).contains(&bomb));
            }
        }
        step(&mut staged, Action::CastSpell(bomb)).unwrap();
        let stack_id = staged.stack.last().unwrap().v4.stack_item_id;
        let checkpoint = staged.clone();
        let budget = staged.engine.event_history.step_budget_v1();
        let offered = choices(&staged).unwrap();
        assert_eq!(staged, checkpoint);
        assert_eq!(staged.engine.event_history.step_budget_v1(), budget);
        assert_eq!(offered.len(), 2);
        let offset = staged.engine.event_history.len();
        let mut automatic = staged.clone();
        step_bound_v1::take_driver_counts_v1();
        let default_spells = priority(&mut automatic, actor);
        let default_work = step_bound_v1::take_driver_counts_v1();

        for i in 0..2 {
            let spent = responses[i];
            let kept = responses[1 - i];
            let choice = if floating[i] {
                Choice::Floating { color: spent.color }
            } else {
                tap(&staged, spent.land, spent.color)
            };
            assert!(
                offered.contains(&choice),
                "missing {choice:?} in {offered:?}"
            );
            let mut paid = staged.clone();
            step_bound_v1::take_driver_counts_v1();
            commit(&mut paid, choice).unwrap();
            assert!(paid.engine.pending_cast.is_none());
            assert!(choices(&paid).is_err());
            assert_refused(&mut paid, choice);
            let spells = priority(&mut paid, actor);
            let work = step_bound_v1::take_driver_counts_v1();
            assert_eq!(paid.stack.len(), 1);
            assert_eq!(paid.stack[0].source, bomb);
            assert_eq!(paid.stack[0].v4.stack_item_id, stack_id);
            assert_eq!(paid.objects.get(bomb).zone, Zone::Stack);
            assert!(paid.objects.get(spent.land).tapped);
            assert_eq!(paid.objects.get(kept.land).tapped, floating[1 - i]);
            let mut pool = [0; 6];
            pool[kept.color.pool_index()] = u8::from(floating[1 - i]);
            assert_eq!(paid.players[actor.index()].mana_pool, pool);
            let events = paid.engine.event_history.range_v2(offset..);
            let taps: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    CommittedEvent::Tap { object } => Some(*object),
                    _ => None,
                })
                .collect();
            let expected_tap = (!floating[i]).then_some(spent.land);
            assert_eq!(taps, expected_tap.as_slice());
            let casts = events.iter().filter(|event| {
                matches!(event, CommittedEvent::SpellCast { spell, controller }
                    if *spell == bomb && *controller == actor)
            });
            assert_eq!(casts.count(), 1);
            assert!(spells.contains(&kept.spell));
            assert!(!spells.contains(&spent.spell));

            // Automatic spending uses floating mana first. Of U/R or B/R,
            // it spends U or B before R. When no mana floats it taps the
            // first land put on the battlefield.
            let default_choice = match floating {
                [false, false] => i == 0,
                [true, true] => spent.color != R,
                _ => floating[i],
            };
            if default_choice {
                assert_eq!(spells, default_spells);
                assert_eq!(paid, automatic);
                assert_eq!(work, default_work);
            }
            if let Some(target) = kept.target {
                step(&mut paid, Action::CastSpell(kept.spell)).unwrap();
                let Decision::ChooseTargets {
                    player,
                    spell,
                    legal_targets,
                    ..
                } = advance_until_decision(&mut paid)
                else {
                    panic!("missing response targets")
                };
                assert_eq!((player, spell), (actor, kept.spell));
                assert!(legal_targets.contains(&target));
                step(&mut paid, Action::ChooseTarget(target)).unwrap();
            }
        }
    }
}

#[test]
fn spellbomb_preserves_brainstorm_or_bolt_with_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut game = main_phase(actor);
        let island = put_on_battlefield(&mut game, actor, "Island");
        let mountain = put_on_battlefield(&mut game, actor, "Mountain");
        let bomb = put_in_hand(&mut game, actor, "Nihil Spellbomb");
        let brainstorm = put_in_hand(&mut game, actor, "Brainstorm");
        let bolt = put_in_hand(&mut game, actor, "Lightning Bolt");
        assert!(priority(&mut game, actor).contains(&bomb));
        exercise_spellbomb(
            &game,
            bomb,
            [
                Response {
                    land: island,
                    color: U,
                    spell: brainstorm,
                    target: None,
                },
                Response {
                    land: mountain,
                    color: R,
                    spell: bolt,
                    target: Some(Target::Player(actor.opponent())),
                },
            ],
        );
    }
}

// Pass through Shaman's resolution and the opponent's turn to Vault.
fn to_second_main(game: &mut GameState, actor: PlayerId) {
    let turn = game.turn_key_v1();
    for _ in 0..128 {
        let action = match advance_until_decision(game) {
            Decision::CastSpellOrPass { player, .. }
                if game.turn_key_v1() > turn
                    && game.step == Step::Main1
                    && game.active_player == actor
                    && player == actor =>
            {
                return;
            }
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            other => panic!("unexpected decision before Vault: {other:?}"),
        };
        step(game, action).unwrap();
    }
    panic!("did not reach the caster's next main phase");
}

#[test]
fn affinity_shaman_then_all_eight_spellbomb_payments_with_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut game = main_phase(actor);
        let furnace = put_in_hand(&mut game, actor, "Great Furnace");
        let shaman = put_in_hand(&mut game, actor, "Krark-Clan Shaman");
        let vault = put_in_hand(&mut game, actor, "Vault of Whispers");
        let bomb = put_in_hand(&mut game, actor, "Nihil Spellbomb");
        let blast = put_in_hand(&mut game, actor, "Galvanic Blast");
        let toxin = put_in_hand(&mut game, actor, "Toxin Analysis");
        priority(&mut game, actor);
        step(&mut game, Action::PlayLand(furnace)).unwrap();
        assert!(priority(&mut game, actor).contains(&shaman));
        step(&mut game, Action::CastSpell(shaman)).unwrap();
        let only = tap(&game, furnace, R);
        assert_eq!(choices(&game).unwrap(), [only]);
        let mut auto = game.clone();
        commit(&mut game, only).unwrap();
        priority(&mut game, actor);
        priority(&mut auto, actor);
        assert_eq!(game, auto);
        assert!(game.objects.get(furnace).tapped);
        step(&mut game, Action::Pass).unwrap();
        to_second_main(&mut game, actor);
        assert_eq!(game.objects.get(shaman).zone, Zone::Battlefield);
        step(&mut game, Action::PlayLand(vault)).unwrap();
        assert!(priority(&mut game, actor).contains(&bomb));
        exercise_spellbomb(
            &game,
            bomb,
            [
                Response {
                    land: furnace,
                    color: R,
                    spell: blast,
                    target: Some(Target::Player(actor.opponent())),
                },
                Response {
                    land: vault,
                    color: B,
                    spell: toxin,
                    target: Some(Target::Object(shaman)),
                },
            ],
        );
    }
}

#[test]
fn invalid_or_stale_payments_leave_the_cast_and_work_untouched() {
    let actor = PlayerId::P0;
    let mut game = main_phase(actor);
    let foreign = put_on_battlefield(&mut game, actor.opponent(), "Island");
    let island = put_on_battlefield(&mut game, actor, "Island");
    let mountain = put_on_battlefield(&mut game, actor, "Mountain");
    let bomb = put_in_hand(&mut game, actor, "Nihil Spellbomb");
    priority(&mut game, actor);
    step(&mut game, Action::ActivateManaAbility(mountain)).unwrap();
    priority(&mut game, actor);
    step(&mut game, Action::CastSpell(bomb)).unwrap();
    let blue = tap(&game, island, U);
    let red = Choice::Floating { color: R };
    let offered = choices(&game).unwrap();
    assert!(offered.contains(&blue) && offered.contains(&red));
    for wrong in [
        tap(&game, island, R),
        tap(&game, foreign, U),
        tap(&game, mountain, R),
        Choice::Tap {
            source: ObjectId(u32::MAX),
            zone_change_count: 0,
            color: U,
        },
        Choice::Floating { color: U },
    ] {
        assert_refused(&mut game, wrong);
    }

    let mut changed = game.clone();
    changed.objects.get_mut(island).zone_change_count += 1;
    assert_refused(&mut changed, blue);
    let mut tapped = game.clone();
    tapped.objects.get_mut(island).tapped = true;
    assert_refused(&mut tapped, blue);
    let mut empty = game.clone();
    empty.players[actor.index()].mana_pool[R.pool_index()] = 0;
    assert_refused(&mut empty, red);
    let mut passed = game.clone();
    passed.priority_player = actor.opponent();
    assert_refused(&mut passed, red);
    let mut moved = game.clone();
    moved.objects.get_mut(bomb).zone_change_count += 1;
    assert_refused(&mut moved, red);
    assert_eq!(choices(&game).unwrap(), offered);
    commit(&mut game, red).unwrap();
    assert!(!game.objects.get(island).tapped);
    assert_eq!(game.players[actor.index()].mana_pool, [0; 6]);
}

#[test]
fn one_colored_pip_rejects_other_colors_and_distinguishes_same_color_units() {
    let actor = PlayerId::P1;
    let mut game = main_phase(actor);
    let floating = put_on_battlefield(&mut game, actor, "Mountain");
    let land = put_on_battlefield(&mut game, actor, "Great Furnace");
    let island = put_on_battlefield(&mut game, actor, "Island");
    let shaman = put_in_hand(&mut game, actor, "Krark-Clan Shaman");
    priority(&mut game, actor);
    step(&mut game, Action::ActivateManaAbility(floating)).unwrap();
    priority(&mut game, actor);
    step(&mut game, Action::CastSpell(shaman)).unwrap();
    let debit = Choice::Floating { color: R };
    let new_tap = tap(&game, land, R);
    assert_eq!(choices(&game).unwrap(), [debit, new_tap]);
    let wrong = tap(&game, island, U);
    assert_refused(&mut game, wrong);
    for choice in [debit, new_tap] {
        let mut paid = game.clone();
        commit(&mut paid, choice).unwrap();
        assert!(!paid.objects.get(island).tapped);
        assert_eq!(paid.objects.get(land).tapped, choice == new_tap);
        assert_eq!(
            paid.players[actor.index()].mana_pool[R.pool_index()],
            u8::from(choice == new_tap)
        );
    }
}

#[test]
fn duplicate_lands_are_distinct_but_floating_units_of_one_color_share_a_row() {
    let actor = PlayerId::P0;
    let mut game = main_phase(actor);
    let islands = [(); 4].map(|_| put_on_battlefield(&mut game, actor, "Island"));
    let bomb = put_in_hand(&mut game, actor, "Nihil Spellbomb");
    priority(&mut game, actor);
    for &land in &islands[..2] {
        step(&mut game, Action::ActivateManaAbility(land)).unwrap();
        priority(&mut game, actor);
    }
    step(&mut game, Action::CastSpell(bomb)).unwrap();
    let debit = Choice::Floating { color: U };
    let first = tap(&game, islands[2], U);
    let second = tap(&game, islands[3], U);
    assert_eq!(choices(&game).unwrap(), [debit, first, second]);
    for choice in [debit, first, second] {
        let mut paid = game.clone();
        commit(&mut paid, choice).unwrap();
        assert_eq!(paid.objects.get(islands[2]).tapped, choice == first);
        assert_eq!(paid.objects.get(islands[3]).tapped, choice == second);
        assert_eq!(
            paid.players[actor.index()].mana_pool[U.pool_index()],
            if choice == debit { 1 } else { 2 }
        );
    }
}

#[test]
fn unsupported_casts_do_not_skip_prompts_or_pay_automatically() {
    let actor = PlayerId::P0;
    for name in [
        "Lightning Bolt",
        "Ichor Wellspring",
        "Lotus Petal",
        "Fireblast",
    ] {
        let mut game = main_phase(actor);
        let land = put_on_battlefield(&mut game, actor, "Mountain");
        put_on_battlefield(&mut game, actor, "Mountain");
        let spell = put_in_hand(&mut game, actor, name);
        assert!(priority(&mut game, actor).contains(&spell));
        step(&mut game, Action::CastSpell(spell)).unwrap();
        let request = tap(&game, land, R);
        assert!(choices(&game).is_err(), "{name}");
        assert_refused(&mut game, request);
        if name == "Lightning Bolt" {
            assert!(matches!(
                advance_until_decision(&mut game),
                Decision::ChooseTargets { .. }
            ));
        }
    }
}

#[test]
fn the_pending_cast_pass_can_halt_before_the_tap() {
    let actor = PlayerId::P0;
    let mut staged = main_phase(actor);
    let land = put_on_battlefield(&mut staged, actor, "Island");
    let bomb = put_in_hand(&mut staged, actor, "Nihil Spellbomb");
    priority(&mut staged, actor);
    step(&mut staged, Action::CastSpell(bomb)).unwrap();
    let choice = tap(&staged, land, U);
    let current = staged.engine.event_history.step_budget_v1().steps;
    step_bound_v1::with_bound_v1(current, || {
        let mut automatic = staged.clone();
        let halt = advance_until_decision(&mut automatic);
        assert!(matches!(
            halt,
            Decision::Halted {
                mechanic: super::UnsupportedMechanic::StepBoundExceeded,
                ..
            }
        ));
        commit(&mut staged, choice).unwrap();
        assert_eq!(advance_until_decision(&mut staged), halt);
        assert_eq!(staged, automatic);
        assert!(staged.engine.pending_cast.is_some());
        assert!(!staged.objects.get(land).tapped);
    });
}
