//! Spells and abilities whose target is a Prepare copy that left the stack
//! (#1229).
//!
//! One player casts Emeritus of Ideation and then the Ancestral Recall it
//! prepared, which is a copy of a card. The opponent aims something at
//! Recall, then counters it. Nothing is left of Recall, so whatever else was
//! aimed at it has an illegal target, and a save must show how it got it.
use super::*;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

const LACKING: &str = "ceased Prepare target lacks its targeting record";
const LIFETIME: &str = "ceased Prepare target was not chosen during its stack lifetime";
const MISSING: &str = "physical stack target lost same-incarnation membership";

fn refused(message: &str) -> Result<(), String> {
    Err(message.into())
}

/// Whether `row`'s targets pass when the game is read.
fn check(row: &StackItem, state: &GameState) -> Result<(), String> {
    validated_stack_item_target_spec(row, state).map(|_| ())
}

/// Whether a save of `state` loads.
fn restore(state: &GameState) -> Result<(), (ObjectId, String)> {
    validate_restored_cast_receipts_v1(&mut serde_round_trip(state))
}

fn observe(state: &GameState, player: PlayerId) -> Result<(), String> {
    let surface = crate::surface_v2::HarnessSurfaceV2::new();
    crate::rl::observe_v2(state, &surface, player, 0)
        .map(|_| ())
        .map_err(|error| format!("{error:?}"))
}

/// What the Cube policy sees beside the game itself.
fn observe_cube(state: &GameState, player: PlayerId) -> Result<(), String> {
    crate::rl::policy_observation_extensions_cube_v1(state, player)
        .map(|_| ())
        .map_err(|error| format!("{error:?}"))
}

/// Advances to a player's priority, where that player can read the game and a
/// save of it, and the save plays on. Returns the player.
fn priority(state: &mut GameState) -> PlayerId {
    let decision = advance_until_decision(state);
    let Decision::CastSpellOrPass { player, .. } = decision else {
        panic!("expected priority, got {decision:?}");
    };
    assert_eq!(observe(state, player), Ok(()));
    assert_eq!(observe(&serde_round_trip(state), player), Ok(()));
    assert_eq!(restore(state), Ok(()));
    assert_restores(state);
    player
}

fn pass(state: &mut GameState) {
    issue_and_step_for_test(state, Action::Pass).unwrap();
}

/// Both players pass until the top item of the stack has resolved. The active
/// player has priority then.
fn resolve_top(state: &mut GameState) {
    let depth = state.stack.len();
    loop {
        let _ = priority(state);
        if state.stack.len() < depth {
            assert_eq!(state.engine.halted, None);
            return;
        }
        pass(state);
    }
}

/// Puts `cards` into `player`'s hand and mana into their pool.
fn give<const N: usize>(
    state: &mut GameState,
    player: PlayerId,
    cards: [&str; N],
    colors: &[ManaColor],
    generic: u8,
) -> [ObjectId; N] {
    fence_pool(state, player, colors, generic);
    cards.map(|card| put_in_hand(state, player, card))
}

fn cast(state: &mut GameState, player: PlayerId, card: ObjectId, targets: &[Target]) {
    assert_eq!(priority(state), player);
    issue_and_step_for_test(state, Action::CastSpell(card)).unwrap();
    for &target in targets {
        issue_and_step_for_test(state, Action::ChooseTarget(target)).unwrap();
    }
}

/// `player` casts `card` at `target`, after the active player passes if it is
/// not their turn to act.
fn aim(state: &mut GameState, player: PlayerId, card: ObjectId, target: Target) {
    if priority(state) != player {
        pass(state);
    }
    cast(state, player, card, &[target]);
}

fn cast_at(state: &mut GameState, player: PlayerId, card: ObjectId, target: ObjectId) {
    aim(state, player, card, Target::Object(target));
}

/// P1 turns `spell` to `target` with a Misdirection, the only card in their
/// hand. Returns Misdirection.
fn misdirect(state: &mut GameState, spell: ObjectId, target: Target) -> ObjectId {
    let [redirect] = give(state, P1, ["Misdirection"], &[ManaColor::U; 2], 3);
    cast_at(state, P1, redirect, spell);
    let decision = pass_until_stack_resolves(state);
    let Decision::ChooseEffectTargets { legal_targets, .. } = decision else {
        panic!("expected Misdirection's new target: {decision:?}");
    };
    assert!(legal_targets.contains(&target));
    assert_restores(state);
    issue_and_step_for_test(state, Action::ChooseEffectTarget(target)).unwrap();
    redirect
}

/// A game in which `caster` cast the Ancestral Recall their Emeritus of
/// Ideation prepared, at themself, and passed priority. Returns Recall too.
fn prepared_recall_on_the_stack(caster: PlayerId) -> (GameState, ObjectId) {
    let mountain = card_id_by_name("Mountain").unwrap();
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &[mountain; 4],
        &[mountain; 4],
        crate::rl::card_name,
        1229,
        caster,
    );
    state.step = Step::Main1;
    state.eternal_v1.get_or_insert_with(Default::default);
    let colors = [ManaColor::U, ManaColor::U];
    let [emeritus] = give(&mut state, caster, ["Emeritus of Ideation"], &colors, 3);
    cast(&mut state, caster, emeritus, &[]);
    resolve_top(&mut state);
    assert_eq!(state.objects.get(emeritus).zone, Zone::Battlefield);

    let [(_, recall)] = crate::eternal_vintage_e7b_v1::read_state(&state)
        .unwrap()
        .prepared
        .as_slice()
    else {
        panic!("Emeritus of Ideation enters prepared");
    };
    let recall = *recall;
    let source = state.objects.get(recall);
    assert_eq!(
        source.card_def,
        card_id_by_name("Ancestral Recall").unwrap()
    );
    assert_eq!((source.zone, source.spell_copy_origin), (Zone::Exile, None));
    assert!(crate::eternal_vintage_e7b_v1::is_prepare_copy(
        &state, recall
    ));
    fence_pool(&mut state, caster, &[ManaColor::U], 0);
    cast(&mut state, caster, recall, &[Target::Player(caster)]);
    assert_eq!(priority(&mut state), caster);
    pass(&mut state);
    (state, recall)
}

/// Where the history has the departure of the Prepare copy cast as `recall`.
fn departure(state: &GameState, recall: ObjectId) -> usize {
    let receipt = detached_cast_publication_v1(state, recall).unwrap();
    let departures: Vec<_> = prepare_departures_v1(state, receipt.stack_item_id).collect();
    let &[departed_at] = departures.as_slice() else {
        panic!("Recall ceases once: {departures:?}");
    };
    departed_at
}

/// The targeting records of the stack item `id` that name `object`.
fn named(state: &GameState, id: StackItemId, object: ObjectId) -> Vec<usize> {
    state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::Targeted])
        .filter_map(|(at, event)| {
            matches!(
                event,
                CommittedEvent::Targeted { target, targeting_stack_item, .. }
                    if *target == object && *targeting_stack_item == id
            )
            .then_some(at)
        })
        .collect()
}

/// `state` with a second copy of its history's event `from` at `to`.
fn with_event_again(state: &GameState, from: usize, to: usize) -> GameState {
    let mut altered = state.clone();
    let history = &mut altered.engine.event_history;
    let event = history[from].clone();
    history.insert(to, event).unwrap();
    altered
}

fn without_event(state: &GameState, at: usize) -> GameState {
    let mut altered = state.clone();
    altered.engine.event_history.remove(at);
    altered
}

/// The stack items whose records show how `row` got the ceased Prepare copy
/// `recall` as a target, each with its spell. These are `recall` itself, `row`,
/// and what it copies for as long as the copy was made after the departure. An
/// ability has no spell.
fn proving_items(
    state: &GameState,
    row: &StackItem,
    recall: ObjectId,
) -> Vec<(Option<ObjectId>, StackItemId)> {
    let departed_at = departure(state, recall);
    let cast = detached_cast_publication_v1(state, recall).unwrap();
    let mut items = vec![(Some(recall), cast.stack_item_id)];
    if row.kind != StackItemKind::Spell {
        items.push((None, row.v4.stack_item_id));
        return items;
    }
    let mut spell = (row.source, row.v4.stack_item_id);
    loop {
        items.push((Some(spell.0), spell.1));
        let created = spell_copy_creation_v1(state, spell.0).unwrap();
        let Some((_, _, origin)) = created.filter(|&(at, _, _)| at > departed_at) else {
            return items;
        };
        let id = if origin.parent_was_copy {
            let (_, id, _) = spell_copy_creation_v1(state, origin.parent)
                .unwrap()
                .unwrap();
            id
        } else {
            let (_, cast) = spell_copy_parent_cast_v1(state, origin).unwrap().unwrap();
            cast.stack_item_id
        };
        spell = (origin.parent, id);
    }
}

/// The records of `items` in the history, oldest first: casts, creations as a
/// copy, targets and the departure of a Prepare copy.
fn proof(
    state: &GameState,
    items: &[(Option<ObjectId>, StackItemId)],
) -> Vec<(usize, CommittedEvent)> {
    let made = |object: &ObjectId| items.iter().any(|(spell, _)| *spell == Some(*object));
    let item = |id: &StackItemId| items.iter().any(|(_, item)| item == id);
    let history = state.engine.event_history.iter().enumerate();
    history
        .filter_map(|(at, event)| {
            let mut event = event.clone();
            let proves = match &mut event {
                CommittedEvent::Targeted {
                    targeting_stack_item,
                    ..
                } => item(targeting_stack_item),
                CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } => item(stack_item_id),
                CommittedEvent::SpellCopyCreatedV1 { copy, .. } => made(copy),
                CommittedEvent::SpellCast { spell, .. } => made(spell),
                CommittedEvent::PublishedCastIdentityV1 { receipt } => {
                    receipt.spell_cast_history_index = 0;
                    made(&receipt.spell)
                }
                _ => false,
            };
            proves.then_some((at, event))
        })
        .collect()
}

/// Loads a save of `state` with the event `from` of its history gone, or a
/// second time at `to`, or moved to `to`. Each receipt still right before its
/// cast marker names it.
fn restore_altered(
    state: &GameState,
    from: usize,
    to: Option<usize>,
    moved: bool,
) -> (GameState, Result<(), (ObjectId, String)>) {
    let mut altered = state.clone();
    let history = &mut altered.engine.event_history;
    let event = history[from].clone();
    if moved {
        history.remove(from);
    }
    if let Some(to) = to {
        history.insert(to, event).unwrap();
    }
    for at in 1..history.len() {
        let CommittedEvent::SpellCast { spell, .. } = history[at] else {
            continue;
        };
        if let CommittedEvent::PublishedCastIdentityV1 { receipt } = &mut history[at - 1] {
            if receipt.spell == spell {
                receipt.spell_cast_history_index = at as u64;
            }
        }
    }
    altered.restored_cast_receipts_v1.0 = true;
    let loaded = validate_restored_cast_receipts_v1(&mut altered);
    (altered, loaded)
}

/// Removes, repeats and moves every record that shows how a stack item got the
/// ceased Prepare copy `recall` as a target, one at a time and to every place
/// in the history. Returns the changes after which a save still loads though
/// its records differ: the index of the event, where it stands now as well or
/// instead, and whether it left its place.
///
/// Two changes are left out. A departure that only comes later is one that
/// play could have left. A cast marker without a receipt of its own is not
/// read, because older saves have such casts.
fn altered_saves_that_load(
    state: &GameState,
    recall: ObjectId,
) -> Vec<(usize, Option<usize>, bool)> {
    let rows = state.stack.iter();
    let proofs: Vec<_> = rows
        .filter(|row| row.targets.contains(&Target::Object(recall)))
        .map(|row| {
            let items = proving_items(state, row, recall);
            let records = proof(state, &items);
            (items, records)
        })
        .collect();
    assert!(!proofs.is_empty());
    let mut places: Vec<usize> = proofs
        .iter()
        .flat_map(|(_, records)| records.iter().map(|(at, _)| *at))
        .collect();
    places.sort_unstable();
    places.dedup();
    let end = state.engine.event_history.len();
    let mut loaded = Vec::new();
    for from in places {
        let event = &state.engine.event_history[from];
        let ceased = matches!(event, CommittedEvent::PrepareCopyCeasedV1 { .. });
        let marker = matches!(event, CommittedEvent::SpellCast { .. });
        let gone = [(None, true)];
        let again = (0..=end).map(|to| (Some(to), false));
        let moved = (0..end).map(|to| (Some(to), true));
        for (to, moved) in gone.into_iter().chain(again).chain(moved) {
            if (ceased && moved && to > Some(from)) || (marker && !moved) {
                continue;
            }
            let (altered, result) = restore_altered(state, from, to, moved);
            let same = proofs.iter().all(|(items, before)| {
                let after = proof(&altered, items);
                let events = |records: &[(usize, CommittedEvent)]| -> Vec<_> {
                    records.iter().map(|(_, event)| event.clone()).collect()
                };
                events(&after) == events(before)
            });
            if result.is_ok() && !same {
                loaded.push((from, to, moved));
            }
        }
    }
    loaded
}

fn assert_one_altered_record_is_refused(state: &GameState, recall: ObjectId) {
    let loaded = altered_saves_that_load(state, recall);
    let events: Vec<_> = loaded
        .iter()
        .map(|&(from, ..)| &state.engine.event_history[from])
        .collect();
    assert!(loaded.is_empty(), "{loaded:?}: {events:#?}");
}

/// Moves the cast receipts of `spells` by `delta` history positions and checks
/// that each still names the cast marker after it.
fn shift_cast_receipts(state: &mut GameState, spells: &[ObjectId], delta: i64) {
    let published = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .filter_map(|(at, event)| {
            matches!(
                event,
                CommittedEvent::PublishedCastIdentityV1 { receipt }
                    if spells.contains(&receipt.spell)
            )
            .then_some(at)
        })
        .collect::<Vec<_>>();
    assert_eq!(published.len(), spells.len());
    for at in published {
        let CommittedEvent::PublishedCastIdentityV1 { receipt } =
            &mut state.engine.event_history[at]
        else {
            unreachable!();
        };
        receipt.spell_cast_history_index = receipt
            .spell_cast_history_index
            .checked_add_signed(delta)
            .unwrap();
        assert_eq!(receipt.spell_cast_history_index, at as u64 + 1);
    }
}

/// The opponent of `caster` casts two Counterspells at Recall, and the upper
/// one counters it. Returns the game, Recall, the lower Counterspell, which
/// still waits, and the index of Recall's departure. With `chandra`, the
/// opponent controls Chandra, Hope's Beacon, whose trigger to copy the lower
/// Counterspell waits above it.
fn countered_under_a_second_counterspell(
    caster: PlayerId,
    chandra: bool,
) -> (GameState, ObjectId, ObjectId, usize) {
    let (mut state, recall) = prepared_recall_on_the_stack(caster);
    let opponent = caster.opponent();
    let cards = ["Counterspell"; 2];
    let [lower, upper] = give(&mut state, opponent, cards, &[ManaColor::U; 4], 0);
    if chandra {
        let beacon = put_in_hand(&mut state, opponent, "Chandra, Hope's Beacon");
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(beacon, Zone::Battlefield),
        );
        assert_eq!(state.objects.get(beacon).zone, Zone::Battlefield);
    }
    for counter in [lower, upper] {
        cast_at(&mut state, opponent, counter, recall);
    }
    assert_eq!(priority(&mut state), opponent);
    let spells = |state: &GameState| -> Vec<_> {
        let rows = state.stack.iter();
        rows.filter(|row| row.kind == StackItemKind::Spell)
            .map(|row| row.source)
            .collect()
    };
    assert_eq!(spells(&state), [recall, lower, upper]);
    assert_eq!(state.stack.len(), 3 + usize::from(chandra));
    let generation = state.objects.get(recall).zone_change_count;

    resolve_top(&mut state);
    assert_eq!(state.objects.get(upper).zone, Zone::Graveyard);
    assert_eq!(spells(&state), [lower]);
    assert_eq!(state.stack.len(), 1 + usize::from(chandra));
    let source = state.objects.get(recall);
    assert_eq!(
        (source.zone, source.zone_change_count),
        (Zone::Stack, generation)
    );
    assert!(!object_in_any_zone_list(&state, recall));
    assert!(!crate::eternal_vintage_e7b_v1::is_prepare_copy(
        &state, recall
    ));
    let departed_at = departure(&state, recall);
    assert!(departed_at > current_spell_cast_marker(&state, lower).unwrap());
    (state, recall, lower, departed_at)
}

#[test]
fn a_counterspell_at_a_ceased_prepared_recall_resolves_with_an_illegal_target() {
    for caster in [P0, P1] {
        let (mut state, recall, lower, _) = countered_under_a_second_counterspell(caster, false);
        let row = state.stack[0].clone();
        assert_eq!(row.source, lower);
        assert_eq!(check(&row, &state), Ok(()));
        // The target keeps its incarnation but left the stack's rows.
        assert!(target_contract_matches_live(
            &state,
            Target::Object(recall),
            row.v4.target_contracts[0]
        ));
        assert_eq!(stack_target_legalities(&row, &state), Ok(vec![false]));
        assert_eq!(stack_targets_still_legal(&row, &state), Ok(false));
        assert_one_altered_record_is_refused(&state, recall);

        let hand = state.players[caster.index()].hand.len();
        resolve_top(&mut state);
        assert!(state.stack.is_empty());
        let opponent = caster.opponent();
        assert!(state.players[opponent.index()].graveyard.contains(&lower));
        assert_eq!(state.players[caster.index()].hand.len(), hand);
        assert!(!state.players[caster.index()].graveyard.contains(&recall));
    }
}

#[test]
fn a_ceased_prepared_recall_target_needs_its_exact_departure() {
    let (state, recall, lower, departed_at) = countered_under_a_second_counterspell(P0, false);
    let lowest = |altered: &GameState| check(&altered.stack[0], altered);
    assert_eq!(lowest(&state), Ok(()));
    let &CommittedEvent::PrepareCopyCeasedV1 {
        stack_item_id: recall_id,
    } = &state.engine.event_history[departed_at]
    else {
        unreachable!();
    };

    // An older detached save without a departure stays malformed here.
    let undeparted = without_event(&state, departed_at);
    assert_eq!(lowest(&undeparted), refused(MISSING));
    assert_eq!(restore(&undeparted), Err((lower, MISSING.into())));

    let mut wrong = state.clone();
    let lower_id = wrong.stack[0].v4.stack_item_id;
    assert_ne!(lower_id, recall_id);
    wrong.engine.event_history[departed_at] = CommittedEvent::PrepareCopyCeasedV1 {
        stack_item_id: lower_id,
    };
    assert_eq!(lowest(&wrong), refused(MISSING));

    let end = state.engine.event_history.len();
    assert_eq!(
        lowest(&with_event_again(&state, departed_at, end)),
        refused("Prepare copy departure does not follow its exact cast")
    );

    // A departure before the targeting spell was announced.
    let mut early = state.clone();
    let lower_cast = current_spell_cast_marker(&early, lower).unwrap();
    let history = &mut early.engine.event_history;
    let departure = history.remove(departed_at);
    history.insert(lower_cast - 1, departure).unwrap();
    let CommittedEvent::PublishedCastIdentityV1 { receipt } = &mut history[lower_cast] else {
        unreachable!();
    };
    assert_eq!(receipt.spell, lower);
    receipt.spell_cast_history_index += 1;
    assert_eq!(
        current_spell_cast_marker(&early, lower),
        Some(lower_cast + 1)
    );
    assert_eq!(lowest(&early), refused(MISSING));
    assert_eq!(restore(&early), Err((lower, MISSING.into())));

    let mut changed = state.clone();
    let published_at = current_spell_cast_marker(&changed, recall).unwrap() - 1;
    let CommittedEvent::PublishedCastIdentityV1 { receipt } =
        &mut changed.engine.event_history[published_at]
    else {
        unreachable!();
    };
    assert_eq!(receipt.spell, recall);
    receipt.controller = P1;
    assert_eq!(
        lowest(&changed),
        refused("ceased Prepare copy lost its original cast publication")
    );

    let mut regenerated = state.clone();
    let origin = regenerated
        .objects
        .get_mut(recall)
        .v4
        .spell_cast_origin
        .as_mut()
        .unwrap();
    origin.origin_zone_change_count += 1;
    assert_eq!(lowest(&regenerated), refused(MISSING));

    // A physical Recall that loses its row without moving stays malformed.
    let mut physical = ready_game_in_main1(0);
    physical.eternal_v1.get_or_insert_with(Default::default);
    let [card] = give(&mut physical, P0, ["Ancestral Recall"], &[ManaColor::U], 0);
    let [counter] = give(&mut physical, P1, ["Counterspell"], &[ManaColor::U; 2], 0);
    cast(&mut physical, P0, card, &[Target::Player(P0)]);
    cast_at(&mut physical, P1, counter, card);
    let _ = priority(&mut physical);
    let row = physical.stack[1].clone();
    assert_eq!(row.source, counter);
    assert_eq!(check(&row, &physical), Ok(()));
    assert_eq!(physical.stack.remove(0).source, card);
    assert_eq!(physical.objects.get(card).zone, Zone::Stack);
    assert_eq!(lowest(&physical), refused(MISSING));
}

#[test]
fn a_ceased_prepared_recall_target_needs_its_announcement_during_its_lifetime() {
    let (state, recall, lower, departed_at) = countered_under_a_second_counterspell(P0, false);
    let check = |altered: &GameState| check(&altered.stack[0], altered);
    let lower_id = state.stack[0].v4.stack_item_id;
    let upper = state.players[1].graveyard[0];
    let upper_id = state
        .engine
        .event_history
        .of_kinds_v2(&[EventKindV1::PublishedCastIdentityV1])
        .find_map(|(_, event)| match event {
            CommittedEvent::PublishedCastIdentityV1 { receipt } if receipt.spell == upper => {
                Some(receipt.stack_item_id)
            }
            _ => None,
        })
        .unwrap();
    let generation = state.objects.get(recall).zone_change_count;
    let recall_cast = current_spell_cast_marker(&state, recall).unwrap();
    let records = named(&state, lower_id, recall);
    let &[targeted_at] = records.as_slice() else {
        panic!("the lower Counterspell names Recall once: {records:?}");
    };
    assert!(recall_cast < targeted_at && targeted_at < departed_at);
    assert!(matches!(
        state.engine.event_history[targeted_at],
        CommittedEvent::Targeted {
            target_zone_change_count,
            targeting_controller: PlayerId::P1,
            ..
        } if target_zone_change_count == generation
    ));
    assert_eq!(check(&state), Ok(()));

    // The sole record after the departure while the cast marker stays before
    // it: an impossible order with intact identities.
    let mut late = without_event(
        &with_event_again(&state, targeted_at, departed_at + 1),
        targeted_at,
    );
    shift_cast_receipts(&mut late, &[lower, upper], -1);
    assert!(current_spell_cast_marker(&late, lower).unwrap() < departed_at - 1);
    assert!(matches!(
        late.engine.event_history[departed_at - 1],
        CommittedEvent::PrepareCopyCeasedV1 { .. }
    ));
    assert_eq!(named(&late, lower_id, recall), [departed_at]);
    assert_eq!(check(&late), refused(LIFETIME));
    assert_eq!(restore(&late), Err((lower, LIFETIME.into())));
    let mut inverse = without_event(
        &with_event_again(&late, departed_at, targeted_at),
        departed_at + 1,
    );
    shift_cast_receipts(&mut inverse, &[lower, upper], 1);
    assert!(inverse
        .engine
        .event_history
        .iter()
        .eq(state.engine.event_history.iter()));
    assert_eq!(check(&inverse), Ok(()));

    let mut missing = without_event(&state, targeted_at);
    shift_cast_receipts(&mut missing, &[lower, upper], -1);
    assert_eq!(check(&missing), refused(LACKING));
    assert_eq!(restore(&missing), Err((lower, LACKING.into())));

    // Before Recall was cast.
    let mut early = without_event(
        &with_event_again(&state, targeted_at, recall_cast - 1),
        targeted_at + 1,
    );
    shift_cast_receipts(&mut early, &[recall], 1);
    assert_eq!(named(&early, lower_id, recall), [recall_cast - 1]);
    assert_eq!(check(&early), refused(LIFETIME));

    // While Recall was on the stack, but after the Counterspell was cast.
    let lower_cast = current_spell_cast_marker(&state, lower).unwrap();
    let mut apart = without_event(
        &with_event_again(&state, targeted_at, lower_cast + 1),
        targeted_at,
    );
    shift_cast_receipts(&mut apart, &[lower], -1);
    assert_eq!(named(&apart, lower_id, recall), [lower_cast]);
    assert_eq!(check(&apart), refused(LIFETIME));
    assert_eq!(restore(&apart), Err((lower, LIFETIME.into())));

    for (wrong_generation, wrong_item) in [
        (generation - 1, lower_id),
        (generation + 1, lower_id),
        (generation, upper_id),
    ] {
        let mut wrong = state.clone();
        let CommittedEvent::Targeted {
            target_zone_change_count,
            targeting_stack_item,
            ..
        } = &mut wrong.engine.event_history[targeted_at]
        else {
            unreachable!();
        };
        *target_zone_change_count = wrong_generation;
        *targeting_stack_item = wrong_item;
        assert_eq!(check(&wrong), refused(LACKING));
    }

    // A genuine record cannot mask a duplicate for a single target, late or not.
    let end = state.engine.event_history.len();
    assert_eq!(
        check(&with_event_again(&state, targeted_at, end)),
        refused(LIFETIME)
    );
    let mut twice = with_event_again(&state, targeted_at, targeted_at);
    shift_cast_receipts(&mut twice, &[lower, upper], 1);
    assert_eq!(
        named(&twice, lower_id, recall),
        [targeted_at, targeted_at + 1]
    );
    assert_eq!(check(&twice), refused(LIFETIME));
    assert_eq!(restore(&twice), Err((lower, LIFETIME.into())));
}

/// Both players pass until Chandra's trigger has copied the Counterspell at
/// Recall, which P1 lets the copy keep. Returns the copy.
fn keep_the_copied_target(state: &mut GameState, recall: ObjectId) -> StackItem {
    let copies = state.stack.iter().filter(|row| row.is_copy).count();
    loop {
        match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } => {
                let copy = state.stack.last().filter(|row| row.is_copy).cloned();
                if state.stack.iter().filter(|row| row.is_copy).count() > copies {
                    return copy.unwrap();
                }
                pass(state);
            }
            Decision::ChooseEffectTargets {
                player: PlayerId::P1,
                legal_targets,
                can_finish: true,
                ..
            } => {
                assert!(!legal_targets.contains(&Target::Object(recall)));
                assert_restores(state);
                issue_and_step_for_test(state, Action::FinishEffectSelection).unwrap();
            }
            other => panic!("expected the copy's new targets: {other:?}"),
        }
    }
}

#[test]
fn a_chandra_copy_keeps_a_ceased_prepared_recall_target_and_both_resolve() {
    let (mut state, recall, lower, departed_at) = countered_under_a_second_counterspell(P0, true);
    let chandra = card_id_by_name("Chandra, Hope's Beacon").unwrap();
    let trigger = &state.stack[1];
    assert_eq!(
        (trigger.kind, trigger.controller),
        (StackItemKind::TriggeredAbility, P1)
    );
    assert_eq!(state.objects.get(trigger.source).card_def, chandra);
    let original = state.stack[0].clone();
    assert_eq!(original.source, lower);
    assert_eq!(check(&original, &state), Ok(()));
    assert_eq!(stack_target_legalities(&original, &state), Ok(vec![false]));

    let copy = keep_the_copied_target(&mut state, recall);
    assert_eq!(state.stack, [original.clone(), copy.clone()]);
    assert_eq!(copy.controller, P1);
    let origin = state.objects.get(copy.source).spell_copy_origin.unwrap();
    assert_eq!(origin.parent, lower);
    assert_eq!(copy.targets, [Target::Object(recall)]);
    assert_eq!(copy.v4.target_contracts, original.v4.target_contracts);
    // The copy names the target it inherited, after the departure.
    let records = named(&state, copy.v4.stack_item_id, recall);
    let &[copied_at] = records.as_slice() else {
        panic!("the copy names Recall once: {records:?}");
    };
    let (made_at, _, _) = spell_copy_creation_v1(&state, copy.source)
        .unwrap()
        .unwrap();
    assert!(departed_at < made_at && made_at < copied_at);
    for row in [&original, &copy] {
        assert_eq!(check(row, &state), Ok(()));
        assert_eq!(stack_target_legalities(row, &state), Ok(vec![false]));
    }
    assert_eq!(priority(&mut state), P0);
    assert_one_altered_record_is_refused(&state, recall);

    // With one target, the copy cannot name Recall a second time.
    let end = state.engine.event_history.len();
    let twice = with_event_again(&state, copied_at, end);
    assert_eq!(named(&twice, copy.v4.stack_item_id, recall).len(), 2);
    assert_eq!(check(&copy, &twice), refused(LIFETIME));
    assert_eq!(restore(&twice), Err((copy.source, LIFETIME.into())));
    assert_eq!(check(&original, &twice), Ok(()));

    // The copy's targets are final, so a save needs its record wherever it is
    // read.
    let lost = serde_round_trip(&without_event(&state, copied_at));
    assert_eq!(check(&copy, &lost), refused(LACKING));
    assert_eq!(restore(&lost), Err((copy.source, LACKING.into())));
    assert!(observe(&lost, P0).unwrap_err().contains(LACKING));

    // A copy made before the departure names its targets before it too.
    let late = without_event(
        &with_event_again(&state, departed_at, made_at + 1),
        departed_at,
    );
    assert_eq!(named(&late, copy.v4.stack_item_id, recall), [copied_at]);
    assert_eq!(check(&copy, &late), refused(LIFETIME));
    assert_eq!(check(&original, &late), Ok(()));

    // The copied spell was cast before the departure.
    let upper = state.players[1].graveyard[0];
    let lower_cast = current_spell_cast_marker(&state, lower).unwrap();
    let mut early = without_event(
        &with_event_again(&state, departed_at, lower_cast - 1),
        departed_at + 1,
    );
    shift_cast_receipts(&mut early, &[lower, upper], 1);
    assert_eq!(check(&copy, &early), refused(LIFETIME));

    // It named Recall as it was cast.
    let chosen_at = named(&state, original.v4.stack_item_id, recall)[0];
    let mut apart = without_event(
        &with_event_again(&state, chosen_at, lower_cast + 1),
        chosen_at,
    );
    shift_cast_receipts(&mut apart, &[lower], -1);
    for row in [&original, &copy] {
        assert_eq!(check(row, &apart), refused(LIFETIME));
    }

    let hand = state.players[0].hand.len();
    for _ in 0..2 {
        resolve_top(&mut state);
    }
    assert!(state.stack.is_empty());
    assert_eq!(state.objects.get(lower).zone, Zone::Graveyard);
    assert!(!state.players[1].graveyard.contains(&copy.source));
    assert_eq!(state.players[0].hand.len(), hand);
}

/// Lutri, the Spellchaser copies Chandra's copy. The new copy has its target
/// from Counterspell through the copy between them, so it needs the records
/// of both.
#[test]
fn a_copy_of_a_copy_keeps_a_ceased_prepared_recall_target() {
    let (mut state, recall, lower, _) = countered_under_a_second_counterspell(P0, true);
    let copy = keep_the_copied_target(&mut state, recall);
    let cards = ["Lutri, the Spellchaser"];
    let [lutri] = give(&mut state, P1, cards, &[ManaColor::U; 2], 1);
    assert_eq!(priority(&mut state), P0);
    pass(&mut state);
    cast(&mut state, P1, lutri, &[]);
    let decision = pass_until_stack_resolves(&mut state);
    let Decision::ChooseTargets {
        player: PlayerId::P1,
        legal_targets,
        ..
    } = decision
    else {
        panic!("expected Lutri's target: {decision:?}");
    };
    let [first, second] = [lower, copy.source].map(Target::Object);
    assert_eq!(legal_targets, [first, second]);
    issue_and_step_for_test(&mut state, Action::ChooseTarget(second)).unwrap();
    let decision = pass_until_stack_resolves(&mut state);
    assert!(
        matches!(
            decision,
            Decision::ChooseEffectOption {
                player: PlayerId::P1,
                ..
            }
        ),
        "{decision:?}"
    );
    assert_restores(&state);
    // The first option keeps the target.
    issue_and_step_for_test(&mut state, Action::ChooseEffectOption(0)).unwrap();
    assert_eq!(priority(&mut state), P0);

    let child = state.stack.last().unwrap().clone();
    assert!(child.is_copy);
    assert_eq!(child.targets, [Target::Object(recall)]);
    let origin = state.objects.get(child.source).spell_copy_origin.unwrap();
    assert_eq!((origin.parent, origin.parent_was_copy), (copy.source, true));
    assert_eq!(check(&child, &state), Ok(()));
    assert_eq!(stack_target_legalities(&child, &state), Ok(vec![false]));
    assert_one_altered_record_is_refused(&state, recall);

    // The copy between them has no creation record.
    let (made_at, _, _) = spell_copy_creation_v1(&state, copy.source)
        .unwrap()
        .unwrap();
    let mut unmade = without_event(&state, made_at);
    shift_cast_receipts(&mut unmade, &[lutri], -1);
    assert_eq!(check(&child, &unmade), refused(LIFETIME));
    assert!(restore(&unmade).is_err());

    // Each copy is the other's parent. An older check refuses that.
    let mut circular = state.clone();
    let CommittedEvent::SpellCopyCreatedV1 { origin, .. } =
        &mut circular.engine.event_history[made_at]
    else {
        unreachable!();
    };
    (origin.parent, origin.parent_was_copy) = (child.source, true);
    let ancestry = "spell copy origin no longer identifies its exact parent ancestry";
    assert_eq!(check(&child, &circular), refused(ancestry));

    // Lutri's trigger copies the targets that the copy has then. Here it was
    // aimed at Counterspell before that, or only turned to Recall, too late.
    let copied_at = named(&state, copy.v4.stack_item_id, recall)[0];
    let (child_made_at, _, _) = spell_copy_creation_v1(&state, child.source)
        .unwrap()
        .unwrap();
    for aimed_away_at in [child_made_at, copied_at] {
        let mut changed = with_event_again(&state, copied_at, child_made_at);
        let CommittedEvent::Targeted {
            target,
            target_zone_change_count,
            ..
        } = &mut changed.engine.event_history[aimed_away_at]
        else {
            unreachable!();
        };
        *target = lower;
        *target_zone_change_count = state.objects.get(lower).zone_change_count;
        assert_eq!(check(&child, &changed), refused(LIFETIME));
        assert!(restore(&changed).is_err());
    }

    // It never named Recall.
    let mut unnamed = without_event(&state, copied_at);
    shift_cast_receipts(&mut unnamed, &[lutri], -1);
    assert_eq!(check(&child, &unnamed), refused(LIFETIME));

    // Nor did Counterspell, or only in another incarnation.
    let chosen_at = named(&state, state.stack[0].v4.stack_item_id, recall)[0];
    let mut other = state.clone();
    let CommittedEvent::Targeted {
        target_zone_change_count,
        ..
    } = &mut other.engine.event_history[chosen_at]
    else {
        unreachable!();
    };
    *target_zone_change_count += 1;
    assert_eq!(check(&child, &other), refused(LIFETIME));
    assert_eq!(check(&copy, &other), refused(LIFETIME));
    assert_eq!(check(&state.stack[0], &other), refused(LACKING));

    for _ in 0..3 {
        resolve_top(&mut state);
    }
    assert!(state.stack.is_empty());
}

/// P0 counters the copied Counterspell while Chandra's trigger waits. The
/// trigger copies the spell as it last was, aimed at Recall.
#[test]
fn a_copy_of_a_departed_counterspell_keeps_a_ceased_prepared_recall_target() {
    let (mut state, recall, lower, _) = countered_under_a_second_counterspell(P0, true);
    let [answer] = give(&mut state, P0, ["Counterspell"], &[ManaColor::U; 2], 0);
    cast_at(&mut state, P0, answer, lower);
    resolve_top(&mut state);
    assert_eq!(state.objects.get(lower).zone, Zone::Graveyard);
    let copy = keep_the_copied_target(&mut state, recall);
    assert_eq!(state.stack.as_slice(), std::slice::from_ref(&copy));
    assert_eq!(copy.targets, [Target::Object(recall)]);
    assert_eq!(check(&copy, &state), Ok(()));
    assert_eq!(stack_target_legalities(&copy, &state), Ok(vec![false]));
    assert_one_altered_record_is_refused(&state, recall);
    resolve_top(&mut state);
    assert!(state.stack.is_empty());
}

/// Storm copies of a Flusterstorm aimed at Recall. With `ceased_first`, Recall
/// ceases before they are made, so each names it after its departure, once its
/// targets are final. Otherwise the upper copy counters Recall, and the lower
/// one named it in time.
#[test]
fn storm_copies_at_a_ceased_prepared_recall_resolve_with_an_illegal_target() {
    for ceased_first in [true, false] {
        let (mut state, recall) = prepared_recall_on_the_stack(P0);
        let cards = ["Flusterstorm", "Counterspell"];
        let [fluster, counter] = give(&mut state, P1, cards, &[ManaColor::U; 3], 0);
        cast_at(&mut state, P1, fluster, recall);
        let fluster_id = state
            .stack
            .iter()
            .find(|row| row.source == fluster)
            .unwrap()
            .v4
            .stack_item_id;
        if ceased_first {
            cast_at(&mut state, P1, counter, recall);
            resolve_top(&mut state);
            assert_eq!(state.objects.get(counter).zone, Zone::Graveyard);
        }

        // Both pass: the Storm trigger makes two copies and offers each new
        // targets in turn. P1 keeps Recall.
        let mut kept = 0;
        loop {
            match advance_until_decision(&mut state) {
                Decision::CastSpellOrPass { .. } if kept == 0 => {
                    pass(&mut state);
                    continue;
                }
                Decision::CastSpellOrPass { .. } => break,
                Decision::ChooseEffectTargets {
                    player: PlayerId::P1,
                    can_finish: true,
                    ..
                } => {}
                other => panic!("expected a Storm copy's target choice: {other:?}"),
            }
            let copies: Vec<_> = state.stack.iter().filter(|row| row.is_copy).collect();
            assert_eq!(copies.len(), 2);
            for (index, copy) in copies.into_iter().enumerate() {
                let id = copy.v4.stack_item_id;
                let records = named(&state, id, recall);
                assert_eq!(records.len(), usize::from(index < kept));
                assert_eq!(check(copy, &state), Ok(()));
                assert_eq!(check(copy, &serde_round_trip(&state)), Ok(()));
                if !ceased_first {
                    continue;
                }
                if let &[at] = records.as_slice() {
                    // This copy no longer waits for its targets.
                    let lost = serde_round_trip(&without_event(&state, at));
                    assert_eq!(check(copy, &lost), refused(LACKING));
                    assert_eq!(restore(&lost), Err((copy.source, LACKING.into())));
                } else {
                    // This one waits, so nothing can have named its targets.
                    let end = state.engine.event_history.len();
                    let chosen_at = named(&state, fluster_id, recall)[0];
                    let mut early = with_event_again(&state, chosen_at, end);
                    let CommittedEvent::Targeted {
                        targeting_stack_item,
                        ..
                    } = &mut early.engine.event_history[end]
                    else {
                        unreachable!();
                    };
                    *targeting_stack_item = id;
                    assert_eq!(check(copy, &early), refused(LIFETIME));
                    assert!(restore(&early).is_err());
                }
            }
            assert_restores(&state);
            assert_eq!(restore(&state), Ok(()));
            for player in [P0, P1] {
                assert_eq!(observe(&state, player), Ok(()));
            }
            if ceased_first {
                assert_one_altered_record_is_refused(&state, recall);
            }
            issue_and_step_for_test(&mut state, Action::FinishEffectSelection).unwrap();
            // The answer is not applied yet, so this copy still waits.
            assert_eq!(restore(&state), Ok(()));
            kept += 1;
        }
        assert_eq!(kept, 2);
        if !ceased_first {
            // P0 cannot pay {1}.
            resolve_top(&mut state);
        }

        let departed_at = departure(&state, recall);
        assert_eq!(priority(&mut state), P0);
        let copies: Vec<_> = state.stack.iter().filter(|row| row.is_copy).collect();
        assert_eq!(copies.len(), 1 + usize::from(ceased_first));
        let mut expected = Vec::new();
        for copy in copies {
            assert_eq!(copy.targets, [Target::Object(recall)]);
            assert_eq!(stack_target_legalities(copy, &state), Ok(vec![false]));
            let records = named(&state, copy.v4.stack_item_id, recall);
            let &[at] = records.as_slice() else {
                panic!("the copy names Recall once: {records:?}");
            };
            assert_eq!(at > departed_at, ceased_first);
            assert_eq!(
                restore(&without_event(&state, at)),
                Err((copy.source, LACKING.into()))
            );
            // Without the copy's creation, or before it.
            let (made_at, _, _) = spell_copy_creation_v1(&state, copy.source)
                .unwrap()
                .unwrap();
            let unmade = without_event(&state, made_at);
            let early = without_event(&with_event_again(&state, at, made_at), at + 1);
            for altered in [unmade, early] {
                assert_eq!(check(copy, &altered), refused(LIFETIME));
                assert!(restore(&altered).is_err());
            }
            if !ceased_first {
                // Had Recall left before the copies were made, this one would
                // have kept it too.
                let cast = current_spell_cast_marker(&state, fluster).unwrap();
                let places = cast + 1..=made_at;
                expected.extend(places.map(|to| (departed_at, Some(to), true)));
                assert!(!expected.is_empty());
            }
        }
        assert_eq!(altered_saves_that_load(&state, recall), expected);

        let hand = state.players[0].hand.len();
        while !state.stack.is_empty() {
            resolve_top(&mut state);
        }
        assert!(state.players[1].graveyard.contains(&fluster));
        assert_eq!(state.players[0].hand.len(), hand);
    }
}

/// Commandeer takes a Counterspell whose only target was Recall, which has left
/// the stack. Recall can't be shown as a choice (#1353). The only other spell is
/// Commandeer itself (#1346), and the player keeps Recall instead.
#[test]
fn issue1353_commandeer_takes_a_counterspell_whose_target_left_the_stack() {
    for caster in [P0, P1] {
        let other = caster.opponent();
        let (mut state, recall) = prepared_recall_on_the_stack(caster);
        let cards = ["Counterspell", "Counterspell"];
        let [lower, upper] = give(&mut state, other, cards, &[ManaColor::U; 4], 0);
        cast_at(&mut state, other, lower, recall);
        cast_at(&mut state, other, upper, recall);
        resolve_top(&mut state);
        let [row] = state.stack.as_slice() else {
            panic!("only one Counterspell is left: {:?}", state.stack);
        };
        assert_eq!(row.source, lower);
        let id = row.v4.stack_item_id;
        let contracts = row.v4.target_contracts.clone();

        let blue = [ManaColor::U; 2];
        let [commandeer] = give(&mut state, caster, ["Commandeer"], &blue, 5);
        cast_at(&mut state, caster, commandeer, lower);
        let decision = pass_until_stack_resolves(&mut state);
        for player in [P0, P1] {
            let shown = [observe(&state, player), observe_cube(&state, player)];
            assert_eq!(shown, [Ok(()), Ok(())], "{player:?} at {decision:?}");
        }
        let Decision::ChooseEffectTargets {
            player,
            legal_targets,
            can_finish,
            ..
        } = decision
        else {
            panic!("expected Commandeer's target choice: {decision:?}");
        };
        assert_eq!((player, can_finish), (caster, true));
        assert_eq!(legal_targets, [Target::Object(commandeer)]);
        assert_restores(&state);
        issue_and_step_for_test(&mut state, Action::FinishEffectSelection).unwrap();
        assert_eq!(priority(&mut state), caster);
        let [row] = state.stack.as_slice() else {
            panic!("only the Counterspell is left: {:?}", state.stack);
        };
        assert_eq!((row.v4.stack_item_id, row.controller), (id, caster));
        assert_eq!(row.v4.target_contracts, contracts);
        assert_eq!(named(&state, id, recall).len(), 1);
        resolve_top(&mut state);
        assert!(state.stack.is_empty());
        assert!(state.players[other.index()].graveyard.contains(&lower));
    }
}

/// New targets for a spell with several can name a ceased Prepare copy again.
/// P1 casts Mystic Confluence at Recall and at P0's Myr Enforcer, then counters
/// Recall. P0 takes the Confluence with Commandeer and moves only its second
/// target, to P1's Enforcer, which records both. P1 takes it back the same way.
#[test]
fn a_commandeered_confluence_names_a_ceased_prepared_recall_again() {
    let (mut state, recall) = prepared_recall_on_the_stack(P0);
    let [old, new] = [P0, P1].map(|player| put_on_battlefield(&mut state, player, "Myr Enforcer"));
    let cards = ["Mystic Confluence", "Counterspell"];
    let [confluence, counter] = give(&mut state, P1, cards, &[ManaColor::U; 4], 3);
    cast(&mut state, P1, confluence, &[]);
    // Counter a spell, return a creature and draw a card.
    issue_and_step_for_test(&mut state, Action::ChooseSpellMode(4)).unwrap();
    for target in [recall, old] {
        issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(target))).unwrap();
    }
    cast_at(&mut state, P1, counter, recall);
    resolve_top(&mut state);
    let [row] = state.stack.as_slice() else {
        panic!("only the Confluence is left: {:?}", state.stack);
    };
    assert_eq!(row.source, confluence);
    assert_eq!(row.targets, [Target::Object(recall), Target::Object(old)]);
    let id = row.v4.stack_item_id;
    let departed_at = departure(&state, recall);
    let check = |altered: &GameState| check(&altered.stack[0], altered);
    let first = named(&state, id, recall)[0];
    assert!(first < departed_at);

    // A second record after the departure, without its other target.
    let end = state.engine.event_history.len();
    let alone = with_event_again(&state, first, end);
    assert_eq!(check(&alone), refused(LIFETIME));
    assert_eq!(restore(&alone), Err((confluence, LIFETIME.into())));

    for (taken, (player, target, other)) in [(P0, new, old), (P1, old, new)].into_iter().enumerate()
    {
        let cards = ["Commandeer"];
        let [commandeer] = give(&mut state, player, cards, &[ManaColor::U; 2], 5);
        cast_at(&mut state, player, commandeer, confluence);
        let mut answered = 0;
        loop {
            match advance_until_decision(&mut state) {
                Decision::CastSpellOrPass { .. } if answered == 0 => pass(&mut state),
                Decision::CastSpellOrPass { .. } => break,
                Decision::ChooseEffectTargets {
                    player: chooser,
                    legal_targets,
                    can_finish,
                    ..
                } => {
                    assert_eq!(chooser, player);
                    assert!(!legal_targets.contains(&Target::Object(recall)));
                    assert_eq!(observe(&state, player), Ok(()));
                    assert_restores(&state);
                    // Only Commandeer itself could be countered now. The player
                    // keeps Recall and goes on to the creature.
                    let action = if answered == 0 {
                        assert_eq!(legal_targets, [Target::Object(commandeer)]);
                        assert!(can_finish);
                        Action::FinishEffectSelection
                    } else {
                        Action::ChooseEffectTarget(Target::Object(target))
                    };
                    issue_and_step_for_test(&mut state, action).unwrap();
                    answered += 1;
                }
                other => panic!("expected Commandeer's target choices: {other:?}"),
            }
        }
        assert_eq!(answered, 2);
        assert_eq!(state.objects.get(commandeer).zone, Zone::Graveyard);
        let [row] = state.stack.as_slice() else {
            panic!("only the Confluence is left: {:?}", state.stack);
        };
        assert_eq!((row.v4.stack_item_id, row.controller), (id, player));
        assert_eq!(
            row.targets,
            [Target::Object(recall), Target::Object(target)]
        );
        assert_eq!(stack_target_legalities(row, &state), Ok(vec![false, true]));
        let records = named(&state, id, recall);
        assert_eq!(records.len(), taken + 2);
        let again = records[taken + 1];
        assert!(again > departed_at);
        assert_eq!(named(&state, id, target).last(), Some(&(again + 1)));
        assert_eq!(priority(&mut state), P0);
        // An action that a later one replaced is not compared with the modes of
        // the Confluence. Its two names can stand there the other way round,
        // and the first action can name Recall alone.
        let mut expected = vec![(first + 1, None, true)];
        for replaced in &records[..=taken] {
            expected.push((*replaced, Some(replaced + 1), true));
            expected.push((replaced + 1, Some(*replaced), true));
        }
        expected.sort_unstable();
        assert_eq!(altered_saves_that_load(&state, recall), expected);

        // Recall's record alone, before or after the real pair or in its place.
        let end = state.engine.event_history.len();
        let spare = named(&state, id, other).pop().unwrap();
        assert!(spare < again);
        for altered in [
            with_event_again(&state, again, again),
            with_event_again(&state, again, end),
            without_event(&state, again + 1),
            // The pair a second time, though nothing changed.
            with_event_again(&with_event_again(&state, again, end), again + 1, end + 1),
            // Three names for two targets.
            with_event_again(&state, spare, again + 2),
        ] {
            assert_eq!(check(&altered), refused(LIFETIME));
            assert_eq!(restore(&altered), Err((confluence, LIFETIME.into())));
        }
    }

    // It resolves for P1 with the target that is still legal.
    let hand = state.players[1].hand.len();
    resolve_top(&mut state);
    assert!(state.stack.is_empty());
    assert!(state.players[0].hand.contains(&old));
    assert!(state.players[1].graveyard.contains(&confluence));
    assert_eq!(state.objects.get(new).zone, Zone::Battlefield);
    assert_eq!(state.players[1].hand.len(), hand + 1);
}

/// The other target can be a player, whom no record names. P1 casts Jeskai
/// Revelation at Recall and at P0, then counters Recall. P0 takes the
/// Revelation with Commandeer and turns it to P1. Beside Recall, only Commandeer
/// itself is left to aim at. P0 keeps Recall, which is recorded alone again.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn a_revelation_turned_to_another_player_names_a_ceased_prepared_recall_again() {
    let (mut state, recall) = prepared_recall_on_the_stack(P0);
    let blue = ManaColor::U;
    let colors = [blue, ManaColor::R, ManaColor::W, blue, blue];
    let cards = ["Jeskai Revelation", "Counterspell"];
    let [revelation, counter] = give(&mut state, P1, cards, &colors, 4);
    let spell = Target::Object(recall);
    let targets = [spell, Target::Player(P0)];
    cast(&mut state, P1, revelation, &targets);
    cast_at(&mut state, P1, counter, recall);
    resolve_top(&mut state);
    let departed_at = departure(&state, recall);
    let [emeritus] = state.players[0].battlefield.as_slice() else {
        panic!("only Emeritus of Ideation is on the battlefield");
    };
    let leaves = ProposedEvent::zone_change(*emeritus, Zone::Graveyard);
    event::propose_and_commit(&mut state, leaves);

    let cards = ["Commandeer"];
    let [commandeer] = give(&mut state, P0, cards, &[blue; 2], 5);
    cast_at(&mut state, P0, commandeer, revelation);
    // P0 keeps Recall and goes on to the player.
    let decision = pass_until_stack_resolves(&mut state);
    let Decision::ChooseEffectTargets {
        legal_targets,
        can_finish,
        ..
    } = decision
    else {
        panic!("expected Commandeer's first target choice: {decision:?}");
    };
    assert_eq!(legal_targets, [Target::Object(commandeer)]);
    assert!(can_finish);
    assert_eq!(observe(&state, P0), Ok(()));
    assert_restores(&state);
    issue_and_step_for_test(&mut state, Action::FinishEffectSelection).unwrap();
    let decision = advance_until_decision(&mut state);
    let Decision::ChooseEffectTargets { legal_targets, .. } = decision else {
        panic!("expected Commandeer's second target choice: {decision:?}");
    };
    assert!(!legal_targets.contains(&spell));
    assert!(legal_targets.contains(&Target::Player(P1)));
    assert_eq!(observe(&state, P0), Ok(()));
    assert_restores(&state);
    let action = Action::ChooseEffectTarget(Target::Player(P1));
    issue_and_step_for_test(&mut state, action).unwrap();
    assert_eq!(priority(&mut state), P0);
    let [row] = state.stack.as_slice() else {
        panic!("only the Revelation is left: {:?}", state.stack);
    };
    assert_eq!((row.source, row.controller), (revelation, P0));
    assert_eq!(row.targets, [spell, Target::Player(P1)]);
    assert_eq!(stack_target_legalities(row, &state), Ok(vec![false, true]));
    let records = named(&state, row.v4.stack_item_id, recall);
    let &[first, again] = records.as_slice() else {
        panic!("Recall is named twice: {records:?}");
    };
    assert!(first < departed_at && departed_at < again);
    // Nothing shows that the player changed, so the second record can be gone.
    let loaded = altered_saves_that_load(&state, recall);
    assert_eq!(loaded, [(again, None, true)]);

    let life = [0, 1].map(|player| state.players[player].life);
    resolve_top(&mut state);
    assert!(state.stack.is_empty());
    let after = [0, 1].map(|player| state.players[player].life);
    assert_eq!(after, [life[0] + 4, life[1] - 4]);
    assert!(state.players[1].graveyard.contains(&revelation));
}

/// Both counter modes of one Mystic Confluence can have the same target, which
/// is recorded once.
#[test]
fn a_confluence_aimed_twice_at_a_ceased_prepared_recall_names_it_once() {
    let (mut state, recall) = prepared_recall_on_the_stack(P0);
    let cards = ["Mystic Confluence", "Counterspell"];
    let [confluence, counter] = give(&mut state, P1, cards, &[ManaColor::U; 4], 3);
    cast(&mut state, P1, confluence, &[]);
    // Counter a spell twice and draw a card.
    issue_and_step_for_test(&mut state, Action::ChooseSpellMode(2)).unwrap();
    let target = Target::Object(recall);
    for _ in 0..2 {
        issue_and_step_for_test(&mut state, Action::ChooseTarget(target)).unwrap();
    }
    cast_at(&mut state, P1, counter, recall);
    resolve_top(&mut state);
    let [row] = state.stack.as_slice() else {
        panic!("only the Confluence is left: {:?}", state.stack);
    };
    assert_eq!(row.source, confluence);
    assert_eq!(row.targets, [target; 2]);
    assert_eq!(stack_target_legalities(row, &state), Ok(vec![false; 2]));
    let records = named(&state, row.v4.stack_item_id, recall);
    assert_eq!(records.len(), 1);

    let end = state.engine.event_history.len();
    let twice = with_event_again(&state, records[0], end);
    assert_eq!(check(row, &twice), refused(LIFETIME));
    assert_eq!(restore(&twice), Err((confluence, LIFETIME.into())));
    let mut twice = with_event_again(&state, records[0], records[0]);
    shift_cast_receipts(&mut twice, &[confluence, counter], 1);
    assert_eq!(check(row, &twice), refused(LIFETIME));

    assert_one_altered_record_is_refused(&state, recall);

    // Every target is illegal, so P1 draws nothing.
    let hand = state.players[1].hand.len();
    resolve_top(&mut state);
    assert!(state.stack.is_empty());
    assert!(state.players[1].graveyard.contains(&confluence));
    assert_eq!(state.players[1].hand.len(), hand);
}

/// P1 turns a Counterspell from a Lightning Bolt to Recall with Misdirection,
/// then counters Recall with another one.
#[test]
fn a_counterspell_redirected_at_a_ceased_prepared_recall_keeps_its_new_target() {
    let (mut state, recall) = prepared_recall_on_the_stack(P0);
    let colors = [ManaColor::R, ManaColor::U, ManaColor::U];
    let cards = ["Lightning Bolt", "Counterspell"];
    let [bolt, lower] = give(&mut state, P1, cards, &colors, 0);
    cast(&mut state, P1, bolt, &[Target::Player(P0)]);
    cast_at(&mut state, P1, lower, bolt);
    let redirect = misdirect(&mut state, lower, Target::Object(recall));
    let [upper] = give(&mut state, P1, ["Counterspell"], &[ManaColor::U; 2], 0);
    cast_at(&mut state, P1, upper, recall);
    resolve_top(&mut state);

    let departed_at = departure(&state, recall);
    let [below, row] = state.stack.as_slice() else {
        panic!("expected the Bolt and a Counterspell: {:?}", state.stack);
    };
    assert_eq!((below.source, row.source), (bolt, lower));
    assert_eq!(row.targets, [Target::Object(recall)]);
    assert_eq!(check(row, &state), Ok(()));
    assert_eq!(stack_target_legalities(row, &state), Ok(vec![false]));
    let id = row.v4.stack_item_id;
    let [before, after] = [bolt, recall].map(|target| named(&state, id, target));
    let (&[before], &[after]) = (before.as_slice(), after.as_slice()) else {
        panic!("each target is named once: {before:?}, {after:?}");
    };
    assert!(before < after && after < departed_at);
    assert_one_altered_record_is_refused(&state, recall);

    // Without its second record, the Counterspell is still aimed at the Bolt,
    // and without its first it was cast with no target.
    let mut unnamed = without_event(&state, after);
    shift_cast_receipts(&mut unnamed, &[upper], -1);
    assert_eq!(check(row, &unnamed), refused(LACKING));
    assert_eq!(restore(&unnamed), Err((lower, LACKING.into())));
    let mut untargeted = without_event(&state, before);
    shift_cast_receipts(&mut untargeted, &[lower, redirect, upper], -1);
    assert_eq!(check(row, &untargeted), refused(LIFETIME));
    assert_eq!(restore(&untargeted), Err((lower, LIFETIME.into())));
    let mut late = without_event(&with_event_again(&state, after, departed_at + 1), after);
    shift_cast_receipts(&mut late, &[upper], -1);
    assert_eq!(check(row, &late), refused(LIFETIME));
    assert_eq!(restore(&late), Err((lower, LIFETIME.into())));

    let life = state.players[0].life;
    for _ in 0..2 {
        resolve_top(&mut state);
    }
    assert!(state.stack.is_empty());
    assert_eq!(state.players[0].life, life - 3);
}

/// Spider-Sense can target a triggered ability, which no record names. P1 turns
/// it from Aang's trigger to Recall, so it names Recall for the first time after
/// its cast, or for the second time in a row if it was cast at Recall.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn a_spider_sense_turned_from_a_trigger_names_a_ceased_prepared_recall() {
    for cast_at_recall in [false, true] {
        let (mut state, recall) = prepared_recall_on_the_stack(P0);
        let myr = put_on_battlefield(&mut state, P0, "Myr Enforcer");
        let colors = [ManaColor::W, ManaColor::U];
        let [aang] = give(&mut state, P1, ["Aang, Swift Savior"], &colors, 1);
        cast(&mut state, P1, aang, &[]);
        let _ = pass_until_stack_resolves(&mut state);
        let action = Action::ChooseTarget(Target::Object(myr));
        issue_and_step_for_test(&mut state, action).unwrap();
        assert_eq!(priority(&mut state), P0);
        let trigger = state.stack.last().unwrap().v4.stack_item_id;

        let [ability, spell] = [Target::StackItem(trigger), Target::Object(recall)];
        let [sense] = give(&mut state, P1, ["Spider-Sense"], &[ManaColor::U], 1);
        if cast_at_recall {
            aim(&mut state, P1, sense, spell);
            misdirect(&mut state, sense, ability);
        } else {
            aim(&mut state, P1, sense, ability);
        }
        misdirect(&mut state, sense, spell);
        let [counter] = give(&mut state, P1, ["Counterspell"], &[ManaColor::U; 2], 0);
        cast_at(&mut state, P1, counter, recall);
        resolve_top(&mut state);

        let departed_at = departure(&state, recall);
        let [below, row] = state.stack.as_slice() else {
            panic!("expected the trigger and Spider-Sense: {:?}", state.stack);
        };
        assert_eq!((below.v4.stack_item_id, row.source), (trigger, sense));
        assert_eq!(row.targets, [spell]);
        assert_eq!(check(row, &state), Ok(()));
        assert_eq!(stack_target_legalities(row, &state), Ok(vec![false]));
        let made_at = current_spell_cast_marker(&state, sense).unwrap() - 1;
        let records = named(&state, row.v4.stack_item_id, recall);
        let &last = records.last().unwrap();
        assert!(made_at < last && last < departed_at);
        // Spider-Sense can also have been cast at Recall and never turned, or
        // turned to it only once.
        let others = if cast_at_recall {
            assert_eq!(records.len(), 2);
            assert!(records[0] < made_at);
            vec![(records[0], None, true), (last, None, true)]
        } else {
            assert_eq!(records.len(), 1);
            vec![(last, Some(made_at), true)]
        };
        assert_eq!(altered_saves_that_load(&state, recall), others);
        // The last change needs the last Misdirection before it.
        let turned = state
            .engine
            .event_history
            .of_kinds_v2(&[EventKindV1::Targeted])
            .filter(|(_, event)| {
                matches!(event, CommittedEvent::Targeted { target, .. } if *target == sense)
            })
            .map(|(at, _)| at)
            .last();
        let (_, early) = restore_altered(&state, last, turned, true);
        assert_eq!(early, Err((sense, LIFETIME.into())));

        resolve_top(&mut state);
        assert!(state.players[1].graveyard.contains(&sense));
        assert_eq!(state.stack.len(), 1);
        resolve_top(&mut state);
        assert!(state.stack.is_empty());
        assert!(state.exile.contains(&myr));
    }
}

/// Besides a player or an ability, every target of a spell that can target a
/// spell is recorded. The rule for a ceased Prepare target counts on that.
#[test]
fn spells_that_target_spells_have_no_target_in_another_zone() {
    let mut filters = 0;
    for def in &crate::card_def::CARD_DEFS {
        for spec in printing_target_specs_v1(def) {
            let TargetSpec::StandardV1(filter) = spec else {
                continue;
            };
            let takes = |zone| crate::standard_cards_v1::target_zone_allows(filter, zone);
            if takes(Zone::Stack) {
                filters += 1;
                let unrecorded = [Zone::Graveyard, Zone::Exile, Zone::Hand, Zone::Library];
                assert!(!unrecorded.into_iter().any(takes), "{}: {spec:?}", def.name);
            }
        }
    }
    assert!(filters > 0);
}

/// An ability's target is held to the same records as a spell's.
#[test]
fn an_aang_trigger_at_a_ceased_prepared_recall_exiles_nothing() {
    let (mut state, recall) = prepared_recall_on_the_stack(P0);
    let colors = [ManaColor::W, ManaColor::U, ManaColor::U, ManaColor::U];
    let cards = ["Aang, Swift Savior", "Counterspell"];
    let [aang, counter] = give(&mut state, P1, cards, &colors, 1);
    cast(&mut state, P1, aang, &[]);
    let decision = pass_until_stack_resolves(&mut state);
    let Decision::ChooseTargets {
        player: PlayerId::P1,
        legal_targets,
        ..
    } = decision
    else {
        panic!("expected the trigger's target: {decision:?}");
    };
    let target = Target::Object(recall);
    assert!(legal_targets.contains(&target));
    issue_and_step_for_test(&mut state, Action::ChooseTarget(target)).unwrap();
    cast_at(&mut state, P1, counter, recall);
    resolve_top(&mut state);

    let departed_at = departure(&state, recall);
    let [row] = state.stack.as_slice() else {
        panic!("only the trigger is left: {:?}", state.stack);
    };
    assert_eq!(
        (row.kind, row.source),
        (StackItemKind::TriggeredAbility, aang)
    );
    assert_eq!(row.targets, [target]);
    assert_eq!(check(row, &state), Ok(()));
    assert_eq!(stack_target_legalities(row, &state), Ok(vec![false]));
    let records = named(&state, row.v4.stack_item_id, recall);
    let &[at] = records.as_slice() else {
        panic!("the trigger names Recall once: {records:?}");
    };
    assert!(at < departed_at);
    assert_one_altered_record_is_refused(&state, recall);
    let mut unnamed = without_event(&state, at);
    shift_cast_receipts(&mut unnamed, &[counter], -1);
    assert_eq!(check(row, &unnamed), refused(LACKING));
    let mut late = without_event(&with_event_again(&state, at, departed_at + 1), at);
    shift_cast_receipts(&mut late, &[counter], -1);
    assert_eq!(check(row, &late), refused(LIFETIME));

    resolve_top(&mut state);
    assert!(state.stack.is_empty());
    assert_eq!(state.objects.get(aang).zone, Zone::Battlefield);
    assert!(!state.exile.contains(&recall));
}

/// The row of a resolving Counterspell is kept for another one that targets it
/// (#1346). It is no part of the game: a save, a hash and a comparison don't
/// know it, and it is gone when the resolution ends.
#[test]
fn issue1346_the_held_row_of_a_resolving_spell_is_no_part_of_the_game() {
    let held = |state: &GameState| state.engine.event_history.held_row_v1().is_some();
    let (mut state, recall) = prepared_recall_on_the_stack(P0);
    let [lower] = give(&mut state, P1, ["Counterspell"], &[ManaColor::U; 2], 0);
    cast_at(&mut state, P1, lower, recall);
    let [upper] = give(&mut state, P0, ["Counterspell"], &[ManaColor::U; 2], 0);
    cast_at(&mut state, P0, upper, lower);
    misdirect(&mut state, lower, Target::Object(upper));
    assert_eq!(priority(&mut state), P0);
    assert!(!held(&state));

    // As it resolves, the upper one is off the stack.
    let mut running = state.clone();
    let row = running.stack.pop().unwrap();
    assert_eq!(row.source, upper);
    let aimed_at_it = running.stack.last().unwrap().clone();
    assert_eq!(aimed_at_it.source, lower);
    assert_eq!(check(&aimed_at_it, &running), refused(MISSING));
    let without = running.clone();
    hold_resolving_row_v1(&mut running, &row);
    assert!(held(&running));
    assert_eq!(check(&aimed_at_it, &running), Ok(()));
    assert_eq!(running, without);
    assert_eq!(running.state_hash(), without.state_hash());
    let saves = [&running, &without].map(|state| serde_json::to_vec(state).unwrap());
    assert_eq!(saves[0], saves[1]);
    let loaded = serde_round_trip(&running);
    assert!(!held(&loaded));
    assert_eq!(check(&aimed_at_it, &loaded), refused(MISSING));

    // Back on the stack for a prompt it counts once. Another row for the same
    // spell is still one too many.
    let mut back = running.clone();
    back.stack.push(row.clone());
    assert_eq!(check(&aimed_at_it, &back), Ok(()));
    let mut other = row.clone();
    other.controller = P1;
    let mut twice = running.clone();
    twice.stack.push(other);
    assert!(check(&aimed_at_it, &twice).is_err());

    // Nothing is kept for a spell that nothing on the stack targets.
    let mut alone = without.clone();
    alone.stack.pop();
    hold_resolving_row_v1(&mut alone, &row);
    assert!(!held(&alone));

    let mut ended = without;
    dropping_held_row_v1(&mut ended, |state| {
        hold_resolving_row_v1(state, &row);
        assert!(state.engine.event_history.held_row_v1().is_some());
    });
    assert!(!held(&ended));

    resolve_top(&mut state);
    assert!(!held(&state));
    let [left] = state.stack.as_slice() else {
        panic!("only Recall is left: {:?}", state.stack);
    };
    assert_eq!(left.source, recall);
    for spell in [lower, upper] {
        assert_eq!(state.objects.get(spell).zone, Zone::Graveyard);
    }
}
