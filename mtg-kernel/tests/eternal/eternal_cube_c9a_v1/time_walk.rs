//! Time Walk cast during resolution, from a linked hideaway or a second batch pick.

use super::{
    act, activate, cast, id, next, pass_until, pool, put, settle, settle_choosing, settled, zone,
    P0, P1,
};
use mtg_kernel::card_def::CARD_DEFS;
use mtg_kernel::effect::{
    EffectBooleanChoicePurpose, EffectObjectBinding, EffectTargetSelectionPurpose,
    PendingEffectChoice,
};
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::state::{
    AbilitySourceContractV4, CastMethodV4, GameState, ObjectLinkV4, SpellCastOriginV4,
    SpellCastRouteV4, StackItem, StackItemKind, StackSourceContractV4, Step, Target, Zone,
};

fn first_main(player: PlayerId) -> GameState {
    let library = [id("Plains"); 20];
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &library,
        &library,
        |id| CARD_DEFS[id as usize].object_name.into(),
        0x6082,
        player,
    );
    state.step = Step::Main1;
    state
}

fn exiled(state: &GameState, object: ObjectId) -> EffectObjectBinding {
    assert_eq!(zone(state, object), Zone::Exile);
    assert!(state.exile.contains(&object));
    EffectObjectBinding {
        object,
        expected_zone: Zone::Exile,
        expected_zone_change_count: state.objects.get(object).zone_change_count,
    }
}

fn assert_free_cast(
    state: &GameState,
    spell: &StackItem,
    card: EffectObjectBinding,
    owner: PlayerId,
    caster: PlayerId,
) {
    assert_eq!(spell.kind, StackItemKind::Spell);
    assert_eq!((spell.source, spell.controller), (card.object, caster));
    assert!(!spell.is_copy);
    let live = state.objects.get(card.object);
    assert_eq!(
        (live.zone, live.owner, live.controller),
        (Zone::Stack, owner, caster)
    );
    assert!(!state.exile.contains(&card.object));
    assert!(live.v4.face_down_v1.is_none());
    assert_eq!(live.zone_change_count, card.expected_zone_change_count + 1);
    let origin = SpellCastOriginV4 {
        origin_zone: Zone::Exile,
        origin_zone_change_count: card.expected_zone_change_count,
        route: SpellCastRouteV4::ResolvingEffectV1 {
            holder: caster,
            maximum_mana_value: None,
        },
        finalized_method: Some(CastMethodV4::Normal),
    };
    assert_eq!(live.v4.spell_cast_origin, Some(origin));
    assert_eq!(
        spell.v4.source_contract,
        Some(StackSourceContractV4::capture(
            state,
            card.object,
            CastMethodV4::Normal
        ))
    );
}

fn finish_turn(
    state: &mut GameState,
    earlier: &[StackItem],
    walk: Option<&StackItem>,
    owner: PlayerId,
    caster: PlayerId,
) {
    let active = state.active_player;
    if let Some(spell) = walk {
        // Resolve just Time Walk. Etali's first spell must still be waiting.
        act(state, Action::Pass);
        act(state, Action::Pass);
        assert!(
            matches!(next(state), Decision::CastSpellOrPass { player, .. } if player == active)
        );
        assert_eq!(zone(state, spell.source), Zone::Graveyard);
        assert!(state.players[owner.index()]
            .graveyard
            .contains(&spell.source));
        assert!(!state.players[owner.opponent().index()]
            .graveyard
            .contains(&spell.source));
        let schedule = state.extra_turn_v1.as_ref().unwrap();
        assert_eq!(schedule.queued.len(), 1);
        assert_eq!(schedule.queued[0].item.as_ref(), spell);
    }
    assert_eq!(state.stack.as_slice(), earlier);
    settled(state);
    if let [first] = earlier {
        assert_eq!(zone(state, first.source), Zone::Battlefield);
        assert!(state.players[caster.index()]
            .battlefield
            .contains(&first.source));
    }

    pass_until(state, |s| s.step == Step::Upkeep);
    if let Some(spell) = walk {
        let schedule = state.extra_turn_v1.as_ref().unwrap();
        assert_eq!(state.active_player, caster);
        assert_eq!(schedule.current_extra, Some(spell.v4.stack_item_id));
        assert!(schedule.queued.is_empty());
        pass_until(state, |s| s.step == Step::Main1);
        pass_until(state, |s| s.step == Step::Upkeep);
        assert_eq!(state.extra_turn_v1.as_ref().unwrap().current_extra, None);
    } else {
        assert!(state.extra_turn_v1.is_none());
    }
    assert_eq!(state.active_player, active.opponent());
}

/// Start both answers at the actual prompt. The parent is below any earlier
/// spell it cast. Only that parent should disappear when the answer completes.
fn check_outcomes(
    offered: &GameState,
    decision: Decision,
    walk: EffectObjectBinding,
    owner: PlayerId,
    caster: PlayerId,
) {
    let (parent, earlier) = offered.stack.split_first().unwrap();
    let pending = offered.engine.pending_effect.as_ref().unwrap();
    assert_eq!(&pending.resolving_item, parent);
    assert_ne!(parent.v4.stack_item_id.0, 0);
    assert_eq!(pending.ctx.stack_item_id, Some(parent.v4.stack_item_id));
    assert_eq!(parent.controller, caster);
    assert_eq!(
        parent.v4.ability_source_contract,
        Some(AbilitySourceContractV4::capture(offered, parent.source))
    );
    assert_eq!(offered.objects.get(walk.object).owner, owner);
    assert_eq!(offered.players[caster.index()].mana_pool, [0; 6]);
    assert!(offered.extra_turn_v1.is_none());

    let saved = serde_json::to_vec(offered).unwrap();
    for accept in [true, false] {
        let mut live = offered.clone();
        let mut restored: GameState = serde_json::from_slice(&saved).unwrap();
        assert_eq!(&restored, offered);
        assert_eq!(next(&mut restored), decision);
        let answer = match decision {
            Decision::ChooseEffectBoolean { .. } => Action::ChooseEffectBoolean(accept),
            Decision::ChooseEffectTargets { .. } if accept => {
                Action::ChooseEffectTarget(Target::Object(walk.object))
            }
            Decision::ChooseEffectTargets { .. } => Action::FinishEffectSelection,
            _ => panic!("unexpected Time Walk offer {decision:?}"),
        };
        engine::step(&mut live, answer.clone()).unwrap();
        engine::step(&mut restored, answer).unwrap();
        let priority = next(&mut live);
        assert_eq!(next(&mut restored), priority);
        assert!(
            matches!(priority, Decision::CastSpellOrPass { player, .. } if player == offered.active_player)
        );
        assert_eq!(live, restored);
        assert_eq!(live.active_player, offered.active_player);
        assert!(live.engine.pending_effect.is_none());
        assert!(live.engine.pending_cast.is_none());
        assert!(live.extra_turn_v1.is_none());
        assert_eq!(
            live.objects.get(parent.source),
            offered.objects.get(parent.source)
        );
        assert_eq!(
            live.players[caster.index()].spells_cast_this_turn,
            offered.players[caster.index()].spells_cast_this_turn + u16::from(accept)
        );
        let spell = if accept {
            let (spell, below) = live.stack.split_last().unwrap();
            assert_eq!(below, earlier);
            assert_free_cast(&live, spell, walk, owner, caster);
            Some(spell.clone())
        } else {
            assert_eq!(live.exile, offered.exile);
            assert_eq!(
                live.objects.get(walk.object),
                offered.objects.get(walk.object)
            );
            None
        };
        for state in [&mut live, &mut restored] {
            finish_turn(state, earlier, spell.as_ref(), owner, caster);
        }
        assert_eq!(live, restored);
    }
}

#[test]
fn shelldock_isle_casts_its_hidden_time_walk() {
    for caster in [P0, P1] {
        for owner in [caster, caster.opponent()] {
            let mut state = first_main(owner);
            let isle = put(&mut state, owner, "Shelldock Isle", Zone::Hand);
            let walk = put(&mut state, owner, "Time Walk", Zone::Library);
            put(&mut state, owner, "Forest", Zone::Library);
            let island = put(&mut state, caster, "Island", Zone::Hand);
            let transfer = (owner != caster).then(|| {
                let cub = put(&mut state, owner, "Badgermole Cub", Zone::Hand);
                let dominate = put(&mut state, caster, "Dominate", Zone::Hand);
                pool(&mut state, owner, &[ManaColor::G], 1);
                pool(&mut state, caster, &[ManaColor::U, ManaColor::U], 1);
                (cub, dominate)
            });

            act(&mut state, Action::PlayLand(isle));
            let Some(Decision::ChooseEffectTargets {
                player,
                source,
                min_targets: 1,
                max_targets: 1,
                legal_targets,
                ..
            }) = settle(&mut state)
            else {
                panic!("missing hideaway selection");
            };
            assert_eq!((player, source), (owner, isle));
            assert_eq!(legal_targets.len(), 4);
            assert!(legal_targets.contains(&Target::Object(walk)));
            act(&mut state, Action::ChooseEffectTarget(Target::Object(walk)));
            settled(&mut state);
            let hidden = exiled(&state, walk);
            let face = state.objects.get(walk).v4.face_down_v1.unwrap();
            assert_eq!(face.lookers, 1 << owner.index());
            assert_eq!(
                face.hidden_by,
                Some(ObjectLinkV4 {
                    object: isle,
                    zone_change_count: state.objects.get(isle).zone_change_count,
                })
            );
            assert!(state.objects.get(isle).tapped);

            if let Some((cub, dominate)) = transfer {
                // Animate the Isle so Dominate can take it without breaking its hideaway link.
                cast(&mut state, cub, &[]);
                settle_choosing(&mut state, isle);
                act(&mut state, Action::Pass);
                cast(&mut state, dominate, &[Target::Object(isle)]);
                settled(&mut state);
            }
            assert_eq!(state.objects.get(isle).controller, caster);
            pass_until(&mut state, |s| {
                s.step == Step::Main1 && s.active_player == caster && !s.objects.get(isle).tapped
            });
            act(&mut state, Action::PlayLand(island));
            if owner != caster {
                // Cast on the owner's turn. The caster's extra turn must be
                // followed by that same player's still-pending regular turn.
                pass_until(&mut state, |s| {
                    s.step == Step::Main1 && s.active_player == owner
                });
                act(&mut state, Action::Pass);
            }
            act(&mut state, Action::ActivateManaAbility(island));
            activate(&mut state, isle, 0, &[]);
            assert!(matches!(next(&mut state), Decision::CastSpellOrPass { .. }));
            let activation = state.stack.last().unwrap().clone();
            assert_eq!(activation.kind, StackItemKind::ActivatedAbility);
            assert_eq!(activation.source, isle);
            let offer = settle(&mut state).expect("Shelldock should offer the hidden card");
            let Decision::ChooseEffectBoolean {
                player,
                source,
                default: Some(false),
                purpose: EffectBooleanChoicePurpose::ExilePlay { choice },
            } = &offer
            else {
                panic!("expected the hideaway play offer, got {offer:?}");
            };
            assert_eq!((*player, *source), (caster, isle));
            assert_eq!(choice.card, Some(hidden));
            assert_eq!(choice.limit, None);
            assert_eq!(state.stack, [activation]);
            assert_eq!(state.active_player, owner);
            assert!(state.objects.get(isle).tapped);
            assert!(state.objects.get(island).tapped);
            assert_eq!(exiled(&state, walk), hidden);
            let offered_face = state.objects.get(walk).v4.face_down_v1.unwrap();
            assert_eq!(offered_face.hidden_by, face.hidden_by);
            assert_eq!(offered_face.lookers, face.lookers | (1 << caster.index()));
            check_outcomes(&state, offer, hidden, owner, caster);
        }
    }
}

#[test]
fn etali_casts_opponents_time_walk_second() {
    for caster in [P0, P1] {
        let owner = caster.opponent();
        let mut state = first_main(caster);
        let elves = put(&mut state, caster, "Llanowar Elves", Zone::Library);
        let walk = put(&mut state, owner, "Time Walk", Zone::Library);
        let etali = put(&mut state, caster, "Etali, Primal Conqueror", Zone::Hand);
        pool(&mut state, caster, &[ManaColor::R, ManaColor::R], 5);
        cast(&mut state, etali, &[]);
        let Some(Decision::ChooseEffectTargets {
            player,
            source,
            legal_targets,
            can_finish: true,
            ..
        }) = settle(&mut state)
        else {
            panic!("missing Etali's first pick");
        };
        assert_eq!((player, source), (caster, etali));
        assert_eq!(legal_targets.len(), 2);
        assert!(legal_targets.contains(&Target::Object(elves)));
        assert!(legal_targets.contains(&Target::Object(walk)));
        let first = exiled(&state, elves);
        let second = exiled(&state, walk);
        assert_eq!(state.stack.len(), 1);
        let trigger = state.stack[0].clone();
        assert_eq!(trigger.kind, StackItemKind::TriggeredAbility);
        act(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(elves)),
        );

        let offer = next(&mut state);
        assert_eq!(
            offer,
            Decision::ChooseEffectTargets {
                player: caster,
                source: etali,
                selected_count: 0,
                min_targets: 0,
                max_targets: 1,
                legal_targets: vec![Target::Object(walk)],
                can_finish: true,
            }
        );
        assert_eq!(state.stack.len(), 2);
        assert_eq!(state.stack[0], trigger);
        assert_free_cast(&state, &state.stack[1], first, caster, caster);
        assert_eq!(exiled(&state, walk), second);
        let pending = state.engine.pending_effect.as_ref().unwrap();
        let Some(PendingEffectChoice::SelectTargets {
            purpose: EffectTargetSelectionPurpose::ExileBatch { choice },
            legal,
            ..
        }) = &pending.choice
        else {
            panic!("missing Etali's batch continuation");
        };
        assert_eq!(choice.cast, [first]);
        assert_eq!(legal.len(), 1);
        assert_eq!(legal[0].expected_object, Some(second));
        check_outcomes(&state, offer, second, owner, caster);
    }
}
