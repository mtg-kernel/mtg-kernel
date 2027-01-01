//! Metamorphosis Fanatic returns Phyrexian Metamorph, which copies a face-down permanent (#1635).
//! Metamorph becomes the 2/2 without a name, never the hidden card (CR 707.2, 708.2a).

use super::{
    act, cast, first_answer, id, keyword, next, pool, power_toughness, put, run_until,
    settle_first, settle_with, zone, P0, P1,
};
use mtg_kernel::card_def::{CardType, Keywords, CARD_DEFS};
use mtg_kernel::engine::{self, Action, CastMode, Decision};
use mtg_kernel::event::{self, ProposedEvent};
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::infoset_v1::{export_v2, export_v3, ExportInputV1};
use mtg_kernel::mana::ManaColor;
use mtg_kernel::policy_surface_v5::PolicySurfaceV5;
use mtg_kernel::rl::{
    enable_public_shroud_v1, observe_policy_v5, policy_legal_action_candidates_v5, ObservationV5,
    PolicyLegalActionCandidateV5,
};
use mtg_kernel::state::{GameState, Step, Target, Zone};
use serde_json::{json, Value};

#[path = "face_down_copies.rs"]
mod face_down_copies;

const METAMORPH: &str = "Phyrexian Metamorph";
/// The cards that change places between the two games of a test.
const MANIFESTED: [&str; 2] = ["Suplex", "Baleful Strix"];
const MORPHS: [&str; 2] = ["Exalted Angel", "Bane of the Living"];
/// Who returns Metamorph, and who controls the face-down permanent.
const SEATS: [(PlayerId, PlayerId); 4] = [(P0, P1), (P0, P0), (P1, P0), (P1, P1)];

/// Plays to the main phase of the first player, with a card of the second one face down.
type Build = fn(PlayerId, PlayerId, [&str; 2]) -> (GameState, ObjectId);

// ---- The game before the choice ----------------------------------------------------

/// `holder` starts. The first card is on top of their library and the second one at the bottom,
/// so the two cards the other way round make a game that differs only in the hidden card.
fn new_game(holder: PlayerId, [hidden, other]: [&str; 2]) -> (GameState, ObjectId) {
    let plains = [id("Plains"); 20];
    let mut own = plains;
    own[0] = id(hidden);
    own[19] = id(other);
    let [first, second] = if holder == P0 {
        [own, plains]
    } else {
        [plains, own]
    };
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &first,
        &second,
        |card| CARD_DEFS[usize::from(card)].object_name.into(),
        0x1635,
        holder,
    );
    state.step = Step::Main1;
    enable_public_shroud_v1(&mut state);
    let card = state.players[holder.index()].library[0];
    (state, card)
}

/// Abhorrent Oculus manifests the first card in the upkeep of its controller's opponent.
fn manifested(actor: PlayerId, holder: PlayerId, cards: [&str; 2]) -> (GameState, ObjectId) {
    let (mut state, original) = new_game(holder, cards);
    for _ in 0..6 {
        put(&mut state, holder, "Plains", Zone::Graveyard);
    }
    let oculus = put(&mut state, holder, "Abhorrent Oculus", Zone::Hand);
    pool(&mut state, holder, &[ManaColor::U], 2);
    cast(&mut state, oculus, &[]);
    settle_first(&mut state);
    reach_main(&mut state, actor, original);
    (state, original)
}

/// The first card is drawn and cast face down for its morph.
fn morphed(actor: PlayerId, holder: PlayerId, cards: [&str; 2]) -> (GameState, ObjectId) {
    let (mut state, original) = new_game(holder, cards);
    event::propose_and_commit(&mut state, ProposedEvent::draw(holder));
    pool(&mut state, holder, &[], 3);
    cast(&mut state, original, &[]);
    settle_with(&mut state, |_, decision| match decision {
        Decision::ChooseCastMode { .. } => Action::ChooseCastMode(CastMode::Alternative),
        other => first_answer(other),
    });
    reach_main(&mut state, actor, original);
    (state, original)
}

fn reach_main(state: &mut GameState, actor: PlayerId, original: ObjectId) {
    run_until(
        state,
        |game| {
            game.active_player == actor
                && game.step == Step::Main1
                && zone(game, original) == Zone::Battlefield
        },
        |_, decision| match decision {
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(original)) =>
            {
                Some(Action::ChooseEffectTarget(Target::Object(original)))
            }
            _ => None,
        },
    );
    assert!(state.objects.get(original).v4.face_down_v1.is_some());
}

/// Metamorphosis Fanatic returns `metamorph`. The game stops at the question what to copy.
fn return_metamorph(
    state: &mut GameState,
    actor: PlayerId,
    metamorph: ObjectId,
    original: ObjectId,
) {
    let fanatic = put(state, actor, "Metamorphosis Fanatic", Zone::Hand);
    pool(state, actor, &[ManaColor::B, ManaColor::B], 4);
    cast(state, fanatic, &[]);
    let target = resolve(state);
    assert!(
        matches!(&target, Some(Decision::ChooseTargets { player, .. }) if *player == actor),
        "{target:?}"
    );
    answer(state, Action::ChooseTarget(Target::Object(metamorph)));
    let choice = resolve(state);
    assert!(
        matches!(&choice, Some(Decision::ChooseEffectTargets {
            player, min_targets: 0, max_targets: 1, can_finish: true, legal_targets, ..
        }) if *player == actor && legal_targets.contains(&Target::Object(original))),
        "{choice:?}"
    );
    assert_eq!(zone(state, metamorph), Zone::Graveyard);
}

// ---- Playing on, with a save and a load before every answer ------------------------

/// Gives the same answer to the game and to its saved and loaded copy. Both play on to the
/// next decision, because an answer takes effect only then.
fn answer(state: &mut GameState, action: Action) {
    let mut loaded: GameState =
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(next(&mut loaded), next(state));
    act(&mut loaded, action.clone());
    act(state, action);
    assert_eq!(
        engine::advance_until_decision(&mut loaded),
        engine::advance_until_decision(state)
    );
    assert_eq!(loaded.state_hash(), state.state_hash());
}

fn default_answer(decision: Decision) -> Action {
    match decision {
        Decision::CastSpellOrPass { .. } => Action::Pass,
        Decision::OrderTriggers { pending, .. } => {
            Action::OrderTriggers((0..pending.len()).collect())
        }
        Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
        Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
        other => first_answer(other),
    }
}

/// Resolves the stack up to the next choice, if there is one.
fn resolve(state: &mut GameState) -> Option<Decision> {
    for _ in 0..200 {
        let decision = next(state);
        match decision {
            Decision::CastSpellOrPass { .. }
                if state.stack.is_empty() && state.engine.pending_triggers.is_empty() =>
            {
                return None;
            }
            Decision::CastSpellOrPass { .. } | Decision::OrderTriggers { .. } => {
                answer(state, default_answer(decision));
            }
            choice => return Some(choice),
        }
    }
    panic!("the stack never emptied");
}

/// Plays to the next first main phase of `actor`.
fn play_a_round(state: &mut GameState, actor: PlayerId) {
    let round = state.turn;
    for _ in 0..500 {
        let decision = next(state);
        if state.turn > round && state.active_player == actor && state.step == Step::Main1 {
            return;
        }
        answer(state, default_answer(decision));
    }
    panic!("the next turn never came");
}

// ---- Two games that differ only in the hidden card ---------------------------------

struct AtChoice {
    state: GameState,
    metamorph: ObjectId,
    original: ObjectId,
    /// Each player's cards, for the exports.
    decks: [Vec<u16>; 2],
}

fn at_choice(build: Build, actor: PlayerId, holder: PlayerId, cards: [&str; 2]) -> AtChoice {
    let (mut state, original) = build(actor, holder, cards);
    let metamorph = put(&mut state, actor, METAMORPH, Zone::Graveyard);
    return_metamorph(&mut state, actor, metamorph, original);
    stopped(state, metamorph, original)
}

/// The game at the question what `metamorph`, or another card that copies, becomes.
fn stopped(state: GameState, metamorph: ObjectId, original: ObjectId) -> AtChoice {
    let mut decks = [Vec::new(), Vec::new()];
    for (_, object) in state.objects.iter() {
        decks[object.owner.index()].push(object.card_def);
    }
    for deck in &mut decks {
        deck.sort_unstable();
    }
    AtChoice {
        state,
        metamorph,
        original,
        decks,
    }
}

fn both_games(
    build: Build,
    actor: PlayerId,
    holder: PlayerId,
    [first, second]: [&str; 2],
) -> [AtChoice; 2] {
    [[first, second], [second, first]].map(|cards| at_choice(build, actor, holder, cards))
}

impl AtChoice {
    fn copy_the_original(&mut self) {
        let choice = Action::ChooseEffectTarget(Target::Object(self.original));
        answer(&mut self.state, choice);
        assert_nameless(&self.state, self.metamorph);
        assert_eq!(resolve(&mut self.state), None);
        assert_nameless(&self.state, self.metamorph);
    }

    fn may_look(&self, viewer: PlayerId) -> bool {
        let face_down = self.state.objects.get(self.original).v4.face_down_v1;
        face_down.is_some_and(|face| face.lookers & (1 << viewer.index()) != 0)
    }

    /// What `viewer` sees, without the row that names the original to the player who may look.
    fn seen_by(&self, viewer: PlayerId) -> ObservationV5 {
        let surface = PolicySurfaceV5::new();
        let mut seen = observe_policy_v5(&self.state, &surface, viewer, 0, 0, 0, 1).unwrap();
        let all = seen.known_face_down_cards.len();
        seen.known_face_down_cards
            .retain(|card| card.object.arena_id != self.original.0);
        let named = all - seen.known_face_down_cards.len();
        assert_eq!(named, usize::from(self.may_look(viewer)));
        if named > 0 {
            seen.visible_projection_hash = 0;
        }
        seen
    }

    fn action_rows(&self) -> Vec<PolicyLegalActionCandidateV5> {
        let mut state = self.state.clone();
        let mut surface = PolicySurfaceV5::new();
        let decision = surface.next_decision(&mut state).unwrap();
        policy_legal_action_candidates_v5(&decision, &surface, &state).unwrap()
    }

    /// The exports for `viewer`, or why there are none.
    fn exports(&self, viewer: PlayerId) -> [Result<Vec<u8>, String>; 2] {
        let input = ExportInputV1 {
            state: &self.state,
            journal: self.state.observation_journal.notes(),
            viewer,
            decklists: [&self.decks[0], &self.decks[1]],
            marks: None,
        };
        [export_v2(&input), export_v3(&input)].map(|export| {
            export
                .map(|infoset| infoset.bytes)
                .map_err(|refusal| format!("{refusal:?}"))
        })
    }

    /// The save without the two cards that change places.
    fn save(&self) -> Value {
        let mut save = serde_json::to_value(&self.state).unwrap();
        let owner = self.state.objects.get(self.original).owner;
        let other = *self.state.players[owner.index()].library.last().unwrap();
        for card in [self.original, other] {
            save["objects"]["items"][card.0 as usize] = Value::Null;
        }
        save
    }
}

/// The places where the two saves differ.
fn differences([left, right]: &[AtChoice; 2]) -> Vec<String> {
    let mut places = Vec::new();
    compare(String::new(), &left.save(), &right.save(), &mut places);
    places
}

fn compare(place: String, left: &Value, right: &Value, places: &mut Vec<String>) {
    match (left, right) {
        _ if left == right => {}
        (Value::Object(left), Value::Object(right)) if left.keys().eq(right.keys()) => {
            for (key, value) in left {
                compare(format!("{place}/{key}"), value, &right[key], places);
            }
        }
        (Value::Array(left), Value::Array(right)) if left.len() == right.len() => {
            for (index, (left, right)) in left.iter().zip(right).enumerate() {
                compare(format!("{place}/{index}"), left, right, places);
            }
        }
        _ => places.push(place),
    }
}

/// The save tells no more about the hidden card than before the choice (`known`).
fn assert_same_saves(games: &[AtChoice; 2], known: &[String]) {
    let mut places = differences(games);
    places.retain(|place| !known.contains(place));
    assert!(places.is_empty(), "{places:#?}");
}

/// Nobody sees a difference, except the one card that a player may look at.
fn assert_same_views([left, right]: &[AtChoice; 2]) {
    for viewer in [P0, P1] {
        assert_eq!(left.seen_by(viewer), right.seen_by(viewer));
        if !left.may_look(viewer) {
            assert_eq!(left.exports(viewer), right.exports(viewer));
        }
    }
    assert_eq!(left.action_rows(), right.action_rows());
    assert_eq!(
        left.state.observation_journal.notes(),
        right.state.observation_journal.notes()
    );
}

/// A face-up 2/2 artifact creature without a name, mana cost, color, subtype or ability.
fn assert_nameless(state: &GameState, object: ObjectId) {
    let live = state.objects.get(object);
    let def = &CARD_DEFS[usize::from(live.card_def)];
    assert_eq!(def.name, "Nameless Metamorph Copy");
    assert_eq!(live.zone, Zone::Battlefield);
    assert!(live.v4.face_down_v1.is_none());
    assert!(!live.v4.is_token);
    assert!(engine::effective_names(state, object).is_empty());
    assert_eq!(engine::object_mana_value(state, object), 0);
    assert_eq!(engine::object_color_mask(state, object), 0);
    assert!(live.v4.effective_subtype_ids.is_empty());
    assert_eq!(power_toughness(state, object), (2, 2));
    for card_type in [CardType::Artifact, CardType::Creature] {
        assert!(engine::object_has_type(state, object, card_type));
    }
    for viewer in [P0, P1] {
        let seen = observe_policy_v5(state, &PolicySurfaceV5::new(), viewer, 0, 0, 0, 1).unwrap();
        let row = seen.projection.surface.battlefield[live.controller.index()]
            .iter()
            .find(|row| row.stable.arena_id == object.0)
            .unwrap();
        assert_eq!(row.stable.card_db_id, live.card_def);
        assert!(row.card_name.is_empty());
    }
}

// ---- With the nameless form in the catalog -----------------------------------------

fn the_copy_tells_nothing(build: Build, cards: [&str; 2]) {
    for (actor, holder) in SEATS {
        let mut games = both_games(build, actor, holder, cards);
        let known = differences(&games);
        assert_same_views(&games);

        for game in &mut games {
            game.copy_the_original();
            let live = game.state.objects.get(game.metamorph);
            assert_eq!(live.controller, actor);
            assert_eq!(live.v4.lifelink_keyword_counters, 1);
            assert!(keyword(&game.state, game.metamorph, Keywords::LIFELINK));
            let eternal = game.state.eternal_v1.as_ref().unwrap();
            assert_eq!(eternal.c7a.pending_metamorph_copy, None);
            assert_eq!(eternal.vintage.copies.len(), 1);
            assert_eq!(eternal.vintage.copies[0].card_def, id(METAMORPH));
            let original = game.state.objects.get(game.original);
            assert!(original.v4.face_down_v1.is_some());
        }
        assert_same_saves(&games, &known);
        assert_same_views(&games);

        for game in &mut games {
            play_a_round(&mut game.state, actor);
            assert_nameless(&game.state, game.metamorph);
        }
        assert_same_saves(&games, &known);
        assert_same_views(&games);
    }
}

#[test]
#[cfg(feature = "eternal-anonymous-copy-fixtures")]
fn a_manifested_permanent_gives_a_nameless_copy() {
    the_copy_tells_nothing(manifested, MANIFESTED);
}

#[test]
#[cfg(feature = "eternal-anonymous-copy-fixtures")]
fn a_face_down_morph_gives_a_nameless_copy() {
    the_copy_tells_nothing(morphed, MORPHS);
}

#[test]
#[cfg(feature = "eternal-anonymous-copy-fixtures")]
fn the_copy_stays_nameless_when_the_original_turns_up_or_leaves() {
    for (actor, holder) in SEATS {
        for turns_up in [false, true] {
            let mut game = at_choice(manifested, actor, holder, ["Baleful Strix", "Suplex"]);
            game.copy_the_original();
            let AtChoice {
                mut state,
                metamorph,
                original,
                ..
            } = game;
            if turns_up {
                pool(&mut state, holder, &[ManaColor::U, ManaColor::B], 0);
                if actor != holder {
                    answer(&mut state, Action::Pass);
                }
                answer(&mut state, Action::ActivateAbility(original, 255));
                assert_eq!(engine::effective_name(&state, original), "Baleful Strix");
                assert_nameless(&state, metamorph);
            }
            next(&mut state);
            let player = state.priority_player;
            let swords = put(&mut state, player, "Swords to Plowshares", Zone::Hand);
            pool(&mut state, player, &[ManaColor::W], 0);
            cast(&mut state, swords, &[Target::Object(original)]);
            assert_eq!(resolve(&mut state), None);
            assert_eq!(zone(&state, original), Zone::Exile);
            assert_nameless(&state, metamorph);
            play_a_round(&mut state, actor);
            assert_nameless(&state, metamorph);
        }
    }
}

#[test]
#[cfg(feature = "eternal-anonymous-copy-fixtures")]
fn the_nameless_copy_is_copied_leaves_and_returns() {
    for (actor, holder) in SEATS {
        let mut game = at_choice(manifested, actor, holder, MANIFESTED);
        game.copy_the_original();
        let AtChoice {
            mut state,
            metamorph,
            original,
            ..
        } = game;

        // A second Metamorph is cast and copies the first one.
        let second = put(&mut state, actor, METAMORPH, Zone::Hand);
        pool(&mut state, actor, &[ManaColor::U], 3);
        cast(&mut state, second, &[]);
        let choice = resolve(&mut state);
        assert!(
            matches!(&choice, Some(Decision::ChooseEffectTargets { legal_targets, .. })
                if legal_targets.contains(&Target::Object(metamorph))),
            "{choice:?}"
        );
        answer(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(metamorph)),
        );
        assert_eq!(resolve(&mut state), None);
        assert_nameless(&state, second);

        // The first one dies as the card it is, and the second one stays.
        let disenchant = put(&mut state, actor, "Disenchant", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::W], 1);
        cast(&mut state, disenchant, &[Target::Object(metamorph)]);
        assert_eq!(resolve(&mut state), None);
        assert_eq!(zone(&state, metamorph), Zone::Graveyard);
        assert_eq!(state.objects.get(metamorph).card_def, id(METAMORPH));
        assert_nameless(&state, second);

        // Another Fanatic returns it, and it copies the same permanent again.
        return_metamorph(&mut state, actor, metamorph, original);
        answer(
            &mut state,
            Action::ChooseEffectTarget(Target::Object(original)),
        );
        assert_eq!(resolve(&mut state), None);
        play_a_round(&mut state, actor);
        for copy in [metamorph, second] {
            assert_nameless(&state, copy);
        }
    }
}

// ---- In both catalogs --------------------------------------------------------------

/// The open choice has the form that it had before #1635, so an older save still loads.
#[test]
fn an_older_save_of_the_choice_never_gives_the_hidden_card() {
    for (actor, holder) in SEATS {
        let game = at_choice(manifested, actor, holder, MANIFESTED);
        let save = serde_json::to_value(&game.state).unwrap();
        let purpose = &save["engine"]["pending_effect"]["choice"]["SelectTargets"]["purpose"];
        let choice = &purpose["EternalV1"]["choice"];
        let keys: Vec<_> = choice.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            [
                "bindings",
                "candidates",
                "kind",
                "max",
                "min",
                "ordered",
                "path",
                "player",
                "remaining"
            ]
        );
        let card = json!({
            "object": game.metamorph.0,
            "expected_zone": "Graveyard",
            "expected_zone_change_count": 0,
        });
        assert_eq!(
            choice["kind"],
            json!({"C7aV1": {"FanaticMetamorphCopyV1": {"card": card}}})
        );

        let mut loaded: GameState = serde_json::from_value(save).unwrap();
        answer(
            &mut loaded,
            Action::ChooseEffectTarget(Target::Object(game.original)),
        );
        let copy = loaded.objects.get(game.metamorph);
        assert_ne!(CARD_DEFS[usize::from(copy.card_def)].name, MANIFESTED[0]);
        #[cfg(feature = "eternal-anonymous-copy-fixtures")]
        {
            assert_eq!(resolve(&mut loaded), None);
            assert_nameless(&loaded, game.metamorph);
        }
        #[cfg(not(feature = "eternal-anonymous-copy-fixtures"))]
        assert_stopped(&mut loaded, &game.state, game.metamorph);
    }
}

// ---- Without the nameless form in the catalog --------------------------------------

/// The answer stopped the game in the middle of the trigger. Nothing else has changed since
/// the question (`asked`): Metamorph is still in the graveyard, the trigger is on the stack
/// again, and nothing that follows a resolution has run.
#[cfg(not(feature = "eternal-anonymous-copy-fixtures"))]
fn assert_stopped(state: &mut GameState, asked: &GameState, metamorph: ObjectId) {
    use mtg_kernel::engine::UnsupportedMechanic::AnonymousMetamorphOutsideCatalogV1;
    use mtg_kernel::state::StackItemKind;

    assert_eq!(
        engine::advance_until_decision(state),
        Decision::Halted {
            mechanic: AnonymousMetamorphOutsideCatalogV1,
            source: metamorph,
        }
    );
    let live = state.objects.get(metamorph);
    assert_eq!(CARD_DEFS[usize::from(live.card_def)].name, METAMORPH);
    assert_eq!(live.zone, Zone::Graveyard);
    assert!(matches!(asked.stack.as_slice(), [trigger]
        if trigger.kind == StackItemKind::TriggeredAbility));
    assert_eq!(state.stack, asked.stack);

    let [asked, stopped] = [asked, &*state].map(|game| serde_json::to_value(game).unwrap());
    let mut changed = Vec::new();
    compare(String::new(), &asked, &stopped, &mut changed);
    assert_eq!(changed, ["/engine/halted", "/engine/pending_effect"]);
}

/// The game stops before the entry, as it does for a Metamorph that is cast.
#[test]
#[cfg(not(feature = "eternal-anonymous-copy-fixtures"))]
fn a_catalog_without_the_nameless_form_stops_before_the_entry() {
    for (build, cards) in [
        (manifested as Build, MANIFESTED),
        (morphed as Build, MORPHS),
    ] {
        for (actor, holder) in SEATS {
            let mut games = both_games(build, actor, holder, cards);
            let known = differences(&games);
            assert_same_views(&games);
            for game in &mut games {
                let asked = game.state.clone();
                let copy = Action::ChooseEffectTarget(Target::Object(game.original));
                answer(&mut game.state, copy);
                assert_stopped(&mut game.state, &asked, game.metamorph);
                let eternal = game.state.eternal_v1.as_ref().unwrap();
                assert!(eternal.vintage.copies.is_empty());
                assert_eq!(eternal.c7a.pending_metamorph_copy, None);
                assert_eq!(eternal.c7a.pending_lifelink_entry, None);
            }
            assert_same_saves(&games, &known);

            // Without a copy there is nothing to stop for.
            let mut declined = at_choice(build, actor, holder, cards);
            answer(&mut declined.state, Action::FinishEffectSelection);
            assert_eq!(resolve(&mut declined.state), None);
            assert_eq!(zone(&declined.state, declined.metamorph), Zone::Graveyard);

            // Containment Priest exiles Metamorph instead, whatever it would have copied.
            let (mut state, original) = build(actor, holder, cards);
            put(
                &mut state,
                actor.opponent(),
                "Containment Priest",
                Zone::Battlefield,
            );
            let metamorph = put(&mut state, actor, METAMORPH, Zone::Graveyard);
            return_metamorph(&mut state, actor, metamorph, original);
            answer(
                &mut state,
                Action::ChooseEffectTarget(Target::Object(original)),
            );
            assert_eq!(resolve(&mut state), None);
            assert_eq!(zone(&state, metamorph), Zone::Exile);
        }
    }
}
