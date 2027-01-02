//! Exports taken at a choice while the engine hasn't read its last events yet
//! (#1731). Triggers wait in those events, and so does the choice what the
//! first copy of a game copies. The loaded game must still have both. No
//! player may learn more from such an export than they saw.
use super::copied_permanent::{cast, deal, play_copy, put};
use super::life_payment::in_hand;
use super::*;
use crate::card_def::CARD_DEFS;

const BOTH: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
const ALL: &[(&str, ExportModeV1)] = &EXPORT_MODES;
/// Version 1 keeps placeholders in the events that wait.
const NEWER: &[(&str, ExportModeV1)] = ALL.split_at(1).1;
const FLASH: [(ManaColor, u8); 2] = [(ManaColor::U, 1), (ManaColor::C, 1)];
const TERMINUS: [(ManaColor, u8); 2] = [(ManaColor::W, 2), (ManaColor::C, 4)];
const APPARITION: &str = "Skyclave Apparition";
const SEER: &str = "Thought-Knot Seer";
/// It draws a card when it enters or leaves.
const RELIC: &str = "Cryogen Relic";
const NO_HANDLE: &str = "a live reference names an untracked object";
const LOST: &str = "a trigger that waits reads a permanent that left the viewer's sight";
const NOT_IN_HISTORY: &str = "an unread event is not in the event history";

fn shown(state: &GameState, id: ObjectId) -> &'static str {
    CARD_DEFS[usize::from(state.objects.get(id).card_def)].name
}

/// How many permanents called `name` the player controls.
fn count(state: &GameState, player: PlayerId, name: &str) -> usize {
    let cards = state.players[player.index()].battlefield.iter();
    cards.filter(|&&id| shown(state, id) == name).count()
}

fn left(event: &CommittedEvent) -> bool {
    let battlefield = Zone::Battlefield;
    matches!(event, CommittedEvent::ZoneChange { from, .. } if *from == battlefield)
}

fn entered(event: &CommittedEvent) -> bool {
    let battlefield = Zone::Battlefield;
    matches!(event, CommittedEvent::ZoneChange { to, .. } if *to == battlefield)
}

fn drew(event: &CommittedEvent) -> bool {
    matches!(event, CommittedEvent::Draw { .. })
}

fn went_to_library(event: &CommittedEvent) -> bool {
    matches!(event, CommittedEvent::ZoneChange { to, .. } if *to == Zone::Library)
}

/// Passes, keeps triggers in their order, takes `option`, and aims at the first
/// of `picks` that it can, or else at the last player offered.
fn reply(decision: &Decision, picks: &[ObjectId], option: u16) -> Action {
    let aim = |legal: &[Target]| {
        let mut picks = picks.iter().map(|&id| Target::Object(id));
        let mut players = legal.iter().rev().copied();
        picks
            .find(|pick| legal.contains(pick))
            .or_else(|| players.find(|target| matches!(target, Target::Player(_))))
    };
    match decision {
        Decision::CastSpellOrPass { .. } => Action::Pass,
        Decision::OrderTriggers { pending, .. } => {
            Action::OrderTriggers((0..pending.len()).collect())
        }
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(option),
        Decision::ChooseTargets { legal_targets, .. } => {
            aim(legal_targets).map_or(Action::FinishEffectSelection, Action::ChooseTarget)
        }
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            aim(legal_targets).map_or(Action::FinishEffectSelection, Action::ChooseEffectTarget)
        }
        other => panic!("no answer for {other:?}"),
    }
}

/// Replies until a player has priority and `done` holds.
fn play_to(
    state: &mut GameState,
    picks: &[ObjectId],
    option: u16,
    done: impl Fn(&GameState) -> bool,
) {
    for _ in 0..60 {
        let decision = advance_until_decision(state);
        if matches!(decision, Decision::CastSpellOrPass { .. }) && done(state) {
            return;
        }
        act(state, reply(&decision, picks, option)).unwrap();
    }
    panic!("the game never got there");
}

fn finish(state: &mut GameState, picks: &[ObjectId], option: u16) {
    play_to(state, picks, option, |state| state.stack.is_empty());
}

/// Replies until a player has to choose something while an event that `waits`
/// accepts is unread.
fn to_question(state: &mut GameState, picks: &[ObjectId], waits: fn(&CommittedEvent) -> bool) {
    for _ in 0..60 {
        let decision = advance_until_decision(state);
        let priority = matches!(decision, Decision::CastSpellOrPass { .. });
        if !priority && state.engine.event_log.iter().any(waits) {
            return;
        }
        act(state, reply(&decision, picks, 0)).unwrap();
    }
    panic!("no such question came");
}

/// `me` casts `spell` and replies until that question.
fn cast_to_question(
    state: &mut GameState,
    me: PlayerId,
    spell: &str,
    mana: &[(ManaColor, u8)],
    picks: &[ObjectId],
    waits: fn(&CommittedEvent) -> bool,
) {
    let spell = in_hand(state, me, spell);
    float(state, me, mana);
    act(state, Action::CastSpell(spell)).unwrap();
    to_question(state, picks, waits);
}

/// The game of `viewer`'s export.
fn load(export: ExportModeV1, input: &ExportInputV1<'_>, at: &str) -> GameState {
    let out = export(input).unwrap_or_else(|error| panic!("{at}: {error:?}"));
    let payload = PayloadV1::new(&out, &import_template(), input.viewer, 0);
    let payload = payload.expect("fresh surface");
    let loaded = payload
        .import()
        .unwrap_or_else(|error| panic!("{at}: {error}"));
    loaded.game_state().clone()
}

/// `state` after it was saved and loaded, and every newer export of it for
/// `viewers` as a loaded game.
fn loaded_games(
    state: &GameState,
    lists: &[Vec<u16>; 2],
    viewers: &[PlayerId],
    label: &str,
) -> Vec<(String, GameState)> {
    let saved = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    let mut games = vec![(format!("{label}, saved"), saved)];
    for &(mode, export) in NEWER {
        for &viewer in viewers {
            let at = format!("{label}, {mode}, {viewer:?}");
            let game = load(export, &token_input(state, viewer, lists), &at);
            games.push((at, game));
        }
    }
    games
}

/// The newer exports for `viewers`, renumbered ones too, play on like the game.
fn check_newer(
    state: &GameState,
    lists: &[Vec<u16>; 2],
    viewers: &[PlayerId],
    label: &str,
    next: Next,
) {
    check_exports(state, lists, label, next, |mode, viewer| {
        mode != "v1" && viewers.contains(&viewer)
    });
}

/// Each newer export for `viewer` refuses with this code and detail.
fn check_refused(
    state: &GameState,
    lists: &[Vec<u16>; 2],
    viewer: PlayerId,
    (code, detail): (RefusalCodeV1, &str),
    label: &str,
) {
    for &(mode, export) in NEWER {
        let at = format!("{label}, {mode}, {viewer:?}");
        assert_export_refused(
            export(&token_input(state, viewer, lists)),
            code,
            detail,
            &at,
        );
    }
}

/// `me` has put Thraben Inspector onto the battlefield with Flash and can pay
/// for it. The opponent has `other` in play. Returns that card too.
fn flash_question(me: PlayerId, other: &str) -> (GameState, [Vec<u16>; 2], ObjectId) {
    let (mut state, lists) = deal(me, &["Flash", "Thraben Inspector"], &[other]);
    let other = in_hand(&state, me.opponent(), other);
    put(&mut state, other, Zone::Battlefield);
    finish(&mut state, &[], 0);
    let inspector = in_hand(&state, me, "Thraben Inspector");
    cast_to_question(&mut state, me, "Flash", &FLASH, &[inspector], entered);
    float(&mut state, me, &[(ManaColor::W, 1)]);
    (state, lists, other)
}

#[test]
fn issue1731_flash_hides_the_other_cards_at_its_payment_choice() {
    for me in BOTH {
        super::copied_permanent::check_hidden_land_swap(
            me,
            &["Flash", "Thraben Inspector"],
            &[],
            |state| {
                let inspector = in_hand(state, me, "Thraben Inspector");
                cast_to_question(state, me, "Flash", &FLASH, &[inspector], entered);
                float(state, me, &[(ManaColor::W, 1)]);
                let choice = advance_until_decision(state);
                assert!(
                    matches!(choice,
                        Decision::ChooseEffectOption { player, option_count: 2, .. } if player == me
                    ),
                    "{choice:?}"
                );
                assert!(state.engine.event_log.iter().any(entered));
            },
        );
    }
}

#[test]
fn issue1731_flash_keeps_the_trigger_of_its_creature() {
    for me in BOTH {
        let (state, lists, _) = flash_question(me, "Llanowar Elves");
        for (option, stays) in [(0, 1), (1, 0)] {
            let label = format!("Flash, option {option}, {me:?}");
            let mut played = state.clone();
            finish(&mut played, &[], option);
            assert_eq!(count(&played, me, "Clue Token"), 1, "{label}");
            assert_eq!(count(&played, me, "Thraben Inspector"), stays, "{label}");
            for (at, mut game) in loaded_games(&state, &lists, &BOTH, &label) {
                finish(&mut game, &[], option);
                assert_eq!(public_outcome(&game), public_outcome(&played), "{at}");
            }
        }
        let label = format!("Flash, {me:?}");
        check_newer(&state, &lists, &BOTH, &label, Next::Through(None));
    }
}

/// `me` casts Erode on the opponent's Skyclave Apparition, which has exiled
/// their Llanowar Elves, or on their own copy of it, which has exiled the
/// Apparition. With `dress_down` creatures have no abilities by then.
fn erode_question(me: PlayerId, copied: bool, dress_down: bool) -> (GameState, [Vec<u16>; 2]) {
    let elves = "Llanowar Elves";
    let [metamorph, dress] = ["Phyrexian Metamorph", "Dress Down"];
    let mine = ["Erode", if copied { metamorph } else { elves }, dress];
    let (mut state, lists) = deal(me, &mine, &[APPARITION, "Lightning Bolt"]);
    let apparition = in_hand(&state, me.opponent(), APPARITION);
    let doomed = if copied {
        put(&mut state, apparition, Zone::Battlefield);
        finish(&mut state, &[], 0);
        let copy = in_hand(&state, me, metamorph);
        play_copy(&mut state, me, copy, apparition);
        assert_eq!(state.objects.get(apparition).zone, Zone::Exile);
        copy
    } else {
        let elves = in_hand(&state, me, elves);
        put(&mut state, elves, Zone::Battlefield);
        put(&mut state, apparition, Zone::Battlefield);
        finish(&mut state, &[elves], 0);
        assert_eq!(state.objects.get(elves).zone, Zone::Exile);
        apparition
    };
    if dress_down {
        let dress = in_hand(&state, me, dress);
        put(&mut state, dress, Zone::Battlefield);
        finish(&mut state, &[], 0);
    }
    let white = [(ManaColor::W, 1)];
    cast_to_question(&mut state, me, "Erode", &white, &[doomed], left);
    assert_eq!(state.objects.get(doomed).zone, Zone::Graveyard);
    (state, lists)
}

/// The owner of the exiled card gets `tokens` Illusions, in the game and in
/// every loaded game, whether a land is searched for or not.
fn check_erode(copied: bool, dress_down: bool, tokens: usize) {
    for me in BOTH {
        let (state, lists) = erode_question(me, copied, dress_down);
        let owner = if copied { me.opponent() } else { me };
        let label = format!("Erode, copied {copied}, Dress Down {dress_down}, {me:?}");
        let mut played = state.clone();
        finish(&mut played, &[], 0);
        assert_eq!(count(&played, owner, "Illusion Token"), tokens, "{label}");
        for (at, mut game) in loaded_games(&state, &lists, &BOTH, &label) {
            finish(&mut game, &[], 0);
            assert_eq!(public_outcome(&game), public_outcome(&played), "{at}");
        }
        check_newer(&state, &lists, &BOTH, &label, Next::Through(None));
    }
}

#[test]
fn issue1731_erode_keeps_the_trigger_of_what_it_destroys() {
    check_erode(false, false, 1);
}

/// The event that says so stands before the one in which the Apparition dies.
#[test]
fn issue1731_a_creature_that_lost_its_abilities_does_not_trigger() {
    let (state, _) = erode_question(PlayerId::P0, false, true);
    let mut unread = state.engine.event_log.iter();
    assert!(unread.any(|event| matches!(
        event,
        CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange { .. }
    )));
    check_erode(false, true, 0);
}

/// A destroyed copy triggers as the card that it copied.
#[test]
fn issue1731_erode_keeps_the_trigger_of_a_destroyed_copy() {
    check_erode(true, false, 1);
}

/// Escape Phlage, then put an Image of it and a second Ragavan into play
/// together. The two legends are chosen separately but leave together.
#[test]
fn issue1731_the_image_keeps_both_entry_triggers_behind_two_legend_choices() {
    use super::copied_permanent::{with_loaded_games, THREE};
    const PHLAGE: &str = "Phlage, Titan of Fire's Fury";
    const IMAGE: &str = "Phantasmal Image";
    const RAGAVAN: &str = "Ragavan, Nimble Pilferer";
    const SHOW: &str = "Show and Tell";

    // The original and the copy both aim at the opponent. For the original
    // this also chooses the five cards exiled for escape.
    fn resolve_phlage(game: &mut GameState, opponent: PlayerId) {
        for _ in 0..40 {
            let decision = advance_until_decision(game);
            let action = match &decision {
                Decision::CastSpellOrPass { .. } if game.stack.is_empty() => return,
                Decision::ChooseCostTargets { candidates, .. } => {
                    Action::ChooseCostTarget(candidates[0])
                }
                Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(opponent)),
                _ => reply(&decision, &[], 0),
            };
            act(game, action).unwrap();
        }
        panic!("Phlage never resolved");
    }

    for me in BOTH {
        let opponent = me.opponent();
        let mine = [
            PHLAGE, IMAGE, SHOW, "Forest", "Island", "Plains", "Swamp", "Mountain",
        ];
        let (mut state, lists) = deal(me, &mine, &[RAGAVAN, RAGAVAN]);
        for _ in 0..3 {
            propose_and_commit(&mut state, ProposedEvent::draw(me));
        }
        let phlage = in_hand(&state, me, PHLAGE);
        let image = in_hand(&state, me, IMAGE);
        let first = in_hand(&state, opponent, RAGAVAN);
        put(&mut state, first, Zone::Battlefield);
        let second = in_hand(&state, opponent, RAGAVAN);
        for name in [PHLAGE, "Forest", "Island", "Plains", "Swamp", "Mountain"] {
            let cost = in_hand(&state, me, name);
            put(&mut state, cost, Zone::Graveyard);
        }
        finish(&mut state, &[], 0);
        float(&mut state, me, &[(ManaColor::R, 2), (ManaColor::W, 2)]);
        act(&mut state, Action::CastSpell(phlage)).unwrap();
        resolve_phlage(&mut state, opponent);
        assert_eq!(state.objects.get(phlage).zone, Zone::Battlefield);
        assert_eq!(state.players[me.index()].life, 23);

        cast_to_question(&mut state, me, SHOW, &THREE, &[image, second], entered);
        let (is_image, candidates) =
            crate::eternal_cube_c8b_v1::entry_copy_choice_v1(&state).unwrap();
        assert!(is_image);
        assert!(state
            .engine
            .event_log
            .iter()
            .any(|event| crate::trigger::battlefield_entry_object(event) == Some(image)));
        let option = candidates.iter().position(|&id| id == phlage).unwrap() + 1;
        act(&mut state, Action::ChooseEffectOption(option as u16)).unwrap();
        let choice = advance_until_decision(&mut state);
        assert!(
            matches!(choice, Decision::ChooseLegendPermanent { player, .. } if player == me),
            "{choice:?}"
        );
        let pending = state.pending_legend_rule_v1.as_ref().unwrap();
        assert_eq!(pending.waiting_triggers().len(), 2);
        assert!(!state.engine.event_log.iter().any(entered));
        act(&mut state, Action::ChooseLegendPermanent(phlage)).unwrap();
        let choice = advance_until_decision(&mut state);
        assert!(
            matches!(choice, Decision::ChooseLegendPermanent { player, .. } if player == opponent),
            "{choice:?}"
        );

        let label = format!("second legend choice, {me:?}");
        let ids = [phlage, image, first, second];
        for (at, mut game, [original, copy, keep, lose]) in
            with_loaded_games(&state, &lists, &label, ids)
        {
            // The first answer hasn't moved the Image. Its entry is already
            // captured, so neither an unread entry nor a departure is pending.
            assert_eq!(game.objects.get(copy).zone, Zone::Battlefield, "{at}");
            assert_eq!(shown(&game, copy), PHLAGE, "{at}");
            assert!(
                !game.engine.event_log.iter().any(|e| entered(e) || left(e)),
                "{at}"
            );
            let pending = game.pending_legend_rule_v1.as_ref().unwrap();
            let waiting = pending.waiting_triggers();
            assert_eq!(waiting.len(), 2, "{at}");
            assert!(waiting.iter().all(|trigger| trigger.source == copy), "{at}");
            let choice = advance_until_decision(&mut game);
            assert!(
                matches!(&choice, Decision::ChooseLegendPermanent { player, candidates }
                if *player == opponent && candidates.contains(&keep) && candidates.contains(&lose)),
                "{at}: {choice:?}"
            );
            act(&mut game, Action::ChooseLegendPermanent(keep)).unwrap();
            resolve_phlage(&mut game, opponent);
            assert_eq!(game.objects.get(original).zone, Zone::Battlefield, "{at}");
            assert_eq!(game.objects.get(keep).zone, Zone::Battlefield, "{at}");
            assert_eq!(game.objects.get(copy).zone, Zone::Graveyard, "{at}");
            assert_eq!(game.objects.get(lose).zone, Zone::Graveyard, "{at}");
            assert_eq!(game.players[me.index()].life, 26, "{at}");
            assert_eq!(game.players[opponent.index()].life, 14, "{at}");
        }
    }
}

/// `own` has entered as the first copy of the game, and `me` has to choose what
/// it copies. The first choice is `donor`, their own card in `from`. From the
/// hand, `donor` is a creature that the opponent puts in with it by Show and
/// Tell, and the first choice is the first of `others` (614.12a). Their
/// `others` were in play before.
fn first_copy_question(
    me: PlayerId,
    own: &str,
    donor: &str,
    from: Zone,
    others: &[&str],
) -> (GameState, [Vec<u16>; 2]) {
    let show = "Show and Tell";
    let together = from == Zone::Hand;
    let mut hands = [[&[own, show][..], others].concat(), vec!["Lightning Bolt"]];
    hands[usize::from(together)].push(donor);
    let (mut state, lists) = deal(me, &hands[0], &hands[1]);
    let holder = if together { me.opponent() } else { me };
    let donor = in_hand(&state, holder, donor);
    if !together {
        put(&mut state, donor, from);
    }
    for name in others {
        let other = in_hand(&state, me, name);
        put(&mut state, other, Zone::Battlefield);
    }
    finish(&mut state, &[], 0);
    let copy = in_hand(&state, me, own);
    if own == "Echoing Deeps" {
        act(&mut state, Action::PlayLand(copy)).unwrap();
        to_question(&mut state, &[], entered);
        return (state, lists);
    }
    let four = [(ManaColor::U, 1), (ManaColor::B, 1), (ManaColor::C, 2)];
    let three = [(ManaColor::U, 1), (ManaColor::C, 2)];
    let (spell, mana) = match own {
        _ if together => (show, &three[..]),
        "Phantasmal Image" => (own, &FLASH[..]),
        _ => (own, &four[..]),
    };
    cast_to_question(&mut state, me, spell, mana, &[copy, donor], entered);
    (state, lists)
}

/// The engine finds that choice in its unread events, and also what `triggers`
/// on the entry.
fn check_first_copy(own: &str, donor: &str, from: Zone, others: &[&str], triggers: &[&str]) {
    let on_stack = |mut game: GameState| {
        let choice = advance_until_decision(&mut game);
        assert!(matches!(choice, Decision::ChooseEffectOption { .. }));
        act(&mut game, Action::ChooseEffectOption(1)).unwrap();
        play_to(&mut game, &[], 1, |_| true);
        let stack = game.stack.iter();
        let mut names: Vec<&str> = stack.map(|row| shown(&game, row.source)).collect();
        names.sort_unstable();
        names
    };
    for me in BOTH {
        let (state, lists) = first_copy_question(me, own, donor, from, others);
        let label = format!("{own} waits for its choice, {me:?}");
        assert_eq!(on_stack(state.clone()), triggers, "{label}");
        for (at, game) in loaded_games(&state, &lists, &BOTH, &label) {
            assert_eq!(on_stack(game), triggers, "{at}");
        }
        check_newer(&state, &lists, &BOTH, &label, Next::Turns(1));
    }
}

#[test]
fn issue1731_a_first_phantasmal_image_still_chooses_and_triggers() {
    let strix = "Baleful Strix";
    check_first_copy("Phantasmal Image", strix, Zone::Battlefield, &[], &[strix]);
}

/// The other trigger exiles the card that was copied.
#[test]
fn issue1731_a_first_superior_spider_man_still_chooses_and_triggers() {
    let [man, strix] = ["Superior Spider-Man", "Baleful Strix"];
    check_first_copy(man, strix, Zone::Graveyard, &[], &[strix, strix]);
}

#[test]
fn issue1731_a_first_echoing_deeps_still_chooses_and_triggers() {
    let fountain = "Radiant Fountain";
    check_first_copy("Echoing Deeps", fountain, Zone::Graveyard, &[], &[fountain]);
}

#[test]
fn issue1731_a_creature_in_play_still_triggers_on_a_first_copy() {
    let [image, strix, guide] = ["Phantasmal Image", "Baleful Strix", "Guide of Souls"];
    check_first_copy(image, strix, Zone::Battlefield, &[guide], &[strix, guide]);
}

#[test]
fn issue1731_a_creature_that_enters_with_a_first_copy_still_triggers() {
    let [image, inspector, strix] = ["Phantasmal Image", "Thraben Inspector", "Baleful Strix"];
    check_first_copy(image, inspector, Zone::Hand, &[strix], &[strix, inspector]);
}

/// Five cards that ask while they handle hidden cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asks {
    Brainstorm,
    Jace,
    Balance,
    TimeSpiral,
    /// With Wan Shi Tong, All-Knowing, who triggers on the shuffled cards.
    TimeSpiralWatched,
    Iceberg,
}

impl Asks {
    /// What `me` and the opponent hold besides cards that the other player
    /// never sees.
    fn known(self) -> [&'static [&'static str]; 2] {
        match self {
            Asks::Brainstorm => [&["Brainstorm"], &["Orcish Bowmasters"]],
            Asks::Jace => [&["Jace, the Mind Sculptor"], &["Orcish Bowmasters"]],
            Asks::Balance => [
                &["Balance", "Forest"],
                &["Llanowar Elves", "Thraben Inspector", "Mox Emerald"],
            ],
            Asks::TimeSpiral => [&["Time Spiral", "Forest"], &["Lotus Petal"]],
            Asks::TimeSpiralWatched => [
                &["Time Spiral", "Forest", "Wan Shi Tong, All-Knowing"],
                &["Lotus Petal"],
            ],
            Asks::Iceberg => [&["Aang's Iceberg"], &["Lotus Petal"]],
        }
    }

    /// The game at the card's question. Each player holds Swamps besides the
    /// known cards, and as many Plains are on top of their library. For
    /// `swapped` it is the other way round.
    fn question(self, me: PlayerId, swapped: Option<PlayerId>) -> (GameState, [Vec<u16>; 2]) {
        let known = self.known();
        let cards = |index: usize, player: PlayerId| {
            let mut hidden = ["Swamp", "Plains"];
            if swapped == Some(player) {
                hidden.reverse();
            }
            let free = 5 - known[index].len();
            let hidden = hidden.map(|name| vec![name; free]).concat();
            [known[index], &hidden[..]].concat()
        };
        let [mine, theirs] = [cards(0, me), cards(1, me.opponent())];
        let (mut state, lists) = deal(me, &mine, &theirs);
        for &name in known[1] {
            let card = in_hand(&state, me.opponent(), name);
            put(&mut state, card, Zone::Battlefield);
        }
        finish(&mut state, &[], 0);
        let game = &mut state;
        let two_blue = [(ManaColor::U, 2), (ManaColor::C, 2)];
        match self {
            Asks::Brainstorm => {
                cast_to_question(game, me, "Brainstorm", &[(ManaColor::U, 1)], &[], drew);
            }
            Asks::Jace => {
                let jace = in_hand(game, me, "Jace, the Mind Sculptor");
                cast(game, me, jace, &two_blue, &[]);
                act(game, Action::ActivateAbility(jace, 1)).unwrap();
                to_question(game, &[], drew);
            }
            Asks::Balance => {
                let forest = in_hand(game, me, "Forest");
                put(game, forest, Zone::Battlefield);
                let mana = [(ManaColor::W, 1), (ManaColor::C, 1)];
                cast_to_question(game, me, "Balance", &mana, &[], left);
                assert_eq!(game.objects.get(forest).zone, Zone::Graveyard);
            }
            Asks::TimeSpiral | Asks::TimeSpiralWatched => {
                let petal = game.players[me.opponent().index()].battlefield[0];
                for &name in &known[0][1..] {
                    let card = in_hand(game, me, name);
                    put(game, card, Zone::Battlefield);
                    if name == "Forest" {
                        game.objects.get_mut(card).tapped = true;
                    }
                }
                finish(game, &[petal], 0);
                let mana = [(ManaColor::U, 2), (ManaColor::C, 4)];
                cast_to_question(game, me, "Time Spiral", &mana, &[], went_to_library);
            }
            Asks::Iceberg => {
                let petal = game.players[me.opponent().index()].battlefield[0];
                let iceberg = in_hand(game, me, "Aang's Iceberg");
                let mana = [(ManaColor::W, 1), (ManaColor::C, 2)];
                cast(game, me, iceberg, &mana, &[petal]);
                assert_eq!(game.objects.get(petal).zone, Zone::Exile);
                float(game, me, &[(ManaColor::C, 3)]);
                act(game, Action::ActivateAbility(iceberg, 0)).unwrap();
                to_question(game, &[], left);
            }
        }
        (state, lists)
    }
}

/// Two games that differ only in cards which `viewer` never saw give the same
/// bytes, or the same refusal. What is published plays on like the game, and
/// that includes every export for the player who chooses. Returns whether the
/// opponent's exports are published as well.
fn check_hidden(asks: Asks, me: PlayerId) -> bool {
    let (state, lists) = asks.question(me, None);
    let mut published = Vec::new();
    for viewer in BOTH {
        let (other, _) = asks.question(me, Some(viewer.opponent()));
        let mut open = true;
        for &(mode, export) in NEWER {
            let told = |game: &GameState| {
                let out = export(&token_input(game, viewer, &lists));
                out.map(|out| out.bytes)
                    .map_err(|error| format!("{error:?}"))
            };
            let [first, second] = [told(&state), told(&other)];
            let at = format!("{asks:?}, {me:?} chooses, {mode}, {viewer:?}");
            assert!(first == second, "{at} can tell the two games apart");
            assert!(viewer != me || first.is_ok(), "{at}: {:?}", first.err());
            open &= first.is_ok();
        }
        if open {
            published.push(viewer);
        }
    }
    let label = format!("{asks:?}, {me:?} chooses");
    check_newer(&state, &lists, &published, &label, Next::Through(None));
    published.len() == 2
}

/// The choice names cards in the drawer's hand, so the opponent gets no export,
/// with or without waiting events.
#[test]
fn issue1731_brainstorm_and_jace_show_the_opponent_nothing() {
    for asks in [Asks::Brainstorm, Asks::Jace] {
        for me in BOTH {
            assert!(!check_hidden(asks, me), "{asks:?}, {me:?}");
            let (state, lists) = asks.question(me, None);
            let refusal = (RefusalCodeV1::R1, NO_HANDLE);
            check_refused(&state, &lists, me.opponent(), refusal, "a hidden hand");
        }
    }
}

#[test]
fn issue1731_balance_shows_neither_player_a_hidden_card() {
    for me in BOTH {
        check_hidden(Asks::Balance, me);
    }
}

#[test]
fn issue1731_aangs_iceberg_shows_neither_player_a_hidden_card() {
    for me in BOTH {
        check_hidden(Asks::Iceberg, me);
    }
}

/// The shuffled cards keep placeholders, and nothing is refused for them.
#[test]
fn issue1731_time_spiral_shows_neither_player_a_hidden_card() {
    for asks in [Asks::TimeSpiral, Asks::TimeSpiralWatched] {
        for me in BOTH {
            assert!(check_hidden(asks, me), "{asks:?}, {me:?}");
        }
    }
}

/// `me` has cast Terminus, and the opponent orders their creatures. All of
/// `mine` are already on the bottom of the library of `me`.
fn terminus_question(
    me: PlayerId,
    mine: &[&str],
    dress_down: bool,
) -> (GameState, [Vec<u16>; 2], Vec<ObjectId>) {
    let dress = "Dress Down";
    let theirs = ["Baleful Strix", "Thraben Inspector"];
    // Drawing Terminus first would offer miracle during the opening deal.
    let hand = [&[dress, "Terminus"][..], mine].concat();
    let (mut state, lists) = deal(me, &hand, &theirs);
    let mut moved = Vec::new();
    for (player, names) in [(me.opponent(), &theirs[..]), (me, mine)] {
        for name in names {
            let card = in_hand(&state, player, name);
            put(&mut state, card, Zone::Battlefield);
            finish(&mut state, &[], 0);
            moved.push(card);
        }
    }
    let moved = moved.split_off(theirs.len());
    if dress_down {
        let dress = in_hand(&state, me, dress);
        put(&mut state, dress, Zone::Battlefield);
        finish(&mut state, &[], 0);
    }
    cast_to_question(&mut state, me, "Terminus", &TERMINUS, &moved, left);
    for &card in &moved {
        assert_eq!(state.objects.get(card).zone, Zone::Library);
    }
    (state, lists, moved)
}

/// Both players saw where Terminus put Thought-Knot Seer. The opponent draws a
/// card for it.
#[test]
fn issue1731_terminus_keeps_the_trigger_of_what_it_put_away() {
    for me in BOTH {
        for (mine, dress_down, draws) in [
            ([SEER, "Llanowar Elves"], false, 1),
            ([SEER, "Llanowar Elves"], true, 0),
            (["Llanowar Elves", "Guide of Souls"], false, 0),
        ] {
            let (state, lists, _) = terminus_question(me, &mine, dress_down);
            let label = format!("Terminus on {mine:?}, Dress Down {dress_down}, {me:?}");
            let template = import_template();
            let drawn = |game: &GameState, at: &str| {
                let hand = |game: &GameState| game.players[me.opponent().index()].hand.len();
                let held = hand(game);
                let mut session = FastActorSessionV1::import_infoset_with_surface_v1(
                    &template,
                    game.clone(),
                    0,
                    None,
                );
                play(&mut session, Next::Through(None), at);
                hand(session.game_state()) - held
            };
            assert_eq!(drawn(&state, &label), draws, "{label}");
            for (at, game) in loaded_games(&state, &lists, &BOTH, &label) {
                assert_eq!(drawn(&game, &at), draws, "{at}");
            }
            check_newer(&state, &lists, &BOTH, &label, Next::Through(None));
        }
    }
}

/// Two equal Seers left together, and an export must not say which of them an
/// earlier event means. Without the events that took their abilities away, both
/// would trigger in the loaded game. So there is no export.
#[test]
fn issue1731_equal_cards_that_left_together_are_refused_if_it_matters() {
    for me in BOTH {
        let (state, lists, _) = terminus_question(me, &[SEER, SEER], true);
        for viewer in BOTH {
            let refusal = (RefusalCodeV1::R1, LOST);
            check_refused(&state, &lists, viewer, refusal, "two Seers");
        }
        let elves = "Llanowar Elves";
        let (state, lists, _) = terminus_question(me, &[elves, elves], true);
        check_newer(&state, &lists, &BOTH, "two Elves", Next::Through(None));
    }
}

/// A permanent goes to the opponent's hand while Flash asks. Its owner still
/// knows it. The other player can't follow it there, so they get no export if
/// its trigger waits. No card in the pool does this without naming the
/// permanent, so the test moves it.
#[test]
fn issue1731_a_lost_permanent_is_refused_only_if_a_trigger_reads_it() {
    for me in BOTH {
        for other in [RELIC, "Llanowar Elves"] {
            let (mut state, lists, card) = flash_question(me, other);
            put(&mut state, card, Zone::Hand);
            let label = format!("{other} in the hand, {me:?}");
            if other == RELIC {
                let refusal = (RefusalCodeV1::R1, LOST);
                check_refused(&state, &lists, me, refusal, &label);
                let owner = [me.opponent()];
                check_newer(&state, &lists, &owner, &label, Next::Through(None));
            } else {
                check_newer(&state, &lists, &BOTH, &label, Next::Through(None));
            }
        }
    }
}

/// The history can hold records that the engine never reads. They don't disturb
/// the export. An event that only waits, and that the history lacks, does.
#[test]
fn issue1731_the_waiting_events_come_from_the_history() {
    for me in BOTH {
        let (state, lists, other) = flash_question(me, "Llanowar Elves");
        let mut longer = state.clone();
        let extra = CommittedEvent::Tap { object: other };
        assert!(longer.engine.event_history.push(extra).is_ok());
        check_newer(&longer, &lists, &BOTH, "a record", Next::Through(None));

        let mut altered = state;
        let mut unread = altered.engine.event_log.iter_mut().rev();
        let changed = unread.any(|event| match event {
            CommittedEvent::ZoneChange {
                controller_before, ..
            } => {
                *controller_before = controller_before.opponent();
                true
            }
            _ => false,
        });
        assert!(changed);
        for viewer in BOTH {
            let refusal = (RefusalCodeV1::R2, NOT_IN_HISTORY);
            check_refused(&altered, &lists, viewer, refusal, "an altered event");
        }
    }
}

/// Version 1 stays as it was: every waiting event names a placeholder.
#[test]
fn issue1731_version_1_keeps_its_placeholders() {
    for me in BOTH {
        let (state, lists, _) = flash_question(me, "Llanowar Elves");
        for viewer in BOTH {
            let out = export_v1_default(&token_input(&state, viewer, &lists)).unwrap();
            let moves = out.state.engine.event_log.iter().filter_map(|event| {
                let CommittedEvent::ZoneChange { object, .. } = event else {
                    return None;
                };
                Some(out.state.objects.get(*object).zone)
            });
            let zones: Vec<Zone> = moves.collect();
            assert!(!zones.is_empty(), "{me:?}, {viewer:?}");
            assert!(zones.iter().all(|zone| *zone == Zone::Command));
        }
    }
}

/// The first entry trigger waits through both returns to hand. Each player
/// casts one Chain of Vapor, so the Chains cannot cause a batch refusal.
#[test]
fn issue1750_a_waiting_bowmasters_trigger_hides_which_copy_left_again() {
    let bow = "Orcish Bowmasters";
    let chain = "Chain of Vapor";
    let black = [(ManaColor::B, 1), (ManaColor::C, 1)];
    let blue = [(ManaColor::U, 1)];
    for me in BOTH {
        let viewer = me.opponent();
        let mut earlier = None;
        for again in [true, false] {
            let mut mine = ["Forest"; 12];
            mine[..2].copy_from_slice(&[bow, chain]);
            mine[if again { 11 } else { 2 }] = bow;
            let (mut game, lists) = deal(me, &mine, &[chain]);
            let first = in_hand(&game, me, bow);
            float(&mut game, me, &black);
            act(&mut game, Action::CastSpell(first)).unwrap();
            float(&mut game, viewer, &blue);
            play_to(&mut game, &[], 0, |g| {
                g.objects.get(first).zone == Zone::Battlefield
                    && g.stack.len() == 1
                    && g.priority_player == viewer
            });
            let bounce = in_hand(&game, viewer, chain);
            act(&mut game, Action::CastSpell(bounce)).unwrap();
            play_to(&mut game, &[first], 0, |g| {
                g.objects.get(first).zone == Zone::Hand && g.stack.len() == 1
            });
            let second = game.players[me.index()]
                .hand
                .iter()
                .copied()
                .find(|&id| shown(&game, id) == bow && (id == first) == again)
                .unwrap();
            float(&mut game, me, &black);
            act(&mut game, Action::CastSpell(second)).unwrap();
            play_to(&mut game, &[], 0, |g| {
                g.objects.get(second).zone == Zone::Battlefield && g.stack.len() == 2
            });
            play_to(&mut game, &[], 0, |g| g.stack.len() == 1);
            assert_eq!(count(&game, me, "Orc Army Token"), 1);
            let bounce = in_hand(&game, me, chain);
            float(&mut game, me, &blue);
            act(&mut game, Action::CastSpell(bounce)).unwrap();
            play_to(&mut game, &[second], 0, |g| {
                g.objects.get(second).zone == Zone::Hand && g.stack.len() == 1
            });
            assert_eq!(game.stack[0].source, first);
            let at = format!("{me:?}, cast first again {again}");
            let input = token_input(&game, viewer, &lists);
            assert_export_refused(
                export_reveal_v4(&input),
                RefusalCodeV1::R1,
                crate::infoset_v1::export::R1_SAME_NAME_BATCH_DETAIL,
                &at,
            );
            // Older versions already refuse a revealed return to hand.
            let refusals: Vec<_> = EXPORT_MODES[..3]
                .iter()
                .map(|(mode, export)| match export(&input) {
                    Err(ExportErrorV1::Refused { code, detail }) => (code, detail),
                    _ => panic!("{at}: expected a refusal for {mode}"),
                })
                .collect();
            if let Some(other) = &earlier {
                assert_eq!(other, &refusals, "{at}");
            }
            earlier = Some(refusals);
        }
    }
}
