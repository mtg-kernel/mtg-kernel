//! #1796. Creatures that die in the same check leave in one event (704.3), and a
//! leaves-the-battlefield ability looks back to just before it (603.10a). So a
//! creature that Tishana's Tidebinder had stripped of its abilities doesn't
//! trigger when both die together, whichever the game moves first. Enduring
//! Innocence is in the Vintage Cube with the Tidebinder.
use super::*;
use mtg_kernel::event::CommittedEvent;
use mtg_kernel::standard_creatures_v1::TidebinderSuppressionV1;

const SEATS: [PlayerId; 2] = [P0, P1];
const TIDEBINDER: &str = "Tishana's Tidebinder";
const INNOCENCE: &str = "Enduring Innocence";
const MAGE: &str = "Soul-Scar Mage";

fn zone(state: &GameState, object: ObjectId) -> Zone {
    state.objects.get(object).zone
}

fn reload(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

/// `player`'s first main phase.
fn main_of(player: PlayerId) -> GameState {
    let mut state = game(false);
    state.active_player = player;
    state.priority_player = player;
    state
}

/// `player` casts `tidebinder` from their hand at their next priority. Its
/// entry trigger counters `ability`, or has no target.
fn tidebinder_enters(
    state: &mut GameState,
    player: PlayerId,
    tidebinder: ObjectId,
    ability: Option<StackItemId>,
) {
    run_until(state, priority_for(player));
    pool(state, player, &[ManaColor::U], 2);
    act(state, Action::CastSpell(tidebinder));
    let choice = run_until(state, |_, decision| {
        matches!(decision, Decision::ChooseTargets { .. })
    });
    let Decision::ChooseTargets {
        spell,
        legal_targets,
        ..
    } = choice
    else {
        unreachable!()
    };
    assert_eq!(spell, tidebinder);
    match ability.map(Target::StackItem) {
        Some(target) => {
            assert!(legal_targets.contains(&target), "{legal_targets:?}");
            act(state, Action::ChooseTarget(target));
        }
        None => act(state, Action::FinishEffectSelection),
    }
    settle(state);
    assert_eq!(zone(state, tidebinder), Zone::Battlefield);
}

/// In their main phase the owner of `innocence` casts Llanowar Elves, and the
/// owner of `tidebinder` casts it in response to the draw trigger. It counters that
/// trigger if `strips`, and otherwise nothing. The stack is empty after it.
fn draw_meets_tidebinder(
    state: &mut GameState,
    innocence: ObjectId,
    tidebinder: ObjectId,
    strips: bool,
) {
    let [owner, caster] = [innocence, tidebinder].map(|card| state.objects.get(card).owner);
    let elves = put(state, owner, "Llanowar Elves", Zone::Hand);
    run_until(state, priority_for(owner));
    pool(state, owner, &[ManaColor::G], 0);
    act(state, Action::CastSpell(elves));
    run_until(state, |state, _| {
        state.stack.iter().any(|item| item.source == innocence)
    });
    let draw = state.stack.last().unwrap();
    assert_eq!(draw.source, innocence);
    let draw = draw.v4.stack_item_id;
    let library = state.players[owner.index()].library.len();
    tidebinder_enters(state, caster, tidebinder, strips.then_some(draw));
    assert_eq!(
        state.players[owner.index()].library.len(),
        library - usize::from(!strips),
        "the draw trigger resolves unless it was countered"
    );
    assert_eq!(
        tidebinder_links(state, innocence).len(),
        usize::from(strips)
    );
}

/// The same for the Prowess trigger of `mage`, after Lightning Bolt at the
/// opponent.
fn prowess_meets_tidebinder(
    state: &mut GameState,
    mage: ObjectId,
    tidebinder: ObjectId,
    strips: bool,
) {
    let owner = state.objects.get(mage).owner;
    let caster = owner.opponent();
    let spell = put(state, owner, "Lightning Bolt", Zone::Hand);
    run_until(state, priority_for(owner));
    pool(state, owner, &[ManaColor::R], 0);
    act(state, Action::CastSpell(spell));
    run_until(state, |_, decision| {
        matches!(decision, Decision::ChooseTargets { .. })
    });
    act(state, Action::ChooseTarget(Target::Player(caster)));
    run_until(state, |state, _| {
        state.stack.iter().any(|item| item.source == mage)
    });
    let prowess = state.stack.last().unwrap();
    assert_eq!(prowess.source, mage);
    let prowess = prowess.v4.stack_item_id;
    tidebinder_enters(state, caster, tidebinder, strips.then_some(prowess));
    assert_eq!(tidebinder_links(state, mage).len(), usize::from(strips));
}

/// `player` casts Toxic Deluge in their main phase and pays 6 life. Stops at the
/// first decision after `creature` has left the battlefield.
fn deluge(state: &mut GameState, player: PlayerId, creature: ObjectId) {
    let deluge = put(state, player, "Toxic Deluge", Zone::Hand);
    run_until(state, priority_for(player));
    pool(state, player, &[ManaColor::B], 2);
    act(state, Action::CastSpell(deluge));
    let choice = next(state);
    assert!(
        matches!(choice, Decision::ChooseEffectOption { option_count, .. } if option_count > 6),
        "the life to pay: {choice:?}"
    );
    act(state, Action::ChooseEffectOption(6));
    run_until(state, |state, _| zone(state, creature) != Zone::Battlefield);
}

/// How often the game's history says that `object` left without its abilities.
fn recorded_losses(state: &GameState, object: ObjectId) -> usize {
    let history = state.engine.event_history.iter();
    history
        .filter(|event| {
            matches!(
                event,
                CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange { object: marked, .. }
                    if *marked == object
            )
        })
        .count()
}

/// [`draw_meets_tidebinder`] in `owner`'s first main phase, with `caster`'s
/// Tidebinder. `tidebinder_first`: whether that has the lower object number.
/// Returns the game with an empty stack, Innocence and the Tidebinder.
fn innocence_meets_tidebinder(
    owner: PlayerId,
    caster: PlayerId,
    tidebinder_first: bool,
    strips: bool,
) -> (GameState, ObjectId, ObjectId) {
    let mut state = main_of(owner);
    let early = tidebinder_first.then(|| put(&mut state, caster, TIDEBINDER, Zone::Hand));
    let innocence = put(&mut state, owner, INNOCENCE, Zone::Battlefield);
    let tidebinder = early.unwrap_or_else(|| put(&mut state, caster, TIDEBINDER, Zone::Hand));
    assert_eq!(tidebinder < innocence, tidebinder_first);
    draw_meets_tidebinder(&mut state, innocence, tidebinder, strips);
    (state, innocence, tidebinder)
}

/// The active player attacks with `attacker`, `blocker` blocks it and both die.
/// Stops at the first decision after that.
fn both_die_in_combat(state: &mut GameState, attacker: ObjectId, blocker: ObjectId) {
    run_until(state, |_, decision| {
        matches!(decision, Decision::DeclareAttackers { .. })
    });
    act(state, Action::DeclareAttackers(vec![attacker]));
    run_until(state, |_, decision| {
        matches!(decision, Decision::DeclareBlockers { .. })
    });
    act(state, Action::DeclareBlockers(vec![(blocker, attacker)]));
    run_until(state, |state, _| {
        zone(state, attacker) != Zone::Battlefield || zone(state, blocker) != Zone::Battlefield
    });
    assert_eq!(zone(state, attacker), Zone::Graveyard);
    assert_eq!(zone(state, blocker), Zone::Graveyard);
}

/// How many abilities of `source` are on the stack or about to be.
fn triggers_of(state: &GameState, source: ObjectId) -> usize {
    let stack = state.stack.iter().map(|item| item.source);
    let pending = state.engine.pending_triggers.iter().map(|item| item.source);
    stack.chain(pending).filter(|&of| of == source).count()
}

/// Settles the game and checks whether `innocence` came back from the graveyard.
fn assert_returned(state: &mut GameState, innocence: ObjectId, returned: bool, case: &str) {
    settle(state);
    let live = state.objects.get(innocence);
    let expected = if returned {
        Zone::Battlefield
    } else {
        Zone::Graveyard
    };
    assert_eq!(live.zone, expected, "{case}");
    assert_eq!(live.v4.enduring_enchantment_v1, returned, "{case}");
}

/// Innocence attacks, the Tidebinder blocks and both die, in both seats and
/// object orders, live and after a reload before combat.
fn check_shared_death(strips: bool) {
    for owner in SEATS {
        for tidebinder_first in [true, false] {
            let (state, innocence, tidebinder) =
                innocence_meets_tidebinder(owner, owner.opponent(), tidebinder_first, strips);
            for (mut state, restored) in [(reload(&state), true), (state, false)] {
                let case =
                    format!("{owner:?} tidebinder_first={tidebinder_first} restored={restored}");
                both_die_in_combat(&mut state, innocence, tidebinder);
                let triggers = triggers_of(&state, innocence);
                assert_eq!(triggers, usize::from(!strips), "{case}");
                assert_returned(&mut state, innocence, !strips, &case);
            }
        }
    }
}

#[test]
fn issue1796_a_stripped_innocence_stays_dead_when_it_dies_with_the_tidebinder() {
    check_shared_death(true);
}

/// The control: the Tidebinder took nothing away. Two Innocences that fight each
/// other both return too.
#[test]
fn issue1796_an_innocence_with_its_abilities_returns_after_a_shared_death() {
    check_shared_death(false);
    for active in SEATS {
        let mut state = main_of(active);
        let attacker = put(&mut state, active, INNOCENCE, Zone::Battlefield);
        let blocker = put(&mut state, active.opponent(), INNOCENCE, Zone::Battlefield);
        both_die_in_combat(&mut state, attacker, blocker);
        for innocence in [attacker, blocker] {
            assert_returned(&mut state, innocence, true, &format!("{active:?} both"));
        }
    }
}

/// Control: one after the other. Innocence has its abilities back once the
/// Tidebinder is gone, and has none while it stays. This passes without the
/// repair too, by design: each death is a group of its own.
#[test]
fn issue1796_deaths_one_after_the_other_follow_the_tidebinder() {
    for owner in SEATS {
        let caster = owner.opponent();
        for tidebinder_first in [true, false] {
            let (state, innocence, tidebinder) =
                innocence_meets_tidebinder(owner, caster, tidebinder_first, true);
            for (state, restored) in [(reload(&state), true), (state, false)] {
                let case =
                    format!("{owner:?} tidebinder_first={tidebinder_first} restored={restored}");
                let mut stays = state.clone();
                tidebinder_bolted(&mut stays, caster, innocence);
                assert_eq!(zone(&stays, tidebinder), Zone::Battlefield, "{case}");
                assert_returned(&mut stays, innocence, false, &case);

                let mut leaves = state;
                tidebinder_bolted(&mut leaves, owner, tidebinder);
                bolt(&mut leaves, caster, innocence);
                assert_returned(&mut leaves, innocence, true, &case);
            }
        }
    }
}

/// Control: one spell destroys both, Wrath of God. This passes without the
/// repair too, by design: an effect's batch already looked back.
#[test]
fn issue1796_a_wrath_that_destroys_both_looks_back_too() {
    for owner in SEATS {
        for tidebinder_first in [true, false] {
            for strips in [true, false] {
                let (state, innocence, tidebinder) =
                    innocence_meets_tidebinder(owner, owner.opponent(), tidebinder_first, strips);
                for mut state in [reload(&state), state] {
                    let case =
                        format!("{owner:?} tidebinder_first={tidebinder_first} strips={strips}");
                    let wrath = put(&mut state, owner, "Wrath of God", Zone::Hand);
                    run_until(&mut state, priority_for(owner));
                    pool(&mut state, owner, &[ManaColor::W, ManaColor::W], 2);
                    act(&mut state, Action::CastSpell(wrath));
                    settle(&mut state);
                    assert_eq!(zone(&state, tidebinder), Zone::Graveyard, "{case}");
                    assert_returned(&mut state, innocence, !strips, &case);
                }
            }
        }
    }
}

/// Vaultborn Tyrant leaves a token copy when it dies, made from a record of what
/// it was. The Tidebinder counters its entry trigger and Toxic Deluge kills both:
/// no token, and no such record either.
#[test]
fn issue1796_a_stripped_tyrant_leaves_no_token_and_no_record() {
    const TYRANT: &str = "Vaultborn Tyrant";
    for owner in SEATS {
        let caster = owner.opponent();
        for tidebinder_first in [true, false] {
            for strips in [true, false] {
                let mut state = main_of(owner);
                let early =
                    tidebinder_first.then(|| put(&mut state, caster, TIDEBINDER, Zone::Hand));
                let tyrant = put(&mut state, owner, TYRANT, Zone::Hand);
                let tidebinder =
                    early.unwrap_or_else(|| put(&mut state, caster, TIDEBINDER, Zone::Hand));
                pool(&mut state, owner, &[ManaColor::G, ManaColor::G], 5);
                act(&mut state, Action::CastSpell(tyrant));
                run_until(&mut state, |state, _| {
                    zone(state, tyrant) == Zone::Battlefield && !state.stack.is_empty()
                });
                let entry = state.stack.last().unwrap();
                assert_eq!(entry.source, tyrant);
                let entry = entry.v4.stack_item_id;
                tidebinder_enters(&mut state, caster, tidebinder, strips.then_some(entry));

                for mut state in [reload(&state), state] {
                    let case =
                        format!("{owner:?} tidebinder_first={tidebinder_first} strips={strips}");
                    deluge(&mut state, owner, tyrant);
                    assert_eq!(zone(&state, tyrant), Zone::Graveyard, "{case}");
                    assert_eq!(zone(&state, tidebinder), Zone::Graveyard, "{case}");
                    let kept = usize::from(!strips);
                    assert_eq!(triggers_of(&state, tyrant), kept, "{case}");
                    let cube = state.eternal_v1.as_ref().map(|eternal| &eternal.c8b);
                    let records = cube.map_or(0, |cube| cube.death_lki.len());
                    assert_eq!(records, kept, "{case}");
                    // Toxic Deluge doesn't shrink what enters later (611.2c).
                    settle(&mut state);
                    let battlefield = &state.players[owner.index()].battlefield;
                    let tokens = battlefield
                        .iter()
                        .filter(|&&object| state.objects.get(object).card_def == id(TYRANT))
                        .count();
                    assert_eq!(tokens, kept, "{case}");
                }
            }
        }
    }
}

/// Soul-Scar Mage gets its abilities back as soon as the Tidebinder leaves. From
/// then on damage may need an order, so a linked operation commits the Mage's own
/// death. It keeps the answer from before both deaths, in both object orders.
#[test]
fn issue1796_a_stripped_mage_leaves_without_its_abilities_in_both_orders() {
    for owner in SEATS {
        let caster = owner.opponent();
        for tidebinder_first in [true, false] {
            for strips in [true, false] {
                let mut state = main_of(owner);
                let early =
                    tidebinder_first.then(|| put(&mut state, caster, TIDEBINDER, Zone::Hand));
                let mage = put(&mut state, owner, MAGE, Zone::Battlefield);
                let tidebinder =
                    early.unwrap_or_else(|| put(&mut state, caster, TIDEBINDER, Zone::Hand));
                assert_eq!(tidebinder < mage, tidebinder_first);
                prowess_meets_tidebinder(&mut state, mage, tidebinder, strips);
                for (mut state, restored) in [(reload(&state), true), (state, false)] {
                    let case = format!(
                        "{owner:?} tidebinder_first={tidebinder_first} strips={strips} \
                         restored={restored}"
                    );
                    deluge(&mut state, owner, mage);
                    assert_eq!(zone(&state, mage), Zone::Graveyard, "{case}");
                    assert_eq!(zone(&state, tidebinder), Zone::Graveyard, "{case}");
                    let losses = recorded_losses(&state, mage);
                    assert_eq!(losses, usize::from(strips), "{case}");
                    assert_eq!(recorded_losses(&state, tidebinder), 0, "{case}");
                }
            }
        }
    }
}

/// The same operation commits every other death while the Mage is still there.
/// A second Tidebinder had stripped Enduring Innocence, which stays dead.
#[test]
fn issue1796_an_innocence_beside_a_stripped_mage_stays_dead() {
    for owner in SEATS {
        let mut state = main_of(owner);
        let [first, second] =
            [(); 2].map(|()| put(&mut state, owner.opponent(), TIDEBINDER, Zone::Hand));
        let innocence = put(&mut state, owner, INNOCENCE, Zone::Battlefield);
        let mage = put(&mut state, owner, MAGE, Zone::Battlefield);
        prowess_meets_tidebinder(&mut state, mage, first, true);
        draw_meets_tidebinder(&mut state, innocence, second, true);
        for (mut state, restored) in [(reload(&state), true), (state, false)] {
            let case = format!("{owner:?} restored={restored}");
            deluge(&mut state, owner, innocence);
            for dead in [first, second, innocence, mage] {
                assert_eq!(zone(&state, dead), Zone::Graveyard, "{case}");
            }
            let losses = [innocence, mage].map(|dead| recorded_losses(&state, dead));
            assert_eq!(losses, [1, 1], "{case}");
            assert_eq!(triggers_of(&state, innocence), 0, "{case}");
            assert_returned(&mut state, innocence, false, &case);
        }
    }
}

/// Blightsteel Colossus is shuffled into its owner's library instead, unless it
/// had lost that ability just before.
///
/// A control of the stored link, not a board that a game can reach: Blightsteel
/// has no ability that the Tidebinder can counter, so the link and the damage are
/// placed by hand.
#[test]
fn issue1796_blightsteel_still_looks_back_to_before_the_shared_death() {
    for owner in SEATS {
        for tidebinder_first in [true, false] {
            for stripped in [true, false] {
                let mut state = main_of(owner);
                let other = owner.opponent();
                let early =
                    tidebinder_first.then(|| put(&mut state, other, TIDEBINDER, Zone::Battlefield));
                let colossus = put(&mut state, owner, "Blightsteel Colossus", Zone::Battlefield);
                let tidebinder =
                    early.unwrap_or_else(|| put(&mut state, other, TIDEBINDER, Zone::Battlefield));
                if stripped {
                    let link = TidebinderSuppressionV1 {
                        source: tidebinder_incarnation(&state, tidebinder),
                        timestamp: 1,
                    };
                    let live = state.objects.get_mut(colossus);
                    let upgrade = live
                        .v4
                        .creature_upgrade
                        .get_or_insert_with(Default::default);
                    upgrade.suppressed_by.push(link);
                }
                state.objects.get_mut(tidebinder).damage = 2;
                state.objects.get_mut(colossus).counters.minus1_minus1 = 11;
                let expected = if stripped {
                    Zone::Graveyard
                } else {
                    Zone::Library
                };
                for (mut state, restored) in [(reload(&state), true), (state, false)] {
                    mtg_kernel::trigger::sba_fixed_point(&mut state);
                    let case = format!(
                        "{owner:?} tidebinder_first={tidebinder_first} stripped={stripped} \
                         restored={restored}"
                    );
                    assert_eq!(state.engine.halted, None, "{case}");
                    assert_eq!(zone(&state, tidebinder), Zone::Graveyard, "{case}");
                    assert_eq!(zone(&state, colossus), expected, "{case}");
                }
            }
        }
    }
}

/// Witness only, not part of the repair: three creatures sacrificed for one cost
/// (Dread Return's flashback) leave together too. The owner's own Tidebinder
/// stripped Innocence, and the two are chosen in either order.
#[test]
fn issue1796_witness_innocence_sacrificed_with_the_tidebinder() {
    let mut wrong = Vec::new();
    for owner in SEATS {
        for tidebinder_first in [true, false] {
            let (mut state, innocence, tidebinder) =
                innocence_meets_tidebinder(owner, owner, tidebinder_first, true);
            let fodder = put(&mut state, owner, "Llanowar Elves", Zone::Battlefield);
            let dread = put(&mut state, owner, "Dread Return", Zone::Graveyard);
            let elves = put(&mut state, owner, "Llanowar Elves", Zone::Graveyard);
            let mut chosen = vec![tidebinder, innocence, fodder];
            if !tidebinder_first {
                chosen.swap(0, 1);
            }
            run_until(&mut state, priority_for(owner));
            act(&mut state, Action::CastSpell(dread));
            let target = Target::Object(elves);
            assert!(matches!(next(&mut state), Decision::ChooseTargets { .. }));
            act(&mut state, Action::ChooseTarget(target));
            for &member in &chosen {
                let decision = next(&mut state);
                assert!(
                    matches!(&decision, Decision::ChooseCostTargets { candidates, .. }
                        if candidates.contains(&member)),
                    "{decision:?}"
                );
                act(&mut state, Action::ChooseCostTarget(member));
            }
            next(&mut state);
            for &member in &chosen {
                assert_eq!(zone(&state, member), Zone::Graveyard);
            }
            if triggers_of(&state, innocence) != 0 {
                wrong.push((owner, tidebinder_first));
            }
        }
    }
    assert!(wrong.is_empty(), "Innocence triggered: {wrong:?}");
}

/// Witness only, not part of the repair: Skullclamp is on a creature, and the
/// Tidebinder counters its next equip ability. So Skullclamp has no abilities but
/// stays where it is. That creature and the Tidebinder die together: no cards
/// (603.10a). The control, where nothing was countered, draws two.
#[test]
fn issue1796_witness_stripped_skullclamp_watches_a_shared_death() {
    fn equip(state: &mut GameState, owner: PlayerId, clamp: ObjectId, creature: ObjectId) {
        run_until(state, priority_for(owner));
        pool(state, owner, &[], 1);
        act(state, Action::ActivateAbility(clamp, 0));
        assert!(matches!(next(state), Decision::ChooseTargets { .. }));
        act(state, Action::ChooseTarget(Target::Object(creature)));
    }

    let mut wrong = Vec::new();
    for owner in SEATS {
        let caster = owner.opponent();
        for tidebinder_first in [true, false] {
            for strips in [true, false] {
                let mut state = main_of(owner);
                let early =
                    tidebinder_first.then(|| put(&mut state, caster, TIDEBINDER, Zone::Hand));
                let host = put(&mut state, owner, "Goblin Anarchomancer", Zone::Battlefield);
                let tidebinder =
                    early.unwrap_or_else(|| put(&mut state, caster, TIDEBINDER, Zone::Hand));
                let elves = put(&mut state, owner, "Llanowar Elves", Zone::Battlefield);
                let clamp = put(&mut state, owner, "Skullclamp", Zone::Battlefield);
                equip(&mut state, owner, clamp, host);
                settle(&mut state);
                let mut ability = None;
                if strips {
                    equip(&mut state, owner, clamp, elves);
                    next(&mut state);
                    let item = state.stack.last().unwrap();
                    assert_eq!(item.source, clamp);
                    ability = Some(item.v4.stack_item_id);
                }
                tidebinder_enters(&mut state, caster, tidebinder, ability);
                let attached = state.objects.get(clamp).v4.attached_to;
                assert_eq!(attached.map(|link| link.object), Some(host));
                assert_eq!(tidebinder_links(&state, clamp).len(), usize::from(strips));

                for (mut state, restored) in [(reload(&state), true), (state, false)] {
                    let library = state.players[owner.index()].library.len();
                    both_die_in_combat(&mut state, host, tidebinder);
                    settle(&mut state);
                    let drawn = library - state.players[owner.index()].library.len();
                    if drawn != if strips { 0 } else { 2 } {
                        wrong.push((owner, tidebinder_first, strips, restored, drawn));
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "owner, tidebinder_first, strips, restored, cards drawn: {wrong:?}"
    );
}
