//! Blue Sun's Twilight and Reflection of Kiki-Jiki copy a disguised creature (#1677).
//! The token is a 2/2 without a name that also has ward {2} (CR 702.168a, 707.2).

use super::*;
use mtg_kernel::effect::EffectBooleanChoicePurpose;
use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
use mtg_kernel::rl;
use mtg_kernel::surface_v2::HarnessSurfaceV2;

const HIDDEN: &str = "Flourishing Bloom-Kin";

/// Plays `action` in the game and in a saved and loaded copy of it, which must agree.
fn play(state: &mut GameState, action: Action) {
    let saved = serde_json::to_vec(state).unwrap();
    let mut loaded: GameState = serde_json::from_slice(&saved).unwrap();
    act(&mut loaded, action.clone());
    act(state, action);
    assert_eq!(next(&mut loaded), next(state));
    assert_eq!(loaded.state_hash(), state.state_hash());
}

fn turn_of(state: &mut GameState, player: PlayerId) {
    state.active_player = player;
    state.priority_player = player;
}

fn mana(state: &mut GameState, player: PlayerId, color: ManaColor, colored: u8, generic: u8) {
    let pool = &mut state.players[player.index()].mana_pool;
    *pool = [0; 6];
    pool[color.pool_index()] = colored;
    pool[5] = generic;
}

/// Resolves the stack and returns who was asked to pay {2} for ward.
fn resolve(state: &mut GameState, pay: bool) -> Vec<PlayerId> {
    let mut asked = Vec::new();
    loop {
        let action = match next(state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return asked,
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            Decision::ChooseEffectBoolean {
                player,
                source,
                purpose: EffectBooleanChoicePurpose::CounterUnlessPaysGeneric { generic: 2, .. },
                ..
            } => {
                if state.objects.get(source).v4.face_down_v1.is_none() {
                    assert_payment_is_shown(state, player);
                }
                asked.push(player);
                Action::ChooseEffectBoolean(pay)
            }
            other => panic!("unexpected decision: {other:?}"),
        };
        play(state, action);
    }
}

/// The player who decides about the ward of a copy sees that decision.
fn assert_payment_is_shown(state: &GameState, payer: PlayerId) {
    let mut state = state.clone();
    let mut surface = PolicySurfaceV5::new_with_engine_priority_v1();
    let decision = surface.next_decision(&mut state).unwrap();
    assert_eq!(decision.actor(&state), Some(payer));
    let view = rl::observe_policy_v5(&state, &surface, payer, 0, 0, 0, 1).unwrap();
    assert_hides_the_card(&state, payer, &serde_json::to_string(&view).unwrap());
}

/// Only a player who may look at the face-down card can find its name in `view`.
fn assert_hides_the_card(state: &GameState, viewer: PlayerId, view: &str) {
    let may_look = state.objects.iter().any(|(_, live)| {
        live.v4
            .face_down_v1
            .is_some_and(|face| face.lookers & (1 << viewer.index()) != 0)
    });
    assert!(may_look || !view.contains(HIDDEN), "{viewer:?}");
}

/// `holder` casts the creature face down in its own main phase.
fn disguised(state: &mut GameState, holder: PlayerId) -> ObjectId {
    turn_of(state, holder);
    let creature = put(state, holder, HIDDEN, Zone::Hand);
    mana(state, holder, ManaColor::G, 0, 3);
    next(state);
    play(state, Action::CastSpell(creature));
    if let Decision::ChooseCastMode { .. } = next(state) {
        play(state, Action::ChooseCastMode(engine::CastMode::Alternative));
    }
    assert!(resolve(state, false).is_empty());
    assert_disguised(state, creature, holder);
    creature
}

fn assert_disguised(state: &GameState, creature: ObjectId, controller: PlayerId) {
    let live = state.objects.get(creature);
    assert_eq!(live.zone, Zone::Battlefield);
    assert_eq!(live.controller, controller);
    assert!(live.v4.face_down_v1.is_some());
    assert_eq!(live.v4.ward_generic, 2);
}

/// Runs `copy` and returns the only token that it made for `player`. A token that `player` only
/// took control of was there before.
fn new_token(
    state: &mut GameState,
    player: PlayerId,
    copy: impl FnOnce(&mut GameState),
) -> ObjectId {
    let before: Vec<ObjectId> = state.objects.iter().map(|(id, _)| id).collect();
    copy(state);
    let side = &state.players[player.index()].battlefield;
    let mut tokens = side
        .iter()
        .copied()
        .filter(|id| !before.contains(id) && state.objects.get(*id).v4.is_token);
    let token = tokens.next().expect("a token copy");
    assert_eq!(tokens.next(), None);
    token
}

/// `player` casts Twilight with X = 5, pays for a ward, and gets the copy.
fn twilight(state: &mut GameState, player: PlayerId, target: ObjectId) -> ObjectId {
    let warded = state.objects.get(target).controller != player;
    new_token(state, player, |state| {
        let spell = put(state, player, "Blue Sun's Twilight", Zone::Hand);
        mana(state, player, ManaColor::U, 2, 7);
        next(state);
        play(state, Action::CastSpell(spell));
        play(state, Action::ChooseTarget(Target::Object(target)));
        // The target has mana value 0, so the options start at X = 0.
        assert!(matches!(
            next(state),
            Decision::ChooseEffectOption { option_count, .. } if option_count > 5
        ));
        play(state, Action::ChooseEffectOption(5));
        let asked = if warded { vec![player] } else { Vec::new() };
        assert_eq!(resolve(state, true), asked);
        assert_eq!(state.objects.get(target).controller, player);
    })
}

/// `player` controls Reflection of Kiki-Jiki, the back of Fable.
fn reflection(state: &mut GameState, player: PlayerId) -> ObjectId {
    let fable = put(
        state,
        player,
        "Fable of the Mirror-Breaker",
        Zone::Battlefield,
    );
    assert!(resolve(state, false).is_empty());
    event::propose_and_commit(state, ProposedEvent::transform_in_place(fable, 1));
    fable
}

/// `player` activates Reflection, untapped for it, and gets the copy.
fn reflect(state: &mut GameState, player: PlayerId, fable: ObjectId, target: ObjectId) -> ObjectId {
    new_token(state, player, |state| {
        state.objects.get_mut(fable).tapped = false;
        mana(state, player, ManaColor::R, 0, 1);
        next(state);
        play(state, Action::ActivateAbility(fable, 0));
        play(state, Action::ChooseTarget(Target::Object(target)));
        assert!(resolve(state, true).is_empty());
    })
}

/// Both players see a face-up 2/2 without a name and with ward {2}.
fn assert_warded_copy(state: &GameState, token: ObjectId) {
    assert!(state.objects.get(token).v4.face_down_v1.is_none());
    assert!(engine::effective_name(state, token).is_empty());
    assert_eq!(engine::object_mana_value(state, token), 0);
    assert_eq!(engine::object_color_mask(state, token), 0);
    assert_eq!(engine::effective_power(state, token), 2);
    assert_eq!(engine::effective_toughness(state, token), 2);
    for viewer in [P0, P1] {
        let view = rl::observe_v2(state, &HarnessSurfaceV2::new(), viewer, 0).unwrap();
        let card = view
            .projection
            .battlefield
            .iter()
            .flatten()
            .find(|card| card.stable.arena_id == token.0)
            .expect("on the battlefield");
        assert!(card.card_name.is_empty());
        assert_eq!(card.characteristics.effective_keywords.ward_generic, 2);
        assert_hides_the_card(state, viewer, &serde_json::to_string(&view).unwrap());
    }
}

/// The opponent's Burst Lightning at `token` is countered, or kills it if {2} is paid.
fn assert_ward_is_asked_for(state: &GameState, token: ObjectId) {
    let opponent = state.objects.get(token).controller.opponent();
    for pay in [false, true] {
        let mut state = state.clone();
        let burst = put(&mut state, opponent, "Burst Lightning", Zone::Hand);
        mana(&mut state, opponent, ManaColor::R, 1, 2);
        let decision = next(&mut state);
        if matches!(decision, Decision::CastSpellOrPass { player, .. } if player != opponent) {
            play(&mut state, Action::Pass);
        }
        play(&mut state, Action::CastSpell(burst));
        play(&mut state, Action::ChooseTarget(Target::Object(token)));
        assert_eq!(resolve(&mut state, pay), [opponent]);
        assert_eq!(state.objects.get(burst).zone, Zone::Graveyard);
        let stays = state.objects.get(token).zone == Zone::Battlefield;
        assert_eq!(stays, !pay);
    }
}

#[test]
fn issue1677_blue_suns_twilight_copies_the_ward_of_a_disguised_creature() {
    for player in [P0, P1] {
        for holder in [player.opponent(), player] {
            let mut state = game();
            let original = disguised(&mut state, holder);
            turn_of(&mut state, player);
            let token = twilight(&mut state, player, original);
            assert_disguised(&state, original, player);
            assert_warded_copy(&state, token);
            assert_ward_is_asked_for(&state, token);

            // A copy of the copy keeps the ward, whoever makes it.
            for copier in [player, player.opponent()] {
                let mut state = state.clone();
                turn_of(&mut state, copier);
                let later = twilight(&mut state, copier, token);
                for token in [token, later] {
                    assert_warded_copy(&state, token);
                    assert_ward_is_asked_for(&state, token);
                }
            }
        }
    }
}

#[test]
fn issue1677_reflection_of_kiki_jiki_copies_the_ward_of_a_disguised_creature() {
    for player in [P0, P1] {
        let mut state = game();
        let original = disguised(&mut state, player);
        let fable = reflection(&mut state, player);

        let token = reflect(&mut state, player, fable, original);

        // The opponent would see the same with another card face down. Nobody plays on with it:
        // the catalog has no second card with disguise.
        let mut other = state.clone();
        let card = other.objects.get_mut(original);
        card.card_def = card_id_by_name("Axebane Ferox").unwrap();
        card.name = "Axebane Ferox".into();
        let opponent = player.opponent();
        let seen =
            |game: &GameState| rl::observe_v2(game, &HarnessSurfaceV2::new(), opponent, 0).unwrap();
        assert_eq!(seen(&state), seen(&other));
        assert_disguised(&state, original, player);

        let later = reflect(&mut state, player, fable, token);
        for token in [token, later] {
            let haste = Keywords::HASTE;
            assert!(engine::has_effective_keyword(&state, token, haste));
            assert_warded_copy(&state, token);
            assert_ward_is_asked_for(&state, token);
        }
        to_end_step(&mut state);
        for token in [token, later] {
            assert_ne!(state.objects.get(token).zone, Zone::Battlefield);
        }
        assert_disguised(&state, original, player);
    }
}
