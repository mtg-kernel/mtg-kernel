//! What a player reads when a card asks about something optional: Delver of
//! Secrets' reveal, Cleansing Wildfire's search and miracle (#1775), a free
//! play, Liliana's piles and The Irencrag (#1790).

use super::*;
#[cfg(feature = "standard-magezero-fixtures")]
use crate::card_def::CARD_DEFS;
use crate::engine::{self, Action, Decision};
#[cfg(feature = "standard-magezero-fixtures")]
use crate::event::{self, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
#[cfg(feature = "standard-magezero-fixtures")]
use crate::planeswalker_v1::change_loyalty;
use crate::policy_observation_v6::tests::{put, ready_state_for};
use crate::policy_surface_v5::PolicySurfaceV5;
use crate::rl::observe_policy_v6;
use crate::rl_session::FastActorResponseV1;
#[cfg(feature = "standard-magezero-fixtures")]
use crate::standard_cards_v1;
use crate::state::{GameState, Step, Target, Zone};
#[cfg(feature = "standard-magezero-fixtures")]
use serde_json::Value;
#[cfg(feature = "standard-magezero-fixtures")]
use std::collections::BTreeSet;

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];

type Viewer = (&'static str, fn(PlayerSeatV1) -> HumanDecisionProjectorV1);

/// Every way to open a human seat.
const VIEWERS: [Viewer; 3] = [
    ("new", HumanDecisionProjectorV1::new),
    ("new_v4", HumanDecisionProjectorV1::new_v4),
    ("new_pauper_v4", HumanDecisionProjectorV1::new_pauper_v4),
];

/// A card in the human's library that they haven't seen. No question may name
/// it.
const HIDDEN: &str = "Fireblast";

/// A game in which `me` is asked, and both players' views of it.
struct Table {
    session: FastActorSessionV1,
    me: PlayerId,
    mine: HumanDecisionProjectorV1,
    theirs: HumanDecisionProjectorV1,
}

impl Table {
    fn new(state: GameState, me: PlayerId, viewer: Viewer) -> Self {
        Self {
            session: FastActorSessionV1::from_v3_fixture_state(state),
            me,
            mine: viewer.1(me.into()),
            theirs: viewer.1(me.opponent().into()),
        }
    }

    fn state(&self) -> &GameState {
        self.session.game_state()
    }

    fn decision(&self) -> FastActorDecisionV1 {
        match self.session.current_response() {
            FastActorResponseV1::Decision(decision) => decision,
            other => panic!("expected a decision, got {other:?}"),
        }
    }

    /// The current question to `me`. It names no hidden card.
    fn prompt(&mut self) -> HumanDecisionV1 {
        let decision = self.decision();
        let prompt = self
            .mine
            .project_current(&self.session, decision)
            .unwrap_or_else(|error| panic!("no text for this choice: {error:?}"));
        assert!(!serde_json::to_string(&prompt).unwrap().contains(HIDDEN));
        prompt
    }

    /// Checks the question to `me` against `texts`, which come in the order
    /// of the menu. The opponent only learns that it isn't their turn.
    fn asks(&mut self, texts: [&str; 2]) {
        let prompt = self.prompt();
        assert!(prompt.actions.windows(2).all(|w| w[0].label < w[1].label));
        for row in &prompt.actions {
            assert!(!row.label.contains(" [choice "));
            assert!(!row.label.contains(": choice ") && !row.label.contains(": option "));
        }
        let shown: Vec<String> = prompt.actions.iter().map(|a| plain(&a.label)).collect();
        assert_eq!(shown, texts);
        let decision = self.decision();
        assert_eq!(
            self.theirs.project_current(&self.session, decision),
            Err(HumanDecisionErrorV1::NotHumanTurn)
        );
    }

    fn choose(&mut self, matches: impl Fn(&str) -> bool) {
        let prompt = self.prompt();
        let action_index = prompt
            .actions
            .iter()
            .find(|action| matches(&plain(&action.label)))
            .unwrap_or_else(|| panic!("no such choice: {:?}", prompt.actions))
            .action_index;
        let request = HumanActionRequestV1 {
            prompt_seq: prompt.prompt_seq,
            action_index,
        };
        self.mine.submit(&mut self.session, request).unwrap();
    }

    /// The game went on, and `me` can act.
    fn goes_on(&mut self) {
        let prompt = self.prompt();
        assert!(prompt.actions.iter().any(|a| a.label == "Pass priority"));
    }

    fn zone(&self, card: ObjectId) -> Zone {
        self.state().objects.get(card).zone
    }

    /// Whether the opponent's own view of the game names `card` anywhere.
    fn opponent_sees(&self, card: &str) -> bool {
        let surface = PolicySurfaceV5::new();
        let view =
            observe_policy_v6(self.state(), &surface, self.me.opponent(), 0, 0, 0, 1).unwrap();
        serde_json::to_string(&view).unwrap().contains(card)
    }

    /// The names that the opponent's own view of the game gives `card`. Every
    /// reference counts, and most hold only the number of a printed card.
    #[cfg(feature = "standard-magezero-fixtures")]
    fn opponent_calls(&self, card: ObjectId) -> BTreeSet<&'static str> {
        let surface = PolicySurfaceV5::new();
        let view =
            observe_policy_v6(self.state(), &surface, self.me.opponent(), 0, 0, 0, 1).unwrap();
        let mut names = BTreeSet::new();
        let mut rest = vec![serde_json::to_value(&view).unwrap()];
        while let Some(value) = rest.pop() {
            if value["arena_id"] == card.0 {
                if let Some(printed) = value["card_db_id"].as_u64() {
                    names.insert(CARD_DEFS[usize::try_from(printed).unwrap()].name);
                }
            }
            match value {
                Value::Array(values) => rest.extend(values),
                Value::Object(fields) => rest.extend(fields.into_iter().map(|(_, value)| value)),
                _ => {}
            }
        }
        names
    }
}

/// A choice without the numbers that tell cards apart: "Counterspell [c3]" is
/// "Counterspell".
fn plain(label: &str) -> String {
    let mut text = String::new();
    let mut rest = label;
    while let Some((before, after)) = rest.split_once(" [c") {
        text.push_str(before);
        rest = after.split_once(']').unwrap().1;
    }
    text + rest
}

/// `active` is in their first main phase. `me` can cast a spell throughout,
/// and has `library` from the top down.
fn game(active: PlayerId, me: PlayerId, library: &[&str]) -> GameState {
    let mut state = ready_state_for(active);
    put(&mut state, me, "Mountain", Zone::Battlefield);
    put(&mut state, me, "Lightning Bolt", Zone::Hand);
    for card in library {
        put(&mut state, me, card, Zone::Library);
    }
    for _ in 0..3 {
        put(&mut state, me.opponent(), "Island", Zone::Library);
    }
    state
}

/// Plays on until a card asks a player something. A spell that needs a target
/// takes `target`.
fn to_the_question(state: &mut GameState, target: Option<ObjectId>) {
    for _ in 0..64 {
        let action = match engine::advance_until_decision(state) {
            Decision::ChooseEffectBoolean { .. } | Decision::ChooseEffectOption { .. } => return,
            Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(target.unwrap())),
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            other => panic!("unexpected decision: {other:?}"),
        };
        engine::issue_and_step_for_test(state, action).unwrap();
    }
    panic!("no question");
}

/// Runs `check` with every viewer and both answers, in the game as it was
/// played and after saving and loading it at the first question.
fn everywhere(state: &GameState, me: PlayerId, check: impl Fn(Table, bool)) {
    let saved = serde_json::to_vec(state).unwrap();
    let reloaded: GameState = serde_json::from_slice(&saved).unwrap();
    for viewer in VIEWERS {
        for (game, from) in [(state, "played"), (&reloaded, "reloaded")] {
            for yes in [false, true] {
                println!("{me:?}, {}, {from}, answer {yes}", viewer.0);
                check(Table::new(game.clone(), me, viewer), yes);
            }
        }
    }
}

/// Delver of Secrets: "At the beginning of your upkeep, look at the top card
/// of your library. You may reveal that card. If an instant or sorcery card is
/// revealed this way, transform this creature." The question names the card,
/// because its owner is looking at it. The opponent learns it from a reveal.
#[test]
fn issue1775_delver_of_secrets_names_the_card_it_may_reveal() {
    for me in SEATS {
        for (top, transforms) in [("Counterspell", true), ("Forest", false)] {
            let mut state = game(me, me, &[top, HIDDEN]);
            state.step = Step::Untap;
            let delver = put(&mut state, me, "Delver of Secrets", Zone::Battlefield);
            to_the_question(&mut state, None);
            everywhere(&state, me, |mut table, yes| {
                let keep = format!("Do not reveal {top} for Delver of Secrets");
                let reveal = format!("Reveal {top} for Delver of Secrets");
                table.asks([&keep, &reveal]);
                assert!(!table.opponent_sees(top));
                table.choose(|label| label == if yes { &reveal } else { &keep });
                assert_eq!(table.opponent_sees(top), yes);
                let face = table.state().objects.get(delver).v4.face_index;
                assert_eq!(face, u8::from(yes && transforms));
                table.goes_on();
            });
        }
    }
}

/// Cleansing Wildfire: "Destroy target land. Its controller may search their
/// library for a basic land card, put it onto the battlefield tapped, then
/// shuffle. Draw a card." The land's controller is asked, whoever cast it.
#[test]
fn issue1775_cleansing_wildfire_asks_the_lands_controller_about_the_search() {
    const SEARCH: &str = "Search your library for a basic land card for Cleansing Wildfire";
    const DECLINE: &str = "Do not search your library for Cleansing Wildfire";
    for me in SEATS {
        for caster in SEATS {
            let mut state = game(caster, me, &[HIDDEN, "Forest", HIDDEN]);
            let forest = state.players[me.index()].library[1];
            let land = put(&mut state, me, "Swamp", Zone::Battlefield);
            let wildfire = put(&mut state, caster, "Cleansing Wildfire", Zone::Hand);
            let pool = &mut state.players[caster.index()].mana_pool;
            pool[ManaColor::R.pool_index()] = 2;
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(wildfire)).unwrap();
            to_the_question(&mut state, Some(land));
            everywhere(&state, me, |mut table, yes| {
                assert_eq!(table.zone(land), Zone::Graveyard);
                table.asks([DECLINE, SEARCH]);
                if yes {
                    table.choose(|label| label == SEARCH);
                    table.choose(|label| label.contains("Forest"));
                    assert_eq!(table.zone(forest), Zone::Battlefield);
                    assert!(table.state().objects.get(forest).tapped);
                } else {
                    table.choose(|label| label == DECLINE);
                    assert_eq!(table.zone(forest), Zone::Library);
                }
            });
        }
    }
}

/// `me` draws `card` as the first card of their turn, and is asked about its
/// miracle. Returns the game, the card and an untapped Plains. The second
/// Mountain can pay generic mana. A session passes priority for both players in
/// the draw step, so what waits on the stack resolves before the next question.
#[cfg(feature = "eternal-fixtures")]
fn first_draw(me: PlayerId, card: &str) -> (GameState, ObjectId, ObjectId) {
    let mut state = game(me.opponent(), me, &[card, HIDDEN]);
    let drawn = state.players[me.index()].library[0];
    let plains = put(&mut state, me, "Plains", Zone::Battlefield);
    put(&mut state, me, "Mountain", Zone::Battlefield);
    to_the_question(&mut state, None);
    assert_eq!((state.active_player, state.step), (me, Step::Draw));
    (state, drawn, plains)
}

#[cfg(feature = "eternal-fixtures")]
const REVEAL: &str = "Reveal Terminus for its miracle";
#[cfg(feature = "eternal-fixtures")]
const KEEP: &str = "Keep Terminus hidden in your hand";

/// Miracle: "You may reveal this card from your hand as you draw it if it's
/// the first card you've drawn this turn" (702.94a). The opponent learns the
/// card from a reveal. The question about the cost comes next.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1775_a_miracle_asks_whether_to_reveal_the_drawn_card() {
    for me in SEATS {
        let (state, terminus, _) = first_draw(me, "Terminus");
        everywhere(&state, me, |mut table, yes| {
            table.asks([KEEP, REVEAL]);
            assert!(!table.opponent_sees("Terminus"));
            table.choose(|label| label == if yes { REVEAL } else { KEEP });
            assert_eq!(table.opponent_sees("Terminus"), yes);
            assert_eq!(table.zone(terminus), Zone::Hand);
            if yes {
                table.asks(["Do not cast Terminus", "Pay {W} to cast Terminus"]);
            } else {
                table.goes_on();
            }
        });
    }
}

/// The same question comes in a main phase, once a spell has drawn the card.
/// The player has no white mana, so the reveal leads to no second question.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1775_a_spell_that_draws_a_miracle_card_asks_too() {
    for me in SEATS {
        let mut state = game(me, me, &["Terminus", HIDDEN]);
        let terminus = state.players[me.index()].library[0];
        let spell = put(&mut state, me, "Accumulated Knowledge", Zone::Hand);
        state.players[me.index()].mana_pool[ManaColor::U.pool_index()] = 2;
        engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
        to_the_question(&mut state, None);
        everywhere(&state, me, |mut table, yes| {
            table.asks([KEEP, REVEAL]);
            assert!(!table.opponent_sees("Terminus"));
            table.choose(|label| label == if yes { REVEAL } else { KEEP });
            assert_eq!(table.opponent_sees("Terminus"), yes);
            assert_eq!(table.zone(terminus), Zone::Hand);
            assert_eq!(table.zone(spell), Zone::Graveyard);
            table.goes_on();
        });
    }
}

/// The second question comes when the miracle's trigger resolves: "you may cast
/// it by paying [cost] rather than its mana cost" (702.94a). The spell then
/// resolves in the same step.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1775_a_revealed_miracle_asks_for_its_cost() {
    for me in SEATS {
        for (name, cost, resolved) in [
            ("Terminus", "{W}", Zone::Graveyard),
            ("Triumph of Saint Katherine", "{1}{W}", Zone::Battlefield),
        ] {
            let pay = format!("Pay {cost} to cast {name}");
            let decline = format!("Do not cast {name}");
            let (mut state, card, plains) = first_draw(me, name);
            let reveal = Action::ChooseEffectOption(1);
            engine::issue_and_step_for_test(&mut state, reveal).unwrap();
            to_the_question(&mut state, None);
            assert_eq!(state.step, Step::Draw);
            everywhere(&state, me, |mut table, yes| {
                table.asks([&decline, &pay]);
                table.choose(|label| label == if yes { &pay } else { &decline });
                // The game may still ask which card to cast, which can only
                // be this one.
                if yes && table.zone(card) == Zone::Hand {
                    assert_eq!(table.prompt().actions.len(), 1);
                    table.choose(|label| label.contains(name));
                }
                let zone = if yes { resolved } else { Zone::Hand };
                assert_eq!(table.zone(card), zone);
                assert_eq!(table.state().objects.get(plains).tapped, yes);
                table.goes_on();
            });
        }
    }
}

/// Puts `name` onto `player`'s battlefield as a permanent that enters.
#[cfg(feature = "standard-magezero-fixtures")]
fn enter(state: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let card = put(state, player, name, Zone::Hand);
    event::propose_and_commit(state, ProposedEvent::zone_change(card, Zone::Battlefield));
    card
}

/// Plays on until the stack is empty or a card asks a question with two
/// answers. `choose` makes the other choices.
#[cfg(feature = "standard-magezero-fixtures")]
fn settle(state: &mut GameState, mut choose: impl FnMut(&Decision) -> Action) {
    for _ in 0..64 {
        let action = match engine::advance_until_decision(state) {
            Decision::ChooseEffectBoolean { .. } => return,
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => return,
            Decision::CastSpellOrPass { .. } => Action::Pass,
            other => choose(&other),
        };
        engine::issue_and_step_for_test(state, action).unwrap();
    }
    panic!("not settled");
}

#[cfg(feature = "standard-magezero-fixtures")]
fn no_choice(decision: &Decision) -> Action {
    panic!("unexpected decision: {decision:?}")
}

#[cfg(feature = "standard-magezero-fixtures")]
impl Table {
    fn answer_boolean(&mut self, yes: bool, accept: &str, decline: &str) {
        let original = self.decision();
        let actions = self.session.diagnostic_current_action_semantics().unwrap();
        let index = actions
            .iter()
            .position(|a| {
                matches!(
                    a,
                    crate::rl::ActionSemanticV1::ChooseEffectBoolean { value, .. } if *value == yes
                )
            })
            .unwrap();
        let mut direct = self.session.clone();
        direct
            .step(original.episode_id, original.step, index as u32)
            .unwrap();
        self.choose(|label| label == if yes { accept } else { decline });
        assert_eq!(
            self.session.privileged_core_environment_hash(),
            direct.privileged_core_environment_hash()
        );
    }
}

#[cfg(feature = "standard-magezero-fixtures")]
fn named_views(state: &GameState, me: PlayerId, check: impl Fn(Table, bool)) {
    everywhere(state, me, &check);
    #[cfg(feature = "eternal-fixtures")]
    cube_views(state, me, check);
}

#[cfg(feature = "eternal-fixtures")]
fn cube_views(state: &GameState, me: PlayerId, check: impl Fn(Table, bool)) {
    let loaded = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    for game in [state, &loaded] {
        for yes in [false, true] {
            let table = Table {
                session: FastActorSessionV1::from_cube_v1_fixture_state(game.clone()),
                me,
                mine: HumanDecisionProjectorV1::new_v4(me.into()),
                theirs: HumanDecisionProjectorV1::new_v4(me.opponent().into()),
            };
            check(table, yes);
        }
    }
}

/// Zoetic Glyph: "When this Aura is put into a graveyard from the
/// battlefield, discover 3." The player may cast the card, and otherwise puts
/// it into their hand (701.57a). Everyone sees it, because it is exiled face
/// up.
#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn issue1790_discover_asks_whether_to_cast_the_card() {
    const CAST: &str = "Cast Novice Inspector without paying its mana cost";
    const TAKE: &str = "Put Novice Inspector into your hand";
    const CUBE_TAKE: &str = "Add Novice Inspector to your hand";
    for me in SEATS {
        let mut state = game(me, me, &["Mountain", "Novice Inspector", HIDDEN]);
        let inspector = state.players[me.index()].library[1];
        let clue = put(&mut state, me, "Clue Token", Zone::Battlefield);
        let glyph = put(&mut state, me, "Zoetic Glyph", Zone::Hand);
        let pool = &mut state.players[me.index()].mana_pool;
        pool[ManaColor::U.pool_index()] = 1;
        pool[ManaColor::C.pool_index()] = 2;
        engine::issue_and_step_for_test(&mut state, Action::CastSpell(glyph)).unwrap();
        settle(&mut state, |_| Action::ChooseTarget(Target::Object(clue)));
        assert_eq!(state.objects.get(glyph).zone, Zone::Battlefield);
        let leaves = ProposedEvent::zone_change(glyph, Zone::Graveyard);
        event::propose_and_commit(&mut state, leaves);
        settle(&mut state, no_choice);
        named_views(&state, me, |mut table, yes| {
            assert_eq!(table.zone(inspector), Zone::Exile);
            let take = if table.session.is_cube_v1() {
                table.asks([CUBE_TAKE, CAST]);
                CUBE_TAKE
            } else {
                table.asks([CAST, TAKE]);
                TAKE
            };
            assert!(table.opponent_sees("Novice Inspector"));
            table.answer_boolean(yes, CAST, take);
            let zone = if yes { Zone::Stack } else { Zone::Hand };
            assert_eq!(table.zone(inspector), zone);
            table.goes_on();
        });
    }
}

/// `me` hides `name` with `source` (702.75a) and can act in their main phase.
/// The opponent can cast a spell, so they get priority too. Returns the game,
/// the source and the hidden card.
#[cfg(feature = "standard-magezero-fixtures")]
fn hidden_card(me: PlayerId, source: &str, name: &str) -> (GameState, ObjectId, ObjectId) {
    let library = [name, "Island", "Swamp", "Plains", "Mountain", HIDDEN];
    let mut state = game(me, me, &library);
    let card = state.players[me.index()].library[0];
    put(&mut state, me.opponent(), "Mountain", Zone::Battlefield);
    put(&mut state, me.opponent(), "Lightning Bolt", Zone::Hand);
    let source = enter(&mut state, me, source);
    let hide = Action::ChooseEffectTarget(Target::Object(card));
    settle(&mut state, |_| hide.clone());
    assert_eq!(state.objects.get(card).zone, Zone::Exile);
    assert!(state.objects.get(card).v4.face_down_v1.is_some());
    state.objects.get_mut(source).tapped = false;
    (state, source, card)
}

/// `state` asks `me` whether to play the hidden `card`. They may look at it,
/// so the question names it. For the opponent it stays a face-down card, unless
/// it is played.
#[cfg(feature = "standard-magezero-fixtures")]
fn asks_about_the_hidden_card(state: &GameState, me: PlayerId, card: ObjectId, name: &str) {
    let play = format!("Play {name} without paying its mana cost");
    let leave = format!("Leave {name} in exile");
    let played = if name == "Forest" {
        Zone::Battlefield
    } else {
        Zone::Stack
    };
    named_views(state, me, |mut table, yes| {
        let face_down = BTreeSet::from(["Face-down card"]);
        table.asks([&leave, &play]);
        assert!(!table.opponent_sees(name));
        assert_eq!(table.opponent_calls(card), face_down);
        table.answer_boolean(yes, &play, &leave);
        assert_eq!(table.zone(card), if yes { played } else { Zone::Exile });
        if yes {
            assert!(table.opponent_calls(card).contains(name));
        } else {
            assert!(!table.opponent_sees(name));
            assert_eq!(table.opponent_calls(card), face_down);
            let saved = serde_json::to_vec(table.state()).unwrap();
            let loaded = Table::new(serde_json::from_slice(&saved).unwrap(), me, VIEWERS[0]);
            assert!(!loaded.opponent_sees(name));
            assert_eq!(loaded.opponent_calls(card), face_down);
        }
        table.goes_on();
        if !yes {
            table.choose(|label| label == "Pass priority");
            let decision = table.decision();
            let prompt = table
                .theirs
                .project_current(&table.session, decision)
                .unwrap();
            assert!(!serde_json::to_string(&prompt).unwrap().contains(name));
        }
    });
}

/// Collector's Cage: "Then if you control three or more creatures with
/// different powers, you may play the exiled card without paying its mana
/// cost."
#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn issue1790_collectors_cage_names_the_hidden_card_only_to_its_controller() {
    for me in SEATS {
        for name in ["Llanowar Elves", "Forest"] {
            let (mut state, cage, card) = hidden_card(me, "Collector's Cage", name);
            // Their powers are 1, 1 and 4. The counter makes them 2, 1 and 4.
            let inspector = put(&mut state, me, "Novice Inspector", Zone::Battlefield);
            put(&mut state, me, "Monastery Swiftspear", Zone::Battlefield);
            put(&mut state, me, "Nova Hellkite", Zone::Battlefield);
            state.players[me.index()].mana_pool[ManaColor::C.pool_index()] = 1;
            engine::issue_and_step_for_test(&mut state, Action::ActivateAbility(cage, 0)).unwrap();
            let target = Action::ChooseTarget(Target::Object(inspector));
            settle(&mut state, |_| target.clone());
            asks_about_the_hidden_card(&state, me, card, name);
        }
    }
}

/// Shelldock Isle: "You may play the exiled card without paying its mana cost
/// if a library has twenty or fewer cards in it."
#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1790_shelldock_isle_names_the_hidden_card_only_to_its_controller() {
    for me in SEATS {
        for name in ["Llanowar Elves", "Forest"] {
            let (mut state, isle, card) = hidden_card(me, "Shelldock Isle", name);
            state.players[me.index()].mana_pool[ManaColor::U.pool_index()] = 1;
            engine::issue_and_step_for_test(&mut state, Action::ActivateAbility(isle, 0)).unwrap();
            settle(&mut state, no_choice);
            asks_about_the_hidden_card(&state, me, card, name);
        }
    }
}

/// Liliana of the Veil: "Separate all permanents target player controls into
/// two piles. That player sacrifices all permanents in the pile of their
/// choice." The answers list both piles, and a pile can be empty (700.3d).
/// Every permanent has its own number, also the two Forests.
#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn issue1790_liliana_shows_what_is_in_each_pile() {
    check_piles(false);
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1803_cube_piles_identify_duplicates_and_hide_face_down_creatures() {
    check_piles(true);
}

#[cfg(feature = "standard-magezero-fixtures")]
fn check_piles(cube: bool) {
    let last = if cube {
        "Face-down creature"
    } else {
        "Tolarian Terror"
    };
    let all = if cube {
        "Face-down creature, Forest, Forest, Llanowar Elves, Mountain"
    } else {
        "Forest, Forest, Llanowar Elves, Mountain, Tolarian Terror"
    };
    let rest = if cube {
        "Face-down creature, Forest, Mountain"
    } else {
        "Forest, Mountain, Tolarian Terror"
    };
    let text = |which: &str, pile: &str| match pile {
        "" => format!("Sacrifice the {which} pile, which is empty"),
        _ => format!("Sacrifice the {which} pile: {pile}"),
    };
    for me in SEATS {
        for (count, first, second) in [
            (0, "", all),
            (1, "Mountain", "Mountain"),
            (2, "Forest, Llanowar Elves", rest),
            (5, all, ""),
        ] {
            let equal_names = first == second;
            let (first, second) = (text("first", first), text("second", second));
            let (first, second) = if cube {
                (
                    format!("Keep the second pile. {first}"),
                    format!("Keep the first pile. {second}"),
                )
            } else {
                (first, second)
            };
            let them = me.opponent();
            let mut state = game(them, me, &[HIDDEN]);
            let extra: &[&str] = if equal_names {
                &["Mountain"]
            } else {
                &["Llanowar Elves", "Forest", "Tolarian Terror", "Forest"]
            };
            for &name in extra {
                put(&mut state, me, name, Zone::Battlefield);
            }
            // The first pile gets the first `count` of them.
            let mut cards = state.players[me.index()].battlefield.clone();
            cards.rotate_left(1);
            if cube && !equal_names {
                state.objects.get_mut(cards[2]).v4.face_down_v1 = Some(crate::state::FaceDownV1 {
                    disguised: true,
                    lookers: 0,
                    hidden_by: None,
                    hidden_by_source: None,
                });
            }
            let liliana = enter(&mut state, them, "Liliana of the Veil");
            change_loyalty(&mut state, liliana, 3);
            settle(&mut state, no_choice);
            let ultimate = Action::ActivateAbility(liliana, 2);
            engine::issue_and_step_for_test(&mut state, ultimate).unwrap();
            settle(&mut state, |decision| match decision {
                Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(me)),
                Decision::ChooseEffectTargets { legal_targets, .. } => cards[..count]
                    .iter()
                    .map(|&card| Target::Object(card))
                    .find(|card| legal_targets.contains(card))
                    .map_or(Action::FinishEffectSelection, Action::ChooseEffectTarget),
                other => no_choice(other),
            });
            let check = |mut table: Table, yes: bool| {
                let before = serde_json::to_vec(table.state()).unwrap();
                let actions = table.session.diagnostic_current_action_semantics().unwrap();
                let binding = table.session.diagnostic_current_flat_action_binding_v1();
                if cube {
                    // The old Cube order was No, Yes.
                    table.asks([&second, &first]);
                } else {
                    table.asks([&first, &second]);
                }
                let prompt = table.prompt();
                let mut numbers: Vec<&str> = prompt
                    .actions
                    .iter()
                    .flat_map(|action| action.label.split(" [").skip(1))
                    .map(|rest| rest.split_once(']').unwrap().0)
                    .collect();
                numbers.sort_unstable();
                numbers.dedup();
                assert_eq!(numbers.len(), cards.len());
                let shown = serde_json::to_string(&prompt.actions).unwrap();
                if !equal_names {
                    assert!(shown.contains(last));
                }
                if cube {
                    assert!(!shown.contains("Tolarian Terror"));
                }
                assert_eq!(serde_json::to_vec(table.state()).unwrap(), before);
                assert_eq!(
                    table.session.diagnostic_current_action_semantics().unwrap(),
                    actions
                );
                assert_eq!(
                    table.session.diagnostic_current_flat_action_binding_v1(),
                    binding
                );
                table.answer_boolean(yes, &first, &second);
                for (index, &card) in cards.iter().enumerate() {
                    let sacrificed = (index < count) == yes;
                    let zone = if sacrificed {
                        Zone::Graveyard
                    } else {
                        Zone::Battlefield
                    };
                    assert_eq!(table.zone(card), zone);
                }
                // The game went on.
                table.decision();
            };
            if !cube {
                everywhere(&state, me, check);
                continue;
            }
            #[cfg(feature = "eternal-fixtures")]
            cube_views(&state, me, check);
        }
    }
}

/// The Irencrag: "Whenever a legendary creature you control enters, you may
/// have The Irencrag become a legendary Equipment artifact named Everflame,
/// Heroes' Legacy."
#[cfg(feature = "standard-magezero-fixtures")]
#[test]
fn issue1790_the_irencrag_asks_whether_to_become_everflame() {
    const KEEP: &str = "Leave The Irencrag as it is";
    const CHANGE: &str = "Turn The Irencrag into Everflame, Heroes' Legacy";
    for me in SEATS {
        let mut state = game(me, me, &[HIDDEN]);
        let irencrag = enter(&mut state, me, "The Irencrag");
        enter(&mut state, me, "Cecil, Dark Knight");
        settle(&mut state, no_choice);
        named_views(&state, me, |mut table, yes| {
            table.asks([KEEP, CHANGE]);
            table.answer_boolean(yes, CHANGE, KEEP);
            let everflame = standard_cards_v1::is_everflame(table.state(), irencrag);
            assert_eq!(everflame, yes);
            table.goes_on();
        });
    }
}
