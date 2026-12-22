use crate::engine::*;
use crate::policy_observation_v6::tests::{put, ready_state};
use Zone::Battlefield;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

// The original search replayed all earlier choices for each candidate.
fn original_activation_target_prefix_can_complete(
    source: ObjectId,
    ability: &ActivatedAbilityDef,
    targets_chosen: &[Target],
    state: &GameState,
) -> bool {
    #[cfg(feature = "popular-202612-fixtures")]
    if !crate::popular_w07_v1::activation_allowed(state, source, ability) {
        return false;
    }
    let max = usize::from(target_count(ability.target_spec));
    if targets_chosen.len() > max {
        return false;
    }
    let mut validated_prefix = Vec::with_capacity(targets_chosen.len());
    for &target in targets_chosen {
        if !payable_activation_legal_targets_for(source, ability, &validated_prefix, state)
            .contains(&target)
        {
            return false;
        }
        validated_prefix.push(target);
    }
    if targets_chosen.len() >= usize::from(target_min_count(ability.target_spec)) {
        return true;
    }
    payable_activation_legal_targets_for(source, ability, targets_chosen, state)
        .into_iter()
        .any(|candidate| {
            let mut next = targets_chosen.to_vec();
            next.push(candidate);
            original_activation_target_prefix_can_complete(source, ability, &next, state)
        })
}

fn original_activation_target_choices(
    source: ObjectId,
    ability: &ActivatedAbilityDef,
    targets_chosen: &[Target],
    state: &GameState,
) -> (Vec<Target>, bool) {
    let min = usize::from(target_min_count(ability.target_spec));
    let candidates = |prefix: &[Target]| {
        original_ordinary_next_activation_targets(source, ability, prefix, state)
    };
    // Standard Bearer and Coalition Honor Guard: the obligation applies only
    // while an opponent of the activating controller controls one of them.
    #[cfg(feature = "eternal-fixtures")]
    if crate::eternal_sideboard_s1d_v1::statics::flagbearer_requirement_applies(
        state,
        state.objects.get(source).controller,
    ) {
        return crate::eternal_sideboard_s1d_v1::flagbearer::target_choices(
            state,
            ability.target_spec,
            targets_chosen,
            min,
            Some(usize::from(target_count(ability.target_spec))),
            candidates,
        );
    }
    (candidates(targets_chosen), targets_chosen.len() >= min)
}

fn original_ordinary_next_activation_targets(
    source: ObjectId,
    ability: &ActivatedAbilityDef,
    targets_chosen: &[Target],
    state: &GameState,
) -> Vec<Target> {
    payable_activation_legal_targets_for(source, ability, targets_chosen, state)
        .into_iter()
        .filter(|candidate| {
            let mut next = targets_chosen.to_vec();
            next.push(*candidate);
            original_activation_target_prefix_can_complete(source, ability, &next, state)
        })
        .collect()
}

// Any extra metered step here would cross the bound. Compare all fields,
// including attribution of the first halt, on success and refusal alike.
fn at_limit<T>(
    state: &GameState,
    f: impl FnOnce(&GameState) -> Result<T, String>,
) -> Result<T, String> {
    let mut meter = crate::event_history_v1::StepBudgetV1 {
        steps: 7,
        ..Default::default()
    };
    let before = meter;
    let result = step_bound_v1::with_bound_v1(7, || {
        step_bound_v1::validate_with_meter_v1(state, &mut meter, f)
    });
    assert_eq!(meter, before);
    result
}

fn check(
    state: &GameState,
    source: ObjectId,
    ability: &ActivatedAbilityDef,
    prefix: &[Target],
) -> (Vec<Target>, bool) {
    let expected = at_limit(state, |s| {
        Ok((
            original_activation_target_prefix_can_complete(source, ability, prefix, s),
            original_activation_target_choices(source, ability, prefix, s),
        ))
    })
    .unwrap();
    let actual = at_limit(state, |s| {
        Ok((
            activation_target_prefix_can_complete(source, ability, prefix, s),
            activation_target_choices(source, ability, prefix, s),
        ))
    })
    .unwrap();
    assert_eq!(actual, expected, "{:?} {prefix:?}", ability.target_spec);
    actual.1
}

fn shaman(state: &mut GameState) -> (ObjectId, ActivatedAbilityDef) {
    let source = put(state, P0, "Gorilla Shaman", Battlefield);
    let card = state.objects.get(source).card_def;
    (
        source,
        card_def::CARD_DEFS[usize::from(card)].activated_abilities[0],
    )
}

#[test]
fn dependent_slots_reject_dead_ends_and_revalidate_incoming_prefixes() {
    let mut state = ready_state();
    let (source, mut ability) = shaman(&mut state);
    ability.cost = &[];
    ability.target_spec = TargetSpec::PlayerThenTheirCreature;
    let own = Target::Player(P0);
    let other = Target::Player(P1);
    assert_eq!(check(&state, source, &ability, &[]), (vec![own], false));
    let elf = Target::Object(put(&mut state, P1, "Llanowar Elves", Battlefield));
    assert_eq!(
        check(&state, source, &ability, &[]),
        (vec![own, other], false)
    );
    assert_eq!(
        check(&state, source, &ability, &[other]),
        (vec![elf], false)
    );
    for prefix in [&[elf][..], &[own, elf], &[other, elf], &[other, elf, elf]] {
        check(&state, source, &ability, prefix);
    }
    ability.activation_target_filter =
        ActivationTargetFilter::CreatureSubtype(card_def::Subtype::Elf);
    ability.target_spec = TargetSpec::Creature;
    assert_eq!(check(&state, source, &ability, &[]), (vec![elf], false));
}

#[test]
fn optional_order_distinctness_and_stopping() {
    let mut state = ready_state();
    let (source, mut ability) = shaman(&mut state);
    ability.cost = &[];
    ability.target_spec = TargetSpec::UpToTwoCreatures;
    let first = Target::Object(source);
    let second = Target::Object(put(&mut state, P1, "Llanowar Elves", Battlefield));
    assert_eq!(
        check(&state, source, &ability, &[]),
        (vec![first, second], true)
    );
    assert_eq!(
        check(&state, source, &ability, &[first]),
        (vec![second], true)
    );
    for prefix in [
        &[second, first][..],
        &[first, first],
        &[Target::Player(P0)],
        &[Target::Object(ObjectId(9999))],
    ] {
        assert_eq!(check(&state, source, &ability, prefix), (vec![], true));
    }
    #[cfg(feature = "eternal-fixtures")]
    {
        let bearer = Target::Object(put(&mut state, P1, "Standard Bearer", Battlefield));
        assert_eq!(
            check(&state, source, &ability, &[]),
            (vec![first, second, bearer], true)
        );
        assert_eq!(
            check(&state, source, &ability, &[second]),
            (vec![bearer], false)
        );
        assert_eq!(
            check(&state, source, &ability, &[bearer]),
            (vec![first, second], true)
        );
    }
}

#[test]
fn double_x_payment_restoration_and_first_refusals() {
    let mut state = ready_state();
    let (source, ability) = shaman(&mut state);
    let cheap = Target::Object(put(&mut state, P1, "Great Furnace", Battlefield));
    let costly = Target::Object(put(&mut state, P1, "Ichor Wellspring", Battlefield));
    let mana = mana::ManaColor::C.pool_index();
    state.players[0].mana_pool[mana] = 4;
    assert_eq!(check(&state, source, &ability, &[]), (vec![cheap], false));
    check(&state, source, &ability, &[costly]);
    state.players[0].mana_pool[mana] = 5;
    assert_eq!(
        check(&state, source, &ability, &[]),
        (vec![cheap, costly], false)
    );
    assert_eq!(activation_x_value(&ability, &[costly], &state), Ok(2));
    begin_activation(&mut state, P0, source, 0);
    apply_choose_target(&mut state, costly).unwrap();
    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    let validate = |state: &GameState| {
        at_limit(state, |s| {
            validate_pending_activation(s, s.engine.pending_activation.as_ref().unwrap())
        })
    };
    assert_eq!(validate(&restored), Ok(()));
    restored.players[0].mana_pool[mana] = 4;
    assert_eq!(
        validate(&restored).unwrap_err(),
        "pending activation carries an illegal target prefix"
    );
    restored
        .engine
        .pending_activation
        .as_mut()
        .unwrap()
        .target_contracts
        .clear();
    assert_eq!(
        validate(&restored).unwrap_err(),
        "pending activation target contract changed"
    );
    restored.objects.get_mut(source).zone = Zone::Graveyard;
    assert_eq!(
        validate(&restored).unwrap_err(),
        "pending activation source left its activation zone"
    );
    restored.objects.get_mut(source).zone_change_count += 1;
    assert_eq!(
        validate(&restored).unwrap_err(),
        "pending activation source incarnation changed"
    );
}

#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn exhaust_is_checked_again_after_payment() {
    let mut state = ready_state();
    let source = put(&mut state, P0, "Riverchurn Monument", Battlefield);
    let card = state.objects.get(source).card_def;
    let ability = &card_def::CARD_DEFS[usize::from(card)].activated_abilities[1];
    let prefix = &[Target::Player(P0)];
    assert_eq!(
        check(&state, source, ability, prefix),
        (vec![Target::Player(P1)], true)
    );
    let captured = AbilitySourceContractV4::capture(&state, source);
    crate::popular_w07_v1::activation_paid(&mut state, captured, ability);
    assert_eq!(check(&state, source, ability, prefix), (vec![], true));
    assert!(!activation_target_prefix_can_complete(
        source, ability, prefix, &state
    ));
}
