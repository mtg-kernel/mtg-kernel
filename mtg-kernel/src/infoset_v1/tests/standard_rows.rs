//! The Standard rows in #1732. Exercise each reader after loading the
//! payload. Exchange a hidden land in each hand with one below Chandra's
//! top five, keeping the same public decklists.
use super::*;
use crate::card_def::card_id_by_name;
use crate::effect::{EffectObjectBinding, ExecCtx};
use crate::engine::{advance_until_decision, issue_and_step_for_test as act, Action, Decision};
use crate::event::{propose_and_commit, ProposedEvent};
use crate::ids::ObjectId;
use crate::mana::ManaColor;
use crate::standard_cards_v1::{self as standard, StandardOpV1 as Op};
use crate::state::{GameState, StackTargetContractV4, Target, Zone};

const BOTH: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
const UNNAMED: &str = "an unregistered tuple holds an object and numbers under ";

fn put(game: &mut GameState, card: ObjectId, zone: Zone) {
    propose_and_commit(game, ProposedEvent::zone_change(card, zone));
    assert_eq!(game.objects.get(card).zone, zone);
}

fn check(
    name: &str,
    field: &str,
    prepare: impl Fn(&mut GameState, ExecCtx, ObjectId) -> ObjectId,
    read: impl Fn(&mut GameState, PlayerId, ObjectId),
) {
    let cards = [
        name,
        "Llanowar Elves",
        "Forest",
        "Lightning Bolt",
        "Highway Robbery",
        "Swamp",
        "Mountain",
        "Island",
        "Plains",
        "Mountain",
    ]
    .map(|card| card_id_by_name(card).unwrap());
    let lists = [cards.to_vec(), cards.to_vec()];
    let template = import_template();
    for me in BOTH {
        let world = |swap: Option<PlayerId>| {
            let mut decks = lists.clone();
            if let Some(hidden) = swap {
                decks[hidden.index()].swap(2, 8);
            }
            let mut game = copy_game_starting(&decks, &ALTERNATE_THREE, me);
            let source = hand_card(&game, me, cards[0]);
            let elves = hand_card(&game, me, cards[1]);
            let card = prepare(&mut game, ExecCtx::no_targets(source, me), elves);
            assert!(matches!(
                advance_until_decision(&mut game),
                Decision::CastSpellOrPass { .. }
            ));
            (game, card)
        };
        let (game, card) = world(None);
        read(&mut game.clone(), me, card);
        for viewer in BOTH {
            let (other, _) = world(Some(viewer.opponent()));
            for (mode, export) in EXPORT_MODES {
                let at = format!("{name}, {me:?}, {viewer:?}, {mode}");
                let export_game = |state| export(&token_input(state, viewer, &lists));
                if mode == "v1" {
                    let detail = format!("{UNNAMED}`{field}`");
                    for state in [&game, &other] {
                        assert_export_refused(export_game(state), RefusalCodeV1::R2, &detail, &at);
                    }
                    continue;
                }
                let out = export_game(&game).unwrap_or_else(|error| panic!("{at}: {error:?}"));
                let twin = export_game(&other).unwrap_or_else(|error| panic!("{at}: {error:?}"));
                assert!(out.bytes == twin.bytes, "{at}: revealed a hidden land");
                let slot = out
                    .tracked_natives
                    .iter()
                    .position(|&id| id == card)
                    .unwrap();
                let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
                let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
                if let Err(error) = payload.import() {
                    panic!("{at}: {error}");
                }
                // The session can pass for both players and resolve Bankbuster.
                // Read the saved decision before those passes.
                let mut loaded: GameState = serde_json::from_value(payload.state).unwrap();
                read(&mut loaded, me, ObjectId(slot as u32));
                act(&mut loaded, Action::Pass).unwrap();
            }
        }
    }
}

#[test]
fn issue1732_bankbuster_remembers_its_last_charge_after_leaving() {
    for charge in [1, 2] {
        check(
            "Reckoner Bankbuster",
            "last_charge",
            |game, ctx, _| {
                put(game, ctx.source, Zone::Battlefield);
                game.objects.get_mut(ctx.source).counters.charge = charge;
                game.players[ctx.controller.index()].mana_pool[ManaColor::C.pool_index()] = 2;
                act(game, Action::ActivateAbility(ctx.source, 0)).unwrap();
                advance_until_decision(game);
                put(game, ctx.source, Zone::Graveyard);
                ctx.source
            },
            |game, me, _| {
                assert_eq!(game.stack.len(), 1);
                let before = game.players[me.index()].hand.len();
                pass_until_stack_empty(game);
                let player = &game.players[me.index()];
                assert_eq!(player.hand.len(), before + 1);
                assert_eq!(player.battlefield.len(), if charge == 1 { 2 } else { 0 });
            },
        );
    }
}

#[test]
fn issue1732_breach_keeps_the_phyrexian_type() {
    check(
        "Breach the Multiverse",
        "phyrexians",
        |game, ctx, elves| {
            put(game, ctx.source, Zone::Graveyard);
            put(game, elves, Zone::Battlefield);
            standard::execute(&Op::ControlledCreaturesBecomePhyrexian, &ctx, game);
            elves
        },
        |game, _, elves| assert!(standard::is_phyrexian(game, elves)),
    );
}

#[test]
fn issue1732_irencrag_stays_everflame() {
    check(
        "The Irencrag",
        "everflames",
        |game, ctx, _| {
            put(game, ctx.source, Zone::Battlefield);
            let binding = EffectObjectBinding {
                object: ctx.source,
                expected_zone: Zone::Battlefield,
                expected_zone_change_count: game.objects.get(ctx.source).zone_change_count,
            };
            standard::become_everflame(game, binding);
            ctx.source
        },
        |game, _, card| assert!(standard::is_everflame(game, card)),
    );
}

#[test]
fn issue1732_chandra_allows_only_one_spell_from_the_group() {
    fn cast_bolt(game: &mut GameState, me: PlayerId) {
        let def = card_id_by_name("Lightning Bolt").unwrap();
        let bolt = *game
            .exile
            .iter()
            .find(|&&id| game.objects.get(id).card_def == def)
            .unwrap();
        game.players[me.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        act(game, Action::CastSpell(bolt)).unwrap();
        advance_until_decision(game);
        let target = Target::Player(me.opponent());
        act(game, Action::ChooseTarget(target)).unwrap();
        pass_until_stack_empty(game);
    }
    for spent in [false, true] {
        check(
            "Chandra, Hope's Beacon",
            "exile_cast_groups",
            |game, ctx, _| {
                put(game, ctx.source, Zone::Graveyard);
                standard::execute(&Op::ExileTopFiveMayCastOneInstantOrSorcery, &ctx, game);
                let robbery = game.exile[1];
                if spent {
                    cast_bolt(game, ctx.controller);
                }
                robbery
            },
            |game, me, robbery| {
                assert_eq!(standard::exile_cast_group_spent(game, robbery), spent);
                if !spent {
                    cast_bolt(game, me);
                    assert!(standard::exile_cast_group_spent(game, robbery));
                }
            },
        );
    }
}

#[test]
fn issue1732_gateway_express_stays_solved() {
    check(
        "Case of the Gateway Express",
        "solved_cases",
        |game, ctx, _| {
            put(game, ctx.source, Zone::Battlefield);
            let count = game.objects.get(ctx.source).zone_change_count;
            let saved = serde_json::json!({"solved_cases": [[ctx.source, count]]});
            game.standard_v1 = Some(serde_json::from_value(saved).unwrap());
            ctx.source
        },
        |game, _, case| assert!(standard::case_solved(game, case)),
    );
}

#[test]
fn issue1732_uneaten_feast_keeps_the_graveyard_cast_grant() {
    check(
        "Case of the Uneaten Feast",
        "graveyard_casts",
        |game, ctx, elves| {
            put(game, ctx.source, Zone::Graveyard);
            put(game, elves, Zone::Graveyard);
            standard::execute(&Op::GraveyardCreaturesCastableThisTurn, &ctx, game);
            elves
        },
        |game, me, elves| {
            let count = game.objects.get(elves).zone_change_count;
            let granted = standard::standard_graveyard_cast_granted;
            assert!(granted(game, elves, me, count));
            assert!(!granted(game, elves, me.opponent(), count));
        },
    );
}

#[test]
fn issue1732_braided_net_stops_activations_until_untap() {
    check(
        "Braided Net",
        "net_locks",
        |game, mut ctx, elves| {
            put(game, ctx.source, Zone::Battlefield);
            put(game, elves, Zone::Battlefield);
            let target = Target::Object(elves);
            ctx.targets.push(target);
            ctx.target_contracts
                .push(StackTargetContractV4::capture(game, target));
            standard::execute(&Op::TapTargetAndLockActivations, &ctx, game);
            elves
        },
        |game, _, elves| {
            assert!(standard::activations_locked(game, elves));
            game.objects.get_mut(elves).tapped = false;
            standard::release_untapped_locks(game);
            assert!(!standard::activations_locked(game, elves));
        },
    );
}

#[test]
fn issue1732_the_phyrexian_row_cannot_identify_the_returning_elf() {
    let elf = card_id_by_name("Llanowar Elves").unwrap();
    let land = card_id_by_name("Forest").unwrap();
    let lists = [vec![elf, elf, land, land], vec![elf, elf, land, land]];
    for me in BOTH {
        let mut game = copy_game_starting(&lists, &ALTERNATE_THREE, me);
        let hand = &game.players[me.index()].hand;
        let twins = [hand[0], hand[1]];
        put(&mut game, twins[0], Zone::Battlefield);
        let ctx = ExecCtx::no_targets(twins[0], me);
        standard::execute(&Op::ControlledCreaturesBecomePhyrexian, &ctx, &mut game);
        assert!(standard::is_phyrexian(&game, twins[0]));
        put(&mut game, twins[0], Zone::Hand);
        let games = twins.map(|card| {
            let mut state = game.clone();
            put(&mut state, card, Zone::Battlefield);
            assert!(!standard::is_phyrexian(&state, card));
            state
        });
        for (mode, export) in EXPORT_MODES {
            let at = format!("{me:?}, {mode}");
            let answers = games.each_ref().map(|state| {
                let out = export(&token_input(state, me.opponent(), &lists));
                if mode == "v1" {
                    let detail = format!("{UNNAMED}`phyrexians`");
                    assert_export_refused(out, RefusalCodeV1::R2, &detail, &at);
                    return None;
                }
                let out = out.unwrap_or_else(|error| panic!("{at}: {error:?}"));
                let rows = serde_json::to_value(&out.state.standard_v1).unwrap();
                assert!(rows.get("phyrexians").is_none(), "{at}");
                Some(out.bytes)
            });
            assert!(answers[0] == answers[1], "{at}");
        }
    }
}
