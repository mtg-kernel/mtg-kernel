//! The same top-card announcement and payment checks for Absent and Ending.

use super::{def, id, next, put, settled, zone, CARD_DEFS};
use mtg_kernel::engine::{self, Action, CastMode, Decision};
use mtg_kernel::event::CommittedEvent;
use mtg_kernel::ids::{ObjectId, PlayerId, StackItemId};
use mtg_kernel::state::{
    CastMethodV4, GameState, ObjectLinkV4, SpellCastOriginV4, SpellCastRouteV4, StackItemKind,
    StackSourceContractV4, StackTargetContractV4, Step, Target, Zone,
};

pub(crate) fn position(caster: PlayerId, name: &str) -> (GameState, ObjectId) {
    assert_eq!(def(name).cost.x_count, 1);
    let library = [id("Plains"), id("Island"), id("Forest")];
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &library,
        &library,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x945,
        caster,
    );
    state.step = Step::Main1;
    put(&mut state, caster, "Bolas's Citadel", Zone::Battlefield);
    let spell = put(&mut state, caster, name, Zone::Library);
    (state, spell)
}

fn reload_at(state: &GameState, offered: &Decision) -> GameState {
    let mut restored: GameState =
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(&restored, state);
    assert_eq!(&next(&mut restored), offered);
    restored
}

fn top_card_priority(state: &mut GameState, caster: PlayerId, spell: ObjectId) -> Decision {
    let priority = next(state);
    assert!(matches!(
        &priority,
        Decision::CastSpellOrPass { player, castable_spells, .. }
            if *player == caster && castable_spells.contains(&spell)
    ));
    assert!(state.stack.is_empty());
    assert_eq!(state.players[caster.index()].library[0], spell);
    priority
}

pub(crate) fn resolve(
    mut live: GameState,
    caster: PlayerId,
    spell: ObjectId,
    target: ObjectId,
    life_cost: i32,
    check_stack: impl FnOnce(&GameState),
) -> GameState {
    let priority = top_card_priority(&mut live, caster, spell);
    let seat = &live.players[caster.index()];
    let remaining = seat.library[1..].to_vec();
    let mana = seat.mana_pool;
    assert_ne!(mana, [0; 6]);
    let life = seat.life;
    let start = live.engine.event_history.len();
    let card = ObjectLinkV4 {
        object: spell,
        zone_change_count: live.objects.get(spell).zone_change_count,
    };
    let mut from_priority = reload_at(&live, &priority);
    let announce = |state: &mut GameState| {
        engine::step(state, Action::CastSpell(spell)).unwrap();
        let targeting = next(state);
        let pending = state.engine.pending_cast.as_ref().unwrap();
        assert_eq!((pending.spell, pending.controller), (spell, caster));
        assert_eq!(pending.cast_mode, Some(CastMode::Normal));
        assert_eq!(pending.origin_zone, Zone::Library);
        assert_eq!((pending.x_value, pending.wide_x_value_v59), (Some(0), None));
        targeting
    };
    // Reissue priority even after Dominate so spare mana cannot mask a
    // library offer that incorrectly requires the printed mana cost.
    let dry_targeting = {
        let mut dry = live.clone();
        dry.players[caster.index()].mana_pool = [0; 6];
        top_card_priority(&mut dry, caster, spell);
        let seat = &dry.players[caster.index()];
        assert_eq!(seat.mana_pool, [0; 6]);
        assert!(seat.restricted_mana_pool.is_empty());
        announce(&mut dry)
    };
    let targeting = announce(&mut live);
    assert_eq!(dry_targeting, targeting);
    assert_eq!(announce(&mut from_priority), targeting);
    assert_eq!(live, from_priority);
    assert!(matches!(
        &targeting,
        Decision::ChooseTargets { player, spell: source, remaining: 1, can_finish: false, legal_targets }
            if (*player, *source) == (caster, spell) && legal_targets.contains(&Target::Object(target))
    ));
    assert_eq!(live.players[caster.index()].mana_pool, mana);
    assert_eq!(live.players[caster.index()].life, life);
    let [placeholder] = live.stack.as_slice() else {
        panic!("expected one announced spell");
    };
    assert_eq!(placeholder.source, spell);
    let stack_id = placeholder.v4.stack_item_id;
    assert_ne!(stack_id.0, 0);
    let mut from_targeting = reload_at(&live, &targeting);

    // A fixed X goes directly from targeting to priority, with no X menu.
    let choose = |state: &mut GameState| {
        engine::step(state, Action::ChooseTarget(Target::Object(target))).unwrap();
        next(state)
    };
    let paid = choose(&mut live);
    assert!(matches!(paid, Decision::CastSpellOrPass { player, .. } if player == caster));
    for restored in [&mut from_priority, &mut from_targeting] {
        assert_eq!(choose(restored), paid);
        assert_eq!(*restored, live);
    }
    assert_finalized(&live, caster, card, target, stack_id);
    check_stack(&live);

    let check_payment = |state: &GameState| {
        let seat = &state.players[caster.index()];
        assert_eq!(seat.library, remaining);
        assert_eq!(seat.mana_pool, mana);
        assert_eq!(seat.life, life - life_cost);
        let mut losses =
            state.engine.event_history[start..]
                .iter()
                .filter_map(|event| match event {
                    CommittedEvent::LifeLoss { player, amount } => Some((*player, *amount)),
                    _ => None,
                });
        assert_eq!(losses.next(), Some((caster, life_cost)));
        assert_eq!(losses.next(), None);
    };
    check_payment(&live);
    let mut from_payment = reload_at(&live, &paid);
    assert_eq!(from_payment, live);
    settled(&mut live);
    for restored in [&mut from_priority, &mut from_targeting, &mut from_payment] {
        settled(restored);
        assert_eq!(*restored, live);
    }
    check_payment(&live);
    assert_eq!(zone(&live, spell), Zone::Graveyard);
    assert!(live.players[caster.index()].graveyard.contains(&spell));
    live
}

fn assert_finalized(
    state: &GameState,
    caster: PlayerId,
    card: ObjectLinkV4,
    target: ObjectId,
    stack_id: StackItemId,
) {
    let spell = card.object;
    assert!(state.engine.pending_cast.is_none());
    let [item] = state.stack.as_slice() else {
        panic!("expected one finalized spell");
    };
    assert_eq!(item.v4.stack_item_id, stack_id);
    assert_eq!(item.kind, StackItemKind::Spell);
    assert_eq!((item.source, item.controller), (spell, caster));
    assert!(!item.is_copy);
    assert_eq!(item.targets, [Target::Object(target)]);
    assert_eq!(
        item.v4.target_contracts,
        [StackTargetContractV4::of_object(state, target)]
    );
    assert_eq!(zone(state, target), Zone::Battlefield);
    assert_eq!(zone(state, spell), Zone::Stack);
    assert_eq!(item.v4.cast_method, Some(CastMethodV4::Normal));
    assert_eq!((item.v4.x_value, item.v4.mana_spent.0), (0, 0));
    let source = StackSourceContractV4::capture(state, spell, CastMethodV4::Normal);
    assert_eq!(item.v4.source_contract, Some(source));
    assert_eq!(source.finalized_cast_binding.unwrap().x_value, 0);
    assert_eq!(
        source.spell_cast_origin,
        Some(SpellCastOriginV4 {
            origin_zone: Zone::Library,
            origin_zone_change_count: card.zone_change_count,
            route: SpellCastRouteV4::LibraryPermissionV1 {
                holder: caster,
                permission_zone_change_count: card.zone_change_count,
            },
            finalized_method: Some(CastMethodV4::Normal),
        })
    );
    let casts = &state.eternal_v1.as_ref().unwrap().e5a.library_casts;
    let [grant] = casts.as_slice() else {
        panic!("expected one Citadel permission");
    };
    assert_eq!(grant.card, card);
    assert_eq!(grant.holder, caster);
    assert!(grant.pay_life);
}
