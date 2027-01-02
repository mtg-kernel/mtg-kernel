//! A sacrificed face-down permanent had mana value 0 (708.2a), and a copy had
//! that of what it copied (707.2). An ability or spell that waits for that
//! number must keep it through a save, and through an export and import for
//! either player (#1622).
use super::*;
use crate::engine::CastMode;
use crate::policy_observation_v6::tests::put;
use crate::state::{FaceDownPaidV1, PaidCostRefV4, PaidPermanentV1, Step};
use std::hash::{DefaultHasher, Hash, Hasher};

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
const DISGUISED: &str = "Flourishing Bloom-Kin";

/// What an export of the waiting game must do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
enum Expect {
    /// Import, and play on to the right number.
    Right,
    /// Publish nothing, as without #1622.
    Refused,
    /// Whether it can follow the card isn't the question here. It publishes
    /// the right number, or it refuses the game without #1622's mark too.
    RightIfAny,
}

fn def(name: &str) -> u16 {
    card_id_by_name(name).unwrap()
}

/// `me`'s first main phase. They hold the first three cards of `mine`, and
/// the others are their library in this order. The opponent can answer with
/// Lightning Bolt, so no pass is skipped.
fn game(me: PlayerId, mine: &[&str]) -> (GameState, [Vec<u16>; 2]) {
    let ids = |names: &[&str]| names.iter().map(|name| def(name)).collect::<Vec<_>>();
    let mut lists = [ids(mine), ids(&["Lightning Bolt", "Island", "Island"])];
    if me == PlayerId::P1 {
        lists.swap(0, 1);
    }
    let mut state = copy_game_starting(&lists, &ALTERNATE_THREE, me);
    float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
    (state, lists)
}

/// Answers `state`'s decisions with `answer` until it returns `None`.
fn drive(state: &mut GameState, mut answer: impl FnMut(&GameState, &Decision) -> Option<Action>) {
    for _ in 0..60 {
        let decision = advance_until_decision(state);
        let Some(action) = answer(state, &decision) else {
            return;
        };
        act(state, action).unwrap();
    }
    panic!("the wanted decision never came");
}

/// Pays with `paid` and targets `aim` until there is priority again.
fn pay(state: &mut GameState, paid: ObjectId, aim: PlayerId) {
    drive(state, |_, decision| match decision {
        Decision::ChooseCostTargets { candidates, .. } => {
            assert!(candidates.contains(&paid));
            Some(Action::ChooseCostTarget(paid))
        }
        Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Player(aim))),
        Decision::CastSpellOrPass { .. } => None,
        other => panic!("unexpected choice: {other:?}"),
    });
    assert_eq!(payment(state).object, paid);
    let zone = state.objects.get(paid).zone;
    assert!(matches!(zone, Zone::Graveyard | Zone::Exile));
}

/// [`pay`] for an ability, which goes on the stack only as its costs are paid.
fn pay_for_ability(state: &mut GameState, paid: ObjectId, aim: PlayerId) {
    let waiting = state.stack.len();
    pay(state, paid, aim);
    assert_eq!(state.stack.len(), waiting + 1);
}

/// The one payment of what was put on the stack last.
fn payment(state: &GameState) -> PaidCostRefV4 {
    let [paid] = state.stack.last().unwrap().v4.paid_cost_refs[..] else {
        panic!("one payment");
    };
    paid
}

fn life(state: &GameState, player: PlayerId) -> i32 {
    state.players[player.index()].life
}

/// The same game as it was recorded before #1622.
fn unmarked(state: &GameState) -> GameState {
    let mut state = state.clone();
    for row in state.stack.iter_mut() {
        for paid in row.v4.paid_cost_refs.iter_mut() {
            paid.face_down_v1 = FaceDownPaidV1::default();
            paid.permanent_v1 = PaidPermanentV1::default();
        }
    }
    state
}

/// Lets what waits on the stack resolve in the game itself, in a saved and
/// reloaded copy, and in every export for both players. `player` must end
/// with `expected` life each time.
fn check_life(
    state: &GameState,
    lists: &[Vec<u16>; 2],
    (player, expected): (PlayerId, i32),
    label: &str,
    expect: impl Fn(&str, PlayerId) -> Expect,
) {
    let template = import_template();
    let saved = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    for (game, at) in [(state.clone(), "live"), (saved, "saved")] {
        let mut session =
            FastActorSessionV1::import_infoset_with_surface_v1(&template, game, 0, None);
        play(&mut session, Next::Settle, label);
        let ends = life(session.game_state(), player);
        assert_eq!(ends, expected, "{label}, {at}");
    }
    for (mode, export) in EXPORT_MODES {
        for viewer in SEATS {
            let at = format!("{label}, {mode}, {viewer:?}");
            let out = match (
                expect(mode, viewer),
                export(&token_input(state, viewer, lists)),
            ) {
                (Expect::Right | Expect::RightIfAny, Ok(out)) => out,
                (Expect::Refused | Expect::RightIfAny, Err(ExportErrorV1::Refused { .. })) => {
                    let before = export(&token_input(&unmarked(state), viewer, lists));
                    assert!(
                        matches!(before, Err(ExportErrorV1::Refused { .. })),
                        "{at}: only the mark makes this export refuse"
                    );
                    continue;
                }
                (wanted, result) => {
                    panic!("{at}: {wanted:?}, got {:?}", result.map(|out| out.sha256))
                }
            };
            let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
            let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
            let mut imported = payload.import().unwrap_or_else(|e| panic!("{at}: {e}"));
            play(&mut imported, Next::Settle, &at);
            assert_eq!(life(imported.game_state(), player), expected, "{at}");
        }
    }
}

/// From version 2 on, the export for the opponent refuses a game in which a
/// manifested permanent was sacrificed face down: that row of the history
/// names a card they couldn't identify then. That is so without #1622 too.
fn sees(owner: PlayerId, face_down: bool, mode: &str, viewer: PlayerId) -> Expect {
    if face_down && viewer != owner && mode != "v1" {
        Expect::Refused
    } else {
        Expect::Right
    }
}

/// `me` casts Flourishing Bloom-Kin, face down or face up, and it resolves.
fn bloom_kin(state: &mut GameState, me: PlayerId, face_down: bool) -> ObjectId {
    let card = hand_card(state, me, def(DISGUISED));
    let mode = if face_down {
        float(state, me, &[(ManaColor::C, 3)]);
        CastMode::Alternative
    } else {
        float(state, me, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        CastMode::Normal
    };
    act(state, Action::CastSpell(card)).unwrap();
    drive(state, |state, decision| match decision {
        Decision::ChooseCastMode { .. } => Some(Action::ChooseCastMode(mode)),
        Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => Some(Action::Pass),
        _ => None,
    });
    let live = state.objects.get(card);
    assert_eq!(live.zone, Zone::Battlefield);
    assert_eq!(live.v4.face_down_v1.is_some(), face_down);
    card
}

/// `me` casts Reckoner's Bargain and sacrifices Flourishing Bloom-Kin, which
/// was face down or face up. The spell waits. Face up, Bloom-Kin needs the
/// Forest: it gets +1/+1 for each one and is 0/0 without.
fn bargain(me: PlayerId, face_down: bool) -> (GameState, [Vec<u16>; 2], ObjectId) {
    let mut cards = vec![DISGUISED, "Reckoner's Bargain", "Forest"];
    cards.extend(["Island"; 5]);
    let (mut state, lists) = game(me, &cards);
    let forest = hand_card(&state, me, def("Forest"));
    act(&mut state, Action::PlayLand(forest)).unwrap();
    drive(&mut state, |_, _| None);
    let paid = bloom_kin(&mut state, me, face_down);
    float(&mut state, me, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
    let spell = hand_card(&state, me, def(cards[1]));
    act(&mut state, Action::CastSpell(spell)).unwrap();
    // A spell is on the stack before its costs are paid, and stays the top row.
    let top = |state: &GameState| {
        let row = state.stack.last().unwrap();
        (state.stack.len(), row.source, row.v4.stack_item_id)
    };
    let waiting = top(&state);
    assert_eq!(waiting.1, spell);
    pay(&mut state, paid, me);
    assert_eq!(top(&state), waiting);
    (state, lists, spell)
}

/// Reckoner's Bargain gains life equal to the mana value of what was
/// sacrificed. Disguise makes this a line in Standard builds too.
#[test]
fn issue1622_a_waiting_reckoners_bargain_keeps_the_right_mana_value() {
    for me in SEATS {
        for face_down in [true, false] {
            let (state, lists, _) = bargain(me, face_down);
            let printed = crate::card_def::CARD_DEFS[usize::from(def(DISGUISED))].mana_value;
            assert!(printed > 0);
            let gained = if face_down { 0 } else { i32::from(printed) };
            let expected = life(&state, me) + gained;
            let label = format!("{me:?}, face down: {face_down}");
            // Bloom-Kin was cast face down, not manifested. The exports follow
            // such a card from its entry on. It is face up in the graveyard
            // now, so every player knows it (708.9).
            check_life(
                &state,
                &lists,
                (me, expected),
                &label,
                |mode, viewer| match sees(me, face_down, mode, viewer) {
                    Expect::Refused => Expect::RightIfAny,
                    right => right,
                },
            );
        }
    }
}

/// A copy of the spell gains no life for the face-down permanent either. The copy
/// that `copy_spell_for` makes here drops the payment, so it gains nothing either
/// way; Chandra's copy keeps it and is tested in `popular_held_face_down_tests`.
#[test]
fn issue1622_a_copied_reckoners_bargain_gains_nothing_for_a_face_down_permanent() {
    for me in SEATS {
        let (mut state, lists, spell) = bargain(me, true);
        let (_, row) = engine::copy_spell_for(&mut state, spell, me).unwrap();
        engine::finish_spell_copy_targets(&mut state, row, None).unwrap();
        let label = format!("{me:?}, copied");
        check_life(&state, &lists, (me, life(&state, me)), &label, |_, _| {
            Expect::RightIfAny
        });
    }
}

/// A payment record as it was before #1622, field by field. An older version
/// reads and hashes this.
#[derive(Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
struct OldRecord {
    object: ObjectId,
    card_def: u16,
    owner: PlayerId,
    controller: PlayerId,
    zone: Zone,
    zone_change_count: u32,
    visible_to_mask: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    power_lki: Option<i32>,
}

impl OldRecord {
    fn of(paid: PaidCostRefV4) -> Self {
        Self {
            object: paid.object,
            card_def: paid.card_def,
            owner: paid.owner,
            controller: paid.controller,
            zone: paid.zone,
            zone_change_count: paid.zone_change_count,
            visible_to_mask: paid.visible_to_mask,
            power_lki: paid.power_lki,
        }
    }
}

fn hash_of(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Every other payment keeps its bytes and its hash. A face-down one that a
/// reader of the mana value was paid with says so in one more field, which an
/// older version ignores.
#[test]
fn issue1622_only_a_face_down_payment_changes_bytes_and_hash() {
    for me in SEATS {
        for face_down in [true, false] {
            let (mut state, ..) = bargain(me, face_down);
            let paid = payment(&state);
            assert_eq!(paid.zone, Zone::Graveyard);
            assert_eq!(!paid.face_down_v1.is_empty(), face_down);
            let old = OldRecord::of(paid);
            let bytes = |record: &PaidCostRefV4| serde_json::to_vec(record).unwrap();
            let old_bytes = serde_json::to_vec(&old).unwrap();
            assert_eq!(
                serde_json::from_slice::<OldRecord>(&bytes(&paid)).unwrap(),
                old
            );
            assert_eq!(bytes(&paid) == old_bytes, !face_down);
            assert_eq!(hash_of(&paid) == hash_of(&old), !face_down);
            let with_mark = hash_of(&state);
            if face_down {
                let written = serde_json::to_value(paid).unwrap();
                assert_eq!(written["face_down_v1"], serde_json::Value::Bool(true));
                let row = state.stack.last_mut().unwrap();
                row.v4.paid_cost_refs[0].face_down_v1 = FaceDownPaidV1::default();
                assert_ne!(
                    hash_of(&state),
                    with_mark,
                    "the mark is in the state's hash"
                );
                assert_eq!(hash_of(&payment(&state)), hash_of(&old));
                assert_eq!(bytes(&payment(&state)), old_bytes);
            }
        }
    }
}

/// A marked payment was sacrificed or exiled, which puts it into a graveyard or
/// exile. A save that marks a payment anywhere else is refused. Only the record
/// itself counts, not where the card is now.
#[test]
fn issue1622_a_save_marks_only_payments_in_a_graveyard_or_exile() {
    for me in SEATS {
        let (state, ..) = bargain(me, true);
        for (zone, legal) in [
            (Zone::Graveyard, true),
            (Zone::Exile, true),
            (Zone::Library, false),
            (Zone::Hand, false),
            (Zone::Battlefield, false),
            (Zone::Stack, false),
            (Zone::Command, false),
        ] {
            let mut edited = state.clone();
            edited.stack.last_mut().unwrap().v4.paid_cost_refs[0].zone = zone;
            let load = |state: &GameState| -> GameState {
                serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
            };
            let checked = engine::restore_preflight_v1(&load(&edited));
            assert_eq!(checked.is_ok(), legal, "{me:?}, {zone:?}: {checked:?}");
            // The same record without the mark is no concern of this check.
            let row = edited.stack.last_mut().unwrap();
            row.v4.paid_cost_refs[0].face_down_v1 = FaceDownPaidV1::default();
            assert!(engine::restore_preflight_v1(&load(&edited)).is_ok());
        }
    }
}

/// Returning a face-down attacker for ninjutsu is a cost too, but it neither
/// sacrifices nor exiles it, so the payment stays unmarked. That is also so if
/// a replacement exiles the attacker instead. Unearth does that. No known game
/// has an unearthed permanent that is face down, so the test sets that by hand.
#[test]
fn issue1622_a_returned_face_down_permanent_is_not_marked() {
    for (me, redirected) in SEATS.into_iter().flat_map(|me| [(me, false), (me, true)]) {
        let ninja = "Ninja of the Deep Hours";
        let (mut state, _) = game(me, &[DISGUISED, ninja, "Island", "Island", "Island"]);
        let hidden = bloom_kin(&mut state, me, true);
        state.objects.get_mut(hidden).v4.unearthed_v1 = redirected;
        state.objects.get_mut(hidden).summoning_sick = false;
        for _ in 0..2 {
            put(&mut state, me, "Island", Zone::Battlefield);
        }
        let ninja = hand_card(&state, me, def(ninja));
        drive(&mut state, |state, decision| match decision {
            Decision::DeclareAttackers { .. } => Some(Action::DeclareAttackers(vec![hidden])),
            Decision::DeclareBlockers { .. } => Some(Action::DeclareBlockers(Vec::new())),
            Decision::CastSpellOrPass { player, .. }
                if state.step == Step::DeclareBlockers && *player == me =>
            {
                None
            }
            Decision::CastSpellOrPass { .. } => Some(Action::Pass),
            other => panic!("unexpected choice: {other:?}"),
        });
        float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
        act(&mut state, Action::ActivateAbility(ninja, 0)).unwrap();
        drive(&mut state, |state, decision| match decision {
            Decision::ChooseCostTargets { .. } => Some(Action::ChooseCostTarget(hidden)),
            _ => {
                assert!(!state.stack.is_empty());
                None
            }
        });
        let paid = payment(&state);
        let zone = if redirected { Zone::Exile } else { Zone::Hand };
        assert_eq!((paid.object, paid.zone), (hidden, zone));
        assert!(paid.face_down_v1.is_empty());
    }
}

/// Puts `card` into the graveyard. Agatha's Soul Cauldron exiles it from there and
/// lends its ability to `host`, which gets the +1/+1 counter from the Cauldron's
/// trigger.
fn lend(state: &mut GameState, cauldron: ObjectId, card: ObjectId, host: ObjectId) {
    propose_and_commit(state, ProposedEvent::zone_change(card, Zone::Graveyard));
    advance_until_decision(state);
    act(state, Action::ActivateAbility(cauldron, 0)).unwrap();
    let mut targets = [card, host].map(Target::Object).into_iter();
    drive(state, |state, decision| match decision {
        Decision::ChooseTargets { .. } => targets.next().map(Action::ChooseTarget),
        Decision::ChooseEffectTargets { .. } => targets.next().map(Action::ChooseEffectTarget),
        Decision::CastSpellOrPass { .. } if state.stack.is_empty() => None,
        Decision::CastSpellOrPass { .. } => Some(Action::Pass),
        other => panic!("unexpected choice: {other:?}"),
    });
    assert!(state.stack.is_empty());
    assert_eq!(state.objects.get(card).zone, Zone::Exile);
    assert_eq!(state.objects.get(host).counters.plus1_plus1, 1);
}

/// The ability that `host` can activate. If there are more, it is the last one,
/// because borrowed abilities follow the printed ones.
fn last_ability(state: &mut GameState, host: ObjectId) -> u8 {
    let Decision::CastSpellOrPass {
        activatable_abilities,
        ..
    } = advance_until_decision(state)
    else {
        panic!("no priority");
    };
    let own = activatable_abilities
        .iter()
        .filter(|(source, _)| *source == host);
    own.map(|(_, index)| *index).max().unwrap()
}

/// The payment is marked or not, also after a reload and in every export for
/// either player. An export may refuse the game only if it does so without the
/// mark too.
fn check_mark(state: &GameState, lists: &[Vec<u16>; 2], marked: bool, label: &str) {
    let paid = payment(state);
    assert_eq!(!paid.face_down_v1.is_empty(), marked, "{label}");
    let saved: GameState = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    engine::restore_preflight_v1(&saved).unwrap();
    assert_eq!(payment(&saved), paid, "{label}");
    for (mode, export) in EXPORT_MODES {
        for viewer in SEATS {
            let at = format!("{label}, {mode}, {viewer:?}");
            match export(&token_input(state, viewer, lists)) {
                Ok(out) => {
                    let paid = payment(&out.state);
                    assert_eq!(!paid.face_down_v1.is_empty(), marked, "{at}");
                }
                Err(ExportErrorV1::Refused { .. }) => {
                    let before = export(&token_input(&unmarked(state), viewer, lists));
                    assert!(
                        matches!(before, Err(ExportErrorV1::Refused { .. })),
                        "{at}: only the mark makes this export refuse"
                    );
                }
                Err(other) => panic!("{at}: {other:?}"),
            }
        }
    }
}

/// Agatha's Soul Cauldron lends Melira's ability to Flourishing Bloom-Kin, which
/// exiles itself for it. A face-down permanent can borrow it too.
#[test]
fn issue1622_a_face_down_source_exiled_as_its_own_cost_is_marked() {
    for me in SEATS {
        for face_down in [true, false] {
            let melira = "Melira, the Living Cure";
            let cauldron = "Agatha's Soul Cauldron";
            let mut cards = vec![DISGUISED, "Forest", melira, cauldron];
            cards.extend(["Island"; 5]);
            let (mut state, lists) = game(me, &cards);
            let forest = hand_card(&state, me, def("Forest"));
            act(&mut state, Action::PlayLand(forest)).unwrap();
            drive(&mut state, |_, _| None);
            let host = bloom_kin(&mut state, me, face_down);
            let cauldron = state.players[me.index()].library[0];
            assert_eq!(
                state.objects.get(cauldron).card_def,
                def("Agatha's Soul Cauldron")
            );
            let entry = ProposedEvent::zone_change(cauldron, Zone::Battlefield);
            propose_and_commit(&mut state, entry);
            let melira = hand_card(&state, me, def(melira));
            lend(&mut state, cauldron, melira, host);
            let ability = last_ability(&mut state, host);
            act(&mut state, Action::ActivateAbility(host, ability)).unwrap();
            let target = Target::Object(cauldron);
            drive(&mut state, |_, decision| match decision {
                Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(target)),
                Decision::CastSpellOrPass { .. } => None,
                other => panic!("unexpected choice: {other:?}"),
            });
            let paid = payment(&state);
            assert_eq!((paid.object, paid.zone), (host, Zone::Exile));
            let label = format!("{me:?}, face down: {face_down}");
            check_mark(&state, &lists, face_down, &label);
        }
    }
}

/// Passes until `state` searches a library, and finds only `found` there.
fn searching(state: &mut GameState, found: ObjectId) {
    drive(state, |_, decision| match decision {
        Decision::CastSpellOrPass { .. } => Some(Action::Pass),
        Decision::ChooseEffectTargets { legal_targets, .. } => {
            assert_eq!(*legal_targets, [Target::Object(found)]);
            None
        }
        other => panic!("unexpected choice: {other:?}"),
    });
}

/// Puts `found` onto the battlefield with the open search.
fn find(state: &mut GameState, found: ObjectId) {
    act(state, Action::ChooseEffectTarget(Target::Object(found))).unwrap();
    drive(state, |_, _| None);
    assert_eq!(state.objects.get(found).zone, Zone::Battlefield);
}

/// Repurposing Bay looks for mana value 1 more than the artifact it was paid
/// with. No card in a Standard build makes a face-down permanent an artifact,
/// so the mark is set by hand here. Without it, this is also the open search
/// of an older save: it goes on with the number it stored. The Eternal tests
/// below pay with a real face-down artifact.
#[test]
fn issue1622_an_open_repurposing_bay_search_keeps_its_number() {
    for me in SEATS {
        for face_down in [true, false] {
            let (mut state, _) = game(me, &["Island"; 5]);
            let bay = put(&mut state, me, "Repurposing Bay", Zone::Battlefield);
            let trail = put(&mut state, me, "Candy Trail", Zone::Battlefield);
            let [one, two] = ["Nihil Spellbomb", "Ichor Wellspring"]
                .map(|name| put(&mut state, me, name, Zone::Library));
            float(&mut state, me, &[(ManaColor::U, 2)]);
            drive(&mut state, |_, _| None);
            act(&mut state, Action::ActivateAbility(bay, 0)).unwrap();
            pay_for_ability(&mut state, trail, me);
            assert!(payment(&state).face_down_v1.is_empty());
            let row = state.stack.last_mut().unwrap();
            row.v4.paid_cost_refs[0].face_down_v1 = FaceDownPaidV1(face_down);
            let found = if face_down { one } else { two };
            searching(&mut state, found);
            let mut saved: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            searching(&mut saved, found);
            for mut game in [state, saved] {
                find(&mut game, found);
            }
        }
    }
}

#[cfg(feature = "eternal-fixtures")]
mod eternal {
    use super::super::copied_permanent;
    use super::*;
    use crate::state::PaidCharacteristicsV1;

    const BOMBARDIERS: &str = "Broadside Bombardiers";

    /// `me` attacks with Broadside Bombardiers and boasts by sacrificing a
    /// Sol Ring, which was manifested or is face up. The boast waits.
    fn boast(me: PlayerId, face_down: bool) -> (GameState, [Vec<u16>; 2], ObjectId) {
        let cards = [BOMBARDIERS, "Island", "Island", "Sol Ring", "Island"];
        boast_with(me, face_down, &cards)
    }

    /// [`boast`] with these cards, the Sol Ring fourth. `me` also has every
    /// other card that isn't an Island on the battlefield, and all their
    /// Bombardiers attack.
    fn boast_with(
        me: PlayerId,
        face_down: bool,
        cards: &[&str],
    ) -> (GameState, [Vec<u16>; 2], ObjectId) {
        let (mut state, lists) = game(me, cards);
        for card in state.players[me.index()].hand.clone() {
            if state.objects.get(card).card_def != def("Island") {
                propose_and_commit(
                    &mut state,
                    ProposedEvent::zone_change(card, Zone::Battlefield),
                );
            }
        }
        let attackers = bombardiers(&state, me);
        let ring = state.players[me.index()].library[0];
        assert_eq!(state.objects.get(ring).card_def, def("Sol Ring"));
        enter(&mut state, me, ring, face_down);
        attack_and_boast(&mut state, me, &attackers, ring);
        assert_eq!(!payment(&state).face_down_v1.is_empty(), face_down);
        (state, lists, ring)
    }

    /// `attackers` attack, and the first one boasts by sacrificing `paid`.
    fn attack_and_boast(
        state: &mut GameState,
        me: PlayerId,
        attackers: &[ObjectId],
        paid: ObjectId,
    ) {
        let mut attacked = false;
        drive(state, |_, decision| match decision {
            Decision::DeclareAttackers { .. } => {
                attacked = true;
                Some(Action::DeclareAttackers(attackers.to_vec()))
            }
            Decision::CastSpellOrPass { player, .. } if attacked && *player == me => None,
            Decision::CastSpellOrPass { .. } => Some(Action::Pass),
            other => panic!("unexpected choice: {other:?}"),
        });
        float(state, me.opponent(), &[(ManaColor::R, 1)]);
        act(state, Action::ActivateAbility(attackers[0], 0)).unwrap();
        pay_for_ability(state, paid, me.opponent());
    }

    /// Manifests `card`, or puts it onto the battlefield face up.
    fn enter(state: &mut GameState, me: PlayerId, card: ObjectId, face_down: bool) {
        let ProposedEvent::ZoneChange(mut entry) =
            ProposedEvent::zone_change_to_battlefield_under_controller(card, me)
        else {
            unreachable!("a zone change")
        };
        entry.battlefield_manifested_v1 = face_down;
        propose_and_commit(state, ProposedEvent::ZoneChange(entry));
        let live = state.objects.get(card);
        assert_eq!(live.zone, Zone::Battlefield);
        assert_eq!(live.v4.face_down_v1.is_some(), face_down);
    }

    /// `me` pays for `source`'s ability with a Sol Ring, which was manifested
    /// or is face up. Mycosynth Lattice makes the manifested one an artifact
    /// too. The ability waits.
    fn pay_with_ring(me: PlayerId, source: &str, face_down: bool) -> GameState {
        let (mut state, _) = game(me, &["Island"; 5]);
        put(&mut state, me, "Mycosynth Lattice", Zone::Battlefield);
        let source = put(&mut state, me, source, Zone::Battlefield);
        let ring = put(&mut state, me, "Sol Ring", Zone::Library);
        enter(&mut state, me, ring, face_down);
        float(&mut state, me, &[(ManaColor::W, 1), (ManaColor::U, 1)]);
        drive(&mut state, |_, _| None);
        act(&mut state, Action::ActivateAbility(source, 0)).unwrap();
        pay_for_ability(&mut state, ring, me);
        assert_eq!(!payment(&state).face_down_v1.is_empty(), face_down);
        state
    }

    /// Both cards look for mana value 1 more than the artifact they were paid
    /// with: 1 for a face-down Sol Ring, 2 for a face-up one.
    fn finds_one_more_than_the_ring(source: &str) {
        for me in SEATS {
            for face_down in [true, false] {
                let mut state = pay_with_ring(me, source, face_down);
                let [one, two] = ["Nihil Spellbomb", "Ichor Wellspring"]
                    .map(|name| put(&mut state, me, name, Zone::Library));
                let saved = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
                for mut game in [state, saved] {
                    let found = if face_down { one } else { two };
                    searching(&mut game, found);
                    find(&mut game, found);
                }
            }
        }
    }

    #[test]
    fn issue1622_oswald_counts_a_real_face_down_artifact_as_zero() {
        finds_one_more_than_the_ring("Oswald Fiddlebender");
    }

    #[test]
    fn issue1622_repurposing_bay_counts_a_real_face_down_artifact_as_zero() {
        finds_one_more_than_the_ring("Repurposing Bay");
    }

    /// What `me` sacrifices for Oswald Fiddlebender: a Sol Ring that was
    /// manifested, one that is face up, or Phantasmal Image as a copy of
    /// Hollow One.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Sacrifice {
        FaceDownRing,
        FaceUpRing,
        CopyOfHollowOne,
    }

    /// Oswald Fiddlebender's ability waits, paid with `sacrifice`. All cards of
    /// `me` outside their library are public, so each export knows which cards
    /// are in it.
    fn oswald_waits(me: PlayerId, sacrifice: Sacrifice) -> (GameState, [Vec<u16>; 2]) {
        const HOLLOW: &str = "Hollow One";
        const OSWALD: &str = "Oswald Fiddlebender";
        let third = match sacrifice {
            // It makes a face-down permanent an artifact.
            Sacrifice::FaceDownRing => "Mycosynth Lattice",
            Sacrifice::FaceUpRing => "Grim Monolith",
            Sacrifice::CopyOfHollowOne => "Phantasmal Image",
        };
        let hand = [HOLLOW, OSWALD, third];
        let library = [
            "Sol Ring",
            "Nihil Spellbomb",
            "Ichor Wellspring",
            "Trinisphere",
            "Wurmcoil Engine",
        ];
        let (mut state, lists) = game(me, &[&hand[..], &library[..]].concat());
        let [hollow, oswald, third] = hand.map(|name| hand_card(&state, me, def(name)));
        copied_permanent::put(&mut state, hollow, Zone::Battlefield);
        let paid = if sacrifice == Sacrifice::CopyOfHollowOne {
            let mana = [(ManaColor::U, 1), (ManaColor::C, 1)];
            copied_permanent::cast(&mut state, me, third, &mana, &[]);
            assert_eq!(state.objects.get(third).card_def, def(HOLLOW));
            third
        } else {
            copied_permanent::put(&mut state, third, Zone::Battlefield);
            let ring = state.players[me.index()].library[0];
            assert_eq!(state.objects.get(ring).card_def, def("Sol Ring"));
            enter(&mut state, me, ring, sacrifice == Sacrifice::FaceDownRing);
            ring
        };
        copied_permanent::put(&mut state, oswald, Zone::Battlefield);
        state.objects.get_mut(oswald).summoning_sick = false;
        assert!(state.players[me.index()].hand.is_empty());
        float(&mut state, me, &[(ManaColor::W, 1)]);
        drive(&mut state, |_, _| None);
        act(&mut state, Action::ActivateAbility(oswald, 0)).unwrap();
        pay_for_ability(&mut state, paid, me);
        let face_down = sacrifice == Sacrifice::FaceDownRing;
        assert_eq!(!payment(&state).face_down_v1.is_empty(), face_down);
        (state, lists)
    }

    /// The cards that a search offers, by name, as what waits on the stack
    /// resolves: in the game itself, saved and loaded, and in every export for
    /// both players. Also returns how many exports there were. One may be
    /// missing only if it is without #1622's mark too.
    fn offers(
        state: &GameState,
        lists: &[Vec<u16>; 2],
        label: &str,
    ) -> (Vec<(String, Vec<&'static str>)>, usize) {
        let template = import_template();
        let mut games = vec![
            (format!("{label}, live"), state.clone()),
            (format!("{label}, saved"), reloaded(state)),
        ];
        let own = games.len();
        for (mode, export) in EXPORT_MODES {
            for viewer in SEATS {
                let at = format!("{label}, {mode}, {viewer:?}");
                match export(&token_input(state, viewer, lists)) {
                    Ok(out) => {
                        let payload = PayloadV1::new(&out, &template, viewer, 0).unwrap();
                        let payload = PayloadV1::from_bytes(&payload.to_bytes()).unwrap();
                        let imported = payload.import().unwrap_or_else(|e| panic!("{at}: {e}"));
                        games.push((at, imported.game_state().clone()));
                    }
                    Err(ExportErrorV1::Refused { .. }) => {
                        let before = export(&token_input(&unmarked(state), viewer, lists));
                        assert!(
                            matches!(before, Err(ExportErrorV1::Refused { .. })),
                            "{at}: only the mark makes this export refuse"
                        );
                    }
                    Err(other) => panic!("{at}: {other:?}"),
                }
            }
        }
        let exports = games.len() - own;
        let mut found = Vec::new();
        for (at, mut game) in games {
            let mut names = Vec::new();
            drive(&mut game, |state, decision| match decision {
                Decision::CastSpellOrPass { .. } if state.stack.is_empty() => None,
                Decision::CastSpellOrPass { .. } => Some(Action::Pass),
                Decision::ChooseEffectTargets { legal_targets, .. } => {
                    for target in legal_targets {
                        let Target::Object(card) = target else {
                            panic!("{at}: {target:?} is no card");
                        };
                        let card_def = state.objects.get(*card).card_def;
                        names.push(crate::card_def::CARD_DEFS[usize::from(card_def)].name);
                    }
                    None
                }
                other => panic!("{at}: unexpected choice: {other:?}"),
            });
            found.push((at, names));
        }
        (found, exports)
    }

    /// Oswald finds mana value 1 for a face-down Sol Ring and 2 for one that is
    /// face up, whoever goes on with the game. For the face-down one, some
    /// exports refuse the game, with #1622's mark or without it.
    #[test]
    fn issue1622_oswald_finds_one_more_than_a_sol_ring_in_every_export() {
        for me in SEATS {
            for (sacrifice, wanted) in [
                (Sacrifice::FaceDownRing, "Nihil Spellbomb"),
                (Sacrifice::FaceUpRing, "Ichor Wellspring"),
            ] {
                let (state, lists) = oswald_waits(me, sacrifice);
                let label = format!("{me:?}, {sacrifice:?}");
                let (found, exports) = offers(&state, &lists, &label);
                assert!(exports > 0, "{label}");
                if sacrifice == Sacrifice::FaceUpRing {
                    assert_eq!(exports, 2 * EXPORT_MODES.len(), "{label}");
                }
                for (at, names) in found {
                    assert_eq!(names, [wanted], "{at}");
                }
            }
        }
    }

    /// The card in the graveyard is green and has no artifact type. Both
    /// viewers must still be able to replay the search for mana value two.
    #[test]
    fn issue1622_oswald_keeps_the_coated_artifact_search_in_both_exports() {
        for me in SEATS {
            let hand = [
                "Liquimetal Coating",
                "Llanowar Elves",
                "Oswald Fiddlebender",
            ];
            let deck = [&hand[..], &["Sol Ring", "Ichor Wellspring", "Trinisphere"]].concat();
            let (mut state, lists) = game(me, &deck);
            let [coating, elves, oswald] = hand.map(|name| hand_card(&state, me, def(name)));
            for card in [coating, elves, oswald] {
                copied_permanent::put(&mut state, card, Zone::Battlefield);
            }
            state.objects.get_mut(oswald).summoning_sick = false;
            copied_permanent::activate(&mut state, me, coating, &[], &[elves]);
            float(&mut state, me, &[(ManaColor::W, 1)]);
            drive(&mut state, |_, _| None);
            act(&mut state, Action::ActivateAbility(oswald, 0)).unwrap();
            pay_for_ability(&mut state, elves, me);
            let (found, exports) = offers(&state, &lists, "Coating");
            assert_eq!(exports, 2 * EXPORT_MODES.len());
            for (at, names) in found {
                assert_eq!(names, ["Ichor Wellspring"], "{at}");
            }
        }
    }

    /// For a copy, Oswald must never offer a card that the rules don't allow.
    /// Hollow One has mana value 5, so only Wurmcoil Engine is right. The
    /// payment names Phantasmal Image, and 1 more than its own mana value would
    /// be Trinisphere.
    #[test]
    fn issue1622_oswald_offers_no_wrong_card_for_a_copy() {
        for me in SEATS {
            let (state, lists) = oswald_waits(me, Sacrifice::CopyOfHollowOne);
            assert_eq!(payment(&state).card_def, def("Phantasmal Image"));
            let label = format!("{me:?}, a copy");
            let (found, exports) = offers(&state, &lists, &label);
            // Version 1 refuses every game with a copy.
            assert_eq!(exports, 2 * (EXPORT_MODES.len() - 1), "{label}");
            for (at, names) in found {
                assert_eq!(names, ["Wurmcoil Engine"], "{at}");
            }
        }
    }

    /// The legacy record of an animated Sol Ring had only a timestamp.
    #[test]
    fn issue1663_an_absent_animation_source_preserves_old_bytes_and_hash() {
        let old = concat!(
            r#"{"is_token":false,"face_index":0,"effective_color_mask":0,"effective_subtype_ids":[],"chosen_color":null,"#,
            r#""entered_battlefield_turn":null,"ability_uses_this_turn":[],"skip_next_untap":false,"goaded_by":[],"#,
            r#""attached_to":null,"exiled_by":null,"ward_generic":0,"minimum_blockers_override":null,"landwalk_mask":0,"#,
            r#""spell_cast_origin":null,"animation_timestamp":7}"#
        );
        let obj: crate::state::ObjectStateV4 = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&obj).unwrap(), old);
        let mut h = DefaultHasher::new();
        obj.is_token.hash(&mut h);
        obj.face_index.hash(&mut h);
        obj.effective_color_mask.hash(&mut h);
        obj.effective_subtype_ids.hash(&mut h);
        obj.chosen_color.hash(&mut h);
        obj.entered_battlefield_turn.hash(&mut h);
        obj.ability_uses_this_turn.hash(&mut h);
        obj.skip_next_untap.hash(&mut h);
        obj.deathtouch_damage.hash(&mut h);
        obj.lifelink_keyword_counters.hash(&mut h);
        obj.goaded_by.hash(&mut h);
        obj.attached_to.hash(&mut h);
        obj.exiled_by.hash(&mut h);
        obj.ward_generic.hash(&mut h);
        obj.minimum_blockers_override.hash(&mut h);
        obj.landwalk_mask.hash(&mut h);
        obj.spell_cast_origin.hash(&mut h);
        obj.finalized_cast_binding.hash(&mut h);
        obj.on_adventure.hash(&mut h);
        "animation_timestamp/v1".hash(&mut h);
        7_u64.hash(&mut h);
        assert_eq!(hash_of(&obj), h.finish());
    }

    /// A public animation survives a save and every copy-aware export. After
    /// cleanup neither the timestamp nor the optional source belongs to it.
    #[test]
    fn issue1663_the_animation_source_survives_export_and_clears_at_cleanup() {
        for me in SEATS {
            let (state, lists, armor) = animated_copy(me);
            let mut older = state.clone();
            let source = older.objects.get_mut(armor).v4.animation_source_v1.take();
            assert_eq!(source, Some(def("Iron Man Armor")));
            assert_ne!(older.state_hash(), state.state_hash());
            let saved = replay_for_export(&state);
            for game in [&state, &saved] {
                assert_eq!(game.objects.get(armor).v4.animation_source_v1, source);
                for &(mode, export) in copied_permanent::modes(game, &lists, "animated Ring") {
                    for viewer in SEATS {
                        let out = export(&token_input(game, viewer, &lists)).unwrap();
                        let live = export(&token_input(&state, viewer, &lists)).unwrap();
                        assert!(out.bytes == live.bytes, "{mode}, {viewer:?}");
                        let copy = copied_permanent::number(&out, armor).unwrap();
                        let payload = PayloadV1::new(&out, &import_template(), viewer, 0).unwrap();
                        let imported = payload.import().unwrap();
                        let restored = imported.game_state();
                        assert_eq!(restored.objects.get(copy).v4.animation_source_v1, source);
                        assert_eq!(engine::effective_power(restored, copy), 2);
                        assert!(engine::has_effective_keyword(
                            restored,
                            copy,
                            crate::card_def::Keywords::FLYING
                        ));
                    }
                }
                let mut cleaned = game.clone();
                copied_permanent::pass_turns(&mut cleaned, 1, &[]);
                for after in [&cleaned, &reloaded(&cleaned)] {
                    let live = after.objects.get(armor);
                    assert_eq!(live.card_def, def("Iron Man Armor"));
                    assert_eq!(live.v4.animation_source_v1, None);
                    assert_eq!(live.v4.animation_timestamp, None);
                    assert!(serde_json::to_value(&live.v4)
                        .unwrap()
                        .get("animation_source_v1")
                        .is_none());
                }
            }
        }
    }

    fn animated_copy(me: PlayerId) -> (GameState, [Vec<u16>; 2], ObjectId) {
        let mine = [
            "Iron Man Armor",
            "Sol Ring",
            "Saheeli, Sublime Artificer",
            "Summon: Bahamut",
            "Island",
        ];
        let (mut state, lists) = copied_permanent::deal(me, &mine, &["Lightning Bolt"]);
        let [armor, ring, saheeli, _, _] = mine.map(|name| hand_card(&state, me, def(name)));
        for card in [armor, ring] {
            copied_permanent::put(&mut state, card, Zone::Battlefield);
        }
        copied_permanent::cast(
            &mut state,
            me,
            saheeli,
            &[(ManaColor::U, 2), (ManaColor::C, 1)],
            &[],
        );
        copied_permanent::activate(&mut state, me, armor, &[(ManaColor::C, 2)], &[]);
        assert_eq!(state.objects.get(armor).v4.animation_source_v1, None);
        copied_permanent::activate(&mut state, me, saheeli, &[], &[armor, ring]);
        (state, lists, armor)
    }

    // These two journals travel separately from the engine save.
    fn replay_for_export(state: &GameState) -> GameState {
        let mut saved = reloaded(state);
        saved.observation_journal = state.observation_journal.clone();
        saved.reveal_meaning_v3 = state.reveal_meaning_v3.clone();
        saved
    }

    /// Both games have the same public copy and the same deck. V1 rejects
    /// the copy record. Later exports must refuse the opponent identically
    /// before inspecting which face-down permanent is the Saga.
    #[test]
    fn issue1725_the_animation_record_cannot_reveal_a_manifested_saga() {
        for me in SEATS {
            let (state, lists, armor) = animated_copy(me);
            for name in ["Summon: Bahamut", "Island"] {
                let mut branch = state.clone();
                let hidden = hand_card(&branch, me, def(name));
                enter(&mut branch, me, hidden, true);
                drive(&mut branch, |_, _| None);
                for game in [&branch, &replay_for_export(&branch)] {
                    assert_eq!(game.objects.get(hidden).counters.lore, 0);
                    assert_eq!(game.objects.get(hidden).v4.animation_source_v1, None);
                    assert_eq!(
                        game.objects.get(armor).v4.animation_source_v1,
                        Some(def("Iron Man Armor"))
                    );
                    for &(mode, export) in copied_permanent::modes(game, &lists, name) {
                        assert_export_refused(
                            export(&token_input(game, me.opponent(), &lists)),
                            RefusalCodeV1::R2,
                            "active face-down object is not representable in infoset v2",
                            mode,
                        );
                    }
                }
            }
        }
    }

    /// A permanent that became a copy as it entered.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Copied {
        /// It counts 5, and its own card 2.
        ImageOfHollowOne,
        /// It counts 1, and its own card 4.
        MetamorphOfSolRing,
    }

    impl Copied {
        const BOTH: [Self; 2] = [Self::ImageOfHollowOne, Self::MetamorphOfSolRing];

        /// What it copies, and which card it is.
        fn cards(self) -> [&'static str; 2] {
            match self {
                Self::ImageOfHollowOne => ["Hollow One", "Phantasmal Image"],
                Self::MetamorphOfSolRing => ["Sol Ring", "Phyrexian Metamorph"],
            }
        }

        fn mana_value(self) -> i32 {
            match self {
                Self::ImageOfHollowOne => 5,
                Self::MetamorphOfSolRing => 1,
            }
        }
    }

    /// `me` sacrifices the copy for `reader`, which waits. No card of `me` is
    /// hidden except their library.
    fn copy_paid(me: PlayerId, copied: Copied, reader: &str) -> (GameState, [Vec<u16>; 2]) {
        let [donor, own] = copied.cards();
        let hand = [donor, own, reader];
        let library = [
            "Nihil Spellbomb",
            "Ichor Wellspring",
            "Trinisphere",
            "Wurmcoil Engine",
            // Not a second one of what is copied.
            match copied {
                Copied::ImageOfHollowOne => "Sol Ring",
                Copied::MetamorphOfSolRing => "Hollow One",
            },
        ];
        let (mut state, lists) = game(me, &[&hand[..], &library[..]].concat());
        let [donor, copy, payer] = hand.map(|name| hand_card(&state, me, def(name)));
        copied_permanent::put(&mut state, donor, Zone::Battlefield);
        copied_permanent::play_copy(&mut state, me, copy, donor);
        if reader == "Reckoner's Bargain" {
            float(&mut state, me, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
            float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
            act(&mut state, Action::CastSpell(payer)).unwrap();
            pay(&mut state, copy, me);
        } else {
            copied_permanent::put(&mut state, payer, Zone::Battlefield);
            if reader == BOMBARDIERS {
                attack_and_boast(&mut state, me, &[payer], copy);
            } else {
                state.objects.get_mut(payer).summoning_sick = false;
                float(&mut state, me, &[(ManaColor::W, 1), (ManaColor::U, 1)]);
                float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
                drive(&mut state, |_, _| None);
                act(&mut state, Action::ActivateAbility(payer, 0)).unwrap();
                pay_for_ability(&mut state, copy, me);
            }
        }
        // It is its own card again, so the payment says what it was.
        let record = payment(&state);
        assert_eq!(record.card_def, def(own));
        assert!(record.face_down_v1.is_empty());
        assert_eq!(
            record.permanent_v1,
            PaidPermanentV1(Some(PaidCharacteristicsV1 {
                mana_value: copied.mana_value() as u16,
                artifact: true,
            }))
        );
        (state, lists)
    }

    /// Version 1 refuses every game with a copy.
    fn copies(mode: &str) -> Expect {
        if mode == "v1" {
            Expect::Refused
        } else {
            Expect::Right
        }
    }

    /// The boast deals 2 damage plus the mana value of the permanent as it last
    /// was on the battlefield (608.2h). A copy has the mana value of what it
    /// copies (707.2), whatever card lies in the graveyard now.
    #[test]
    fn issue1622_a_boast_counts_a_sacrificed_copy_as_it_was() {
        for me in SEATS {
            for copied in Copied::BOTH {
                let (state, lists) = copy_paid(me, copied, BOMBARDIERS);
                let target = me.opponent();
                let expected = life(&state, target) - 2 - copied.mana_value();
                let label = format!("{me:?}, {copied:?}");
                check_life(&state, &lists, (target, expected), &label, |mode, _| {
                    copies(mode)
                });
            }
        }
    }

    /// The same for a spell.
    #[test]
    fn issue1622_reckoners_bargain_counts_a_sacrificed_copy_as_it_was() {
        for me in SEATS {
            for copied in Copied::BOTH {
                let (state, lists) = copy_paid(me, copied, "Reckoner's Bargain");
                let expected = life(&state, me) + copied.mana_value();
                let label = format!("{me:?}, {copied:?}");
                check_life(&state, &lists, (me, expected), &label, |mode, _| {
                    if_exported(copies(mode))
                });
            }
        }
    }

    /// Both cards look for exactly 1 more than the permanent had: Wurmcoil
    /// Engine for a copy of Hollow One, not Trinisphere, and Ichor Wellspring
    /// for a copy of Sol Ring, not Hollow One.
    #[test]
    fn issue1622_searches_count_a_sacrificed_copy_as_it_was() {
        for me in SEATS {
            for reader in ["Oswald Fiddlebender", "Repurposing Bay"] {
                for (copied, wanted) in [
                    (Copied::ImageOfHollowOne, "Wurmcoil Engine"),
                    (Copied::MetamorphOfSolRing, "Ichor Wellspring"),
                ] {
                    let (state, lists) = copy_paid(me, copied, reader);
                    let label = format!("{me:?}, {reader}, {copied:?}");
                    let (found, exports) = offers(&state, &lists, &label);
                    assert_eq!(exports, 2 * (EXPORT_MODES.len() - 1), "{label}");
                    for (at, names) in found {
                        assert_eq!(names, [wanted], "{at}");
                    }
                }
            }
        }
    }

    /// An older save names only the card. It loads and goes on with the card's
    /// own number, as before: 2 for Phantasmal Image and 4 for Phyrexian
    /// Metamorph. Oswald still finds nothing for Phantasmal Image, whose card
    /// is no artifact.
    #[test]
    fn issue1622_an_older_save_counts_the_card_of_a_copy() {
        for me in SEATS {
            for (copied, own) in Copied::BOTH.into_iter().zip([2, 4]) {
                let (state, _) = copy_paid(me, copied, BOMBARDIERS);
                let mut older = reloaded(&unmarked(&state));
                engine::restore_preflight_v1(&older).unwrap();
                let target = me.opponent();
                let expected = life(&older, target) - 2 - own;
                pass_until_stack_empty(&mut older);
                assert_eq!(life(&older, target), expected, "{me:?}, {copied:?}");

                for reader in ["Oswald Fiddlebender", "Repurposing Bay"] {
                    let (state, lists) = copy_paid(me, copied, reader);
                    let wanted: &[&str] = match (copied, reader) {
                        (Copied::ImageOfHollowOne, "Oswald Fiddlebender") => &[],
                        (Copied::ImageOfHollowOne, _) => &["Trinisphere"],
                        (Copied::MetamorphOfSolRing, _) => &["Hollow One"],
                    };
                    let label = format!("{me:?}, {reader}, {copied:?}, older");
                    let (found, _) = offers(&unmarked(&state), &lists, &label);
                    for (at, names) in found {
                        assert_eq!(names, wanted, "{at}");
                    }
                }
            }
        }
    }

    /// Every export has the same words about the permanent for both players. A
    /// payment that is what its card says keeps its bytes and its hash. The
    /// other one has one more field, which an older version ignores.
    #[test]
    fn issue1622_only_a_payment_unlike_its_card_changes_bytes_and_hash() {
        for me in SEATS {
            for copied in Copied::BOTH {
                let (state, lists) = copy_paid(me, copied, BOMBARDIERS);
                let paid = payment(&state);
                let saved = replay_for_export(&state);
                assert_eq!(payment(&saved), paid);
                for (mode, export) in EXPORT_MODES.into_iter().skip(1) {
                    for viewer in SEATS {
                        let out = export(&token_input(&state, viewer, &lists)).unwrap();
                        let again = export(&token_input(&saved, viewer, &lists)).unwrap();
                        assert!(out.bytes == again.bytes, "{mode}, {viewer:?}");
                        let shown = payment(&out.state).permanent_v1;
                        assert_eq!(shown, paid.permanent_v1, "{mode}, {viewer:?}");
                    }
                }
                let old = OldRecord::of(paid);
                let bytes = serde_json::to_vec(&paid).unwrap();
                assert_eq!(serde_json::from_slice::<OldRecord>(&bytes).unwrap(), old);
                assert_ne!(bytes, serde_json::to_vec(&old).unwrap());
                assert_ne!(hash_of(&paid), hash_of(&old));
                let without = payment(&unmarked(&state));
                assert_eq!(
                    serde_json::to_vec(&without).unwrap(),
                    serde_json::to_vec(&old).unwrap()
                );
                assert_eq!(hash_of(&without), hash_of(&old));
                assert_ne!(state.state_hash(), unmarked(&state).state_hash());
                for mut game in [state, saved] {
                    pass_until_stack_empty(&mut game);
                    for done in [&game, &reloaded(&game)] {
                        assert!(done.stack.is_empty());
                        assert!(!serde_json::to_string(done)
                            .unwrap()
                            .contains(r#""permanent_v1":"#));
                    }
                }
            }
            // A face-up Sol Ring is what its card says.
            let (state, ..) = boast(me, false);
            assert!(payment(&state).permanent_v1.is_empty());
        }
    }

    /// The game describes a permanent only for a face-up one that was
    /// sacrificed. A save that says it of any other payment is refused.
    #[test]
    fn issue1622_a_save_describes_only_a_permanent_sacrificed_face_up() {
        for me in SEATS {
            let (state, _) = copy_paid(me, Copied::ImageOfHollowOne, BOMBARDIERS);
            for (zone, face_down, legal) in [
                (Zone::Graveyard, false, true),
                (Zone::Exile, false, true),
                (Zone::Graveyard, true, false),
                (Zone::Library, false, false),
                (Zone::Hand, false, false),
                (Zone::Battlefield, false, false),
            ] {
                let mut edited = state.clone();
                let paid = &mut edited.stack.last_mut().unwrap().v4.paid_cost_refs[0];
                paid.zone = zone;
                paid.face_down_v1 = FaceDownPaidV1(face_down);
                let checked = engine::restore_preflight_v1(&reloaded(&edited));
                assert_eq!(checked.is_ok(), legal, "{me:?}, {zone:?}: {checked:?}");
            }
        }
    }

    /// Rest in Peace exiles the copy. It counts as it was all the same.
    #[test]
    fn issue1622_a_copy_that_is_exiled_counts_as_it_was() {
        for me in SEATS {
            let hand = ["Hollow One", "Phantasmal Image", BOMBARDIERS];
            let cards = [&hand[..], &["Rest in Peace", "Island"]].concat();
            let (mut state, lists) = game(me, &cards);
            let [hollow, image, attacker] = hand.map(|name| hand_card(&state, me, def(name)));
            copied_permanent::put(&mut state, hollow, Zone::Battlefield);
            copied_permanent::play_copy(&mut state, me, image, hollow);
            let rest = state.players[me.index()].library[0];
            for card in [rest, attacker] {
                copied_permanent::put(&mut state, card, Zone::Battlefield);
            }
            attack_and_boast(&mut state, me, &[attacker], image);
            assert_eq!(payment(&state).zone, Zone::Exile);
            let target = me.opponent();
            let expected = life(&state, target) - 7;
            let label = format!("{me:?}, exiled");
            check_life(&state, &lists, (target, expected), &label, |mode, _| {
                if_exported(copies(mode))
            });
        }
    }

    /// Deal four cards each. Every possible opposing hand after import
    /// includes a Bolt, even before the next draw. With the red mana from
    /// attack_and_boast, priority stops after the boast resolves, before
    /// the Bombardiers can deal their two combat damage.
    fn boast_with_four_cards(me: PlayerId, hand: [&str; 4]) -> (GameState, [Vec<u16>; 2]) {
        let mine = [&hand[..], &["Forest"]].concat();
        let theirs = [
            "Lightning Bolt",
            "Lightning Bolt",
            "Island",
            "Island",
            "Island",
        ];
        let lists = super::super::life_payment::decks(me, &mine, &theirs);
        let draws = [&ALTERNATE_THREE[..], &ALTERNATE_THREE[..2]].concat();
        (copy_game_starting(&lists, &draws, me), lists)
    }

    /// Saheeli makes a Sol Ring a copy of Hollow One until end of turn. It
    /// counts 5 while that lasts, and 1 again two turns later.
    #[test]
    fn issue1622_a_copy_that_ended_counts_with_its_own_mana_value() {
        const SAHEELI: &str = "Saheeli, Sublime Artificer";
        for me in SEATS {
            for ended in [false, true] {
                let mine = ["Hollow One", "Sol Ring", SAHEELI, BOMBARDIERS];
                let (mut state, lists) = boast_with_four_cards(me, mine);
                let [hollow, ring, saheeli, attacker] =
                    mine.map(|name| hand_card(&state, me, def(name)));
                for card in [hollow, ring] {
                    copied_permanent::put(&mut state, card, Zone::Battlefield);
                }
                let mana = [(ManaColor::U, 2), (ManaColor::C, 1)];
                copied_permanent::cast(&mut state, me, saheeli, &mana, &[]);
                copied_permanent::activate(&mut state, me, saheeli, &[], &[ring, hollow]);
                assert_eq!(state.objects.get(ring).card_def, def("Hollow One"));
                if ended {
                    copied_permanent::pass_turns(&mut state, 2, &[]);
                    assert_eq!(state.active_player, me);
                    assert_eq!(state.objects.get(ring).card_def, def("Sol Ring"));
                }
                copied_permanent::put(&mut state, attacker, Zone::Battlefield);
                attack_and_boast(&mut state, me, &[attacker], ring);
                assert_eq!(payment(&state).permanent_v1.is_empty(), ended);
                let target = me.opponent();
                let expected = life(&state, target) - if ended { 3 } else { 7 };
                let label = format!("{me:?}, ended: {ended}");
                check_life(&state, &lists, (target, expected), &label, |_, _| {
                    Expect::RightIfAny
                });
            }
        }
    }

    /// What shows Reflection of Kiki-Jiki, the back of Fable of the
    /// Mirror-Breaker, as it is sacrificed.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Back {
        /// The card itself, turned over.
        Turned,
        /// A token that was created as a copy of it.
        Token,
        /// A Servo that Saheeli made a copy of it until end of turn.
        Servo,
        /// Phantasmal Image, which entered as a copy of it.
        Image,
    }

    /// The back of a card has the mana value of the front, here 3. So has the
    /// back of a token that has both faces (707.8a). Any other copy of a back has
    /// 0 (202.3b), whatever its own card says: that of the Image says 2.
    #[test]
    fn issue1622_a_sacrificed_copy_of_a_back_face_counts_zero() {
        const FABLE: &str = "Fable of the Mirror-Breaker";
        const SAHEELI: &str = "Saheeli, Sublime Artificer";
        for me in SEATS {
            for back in [Back::Turned, Back::Token, Back::Servo, Back::Image] {
                let mine = [FABLE, "Phantasmal Image", SAHEELI, BOMBARDIERS];
                let (mut state, lists) = boast_with_four_cards(me, mine);
                let [fable, image, saheeli, attacker] =
                    mine.map(|name| hand_card(&state, me, def(name)));
                let turned = ProposedEvent::transformed_battlefield_return(fable, 1, me);
                propose_and_commit(&mut state, turned);
                let created = |state: &mut GameState, token: ProposedEvent| {
                    propose_and_commit(state, token);
                    *state.players[me.index()].battlefield.last().unwrap()
                };
                let paid = match back {
                    Back::Turned => fable,
                    Back::Token => {
                        let copy = ProposedEvent::create_transformed_copy(def(FABLE), me);
                        created(&mut state, copy)
                    }
                    Back::Servo => {
                        let servo = ProposedEvent::create_token(def("Servo Token"), me);
                        let servo = created(&mut state, servo);
                        let mana = [(ManaColor::U, 2), (ManaColor::C, 1)];
                        copied_permanent::cast(&mut state, me, saheeli, &mana, &[]);
                        copied_permanent::activate(&mut state, me, saheeli, &[], &[servo, fable]);
                        servo
                    }
                    Back::Image => {
                        copied_permanent::play_copy(&mut state, me, image, fable);
                        image
                    }
                };
                let live = state.objects.get(paid);
                assert_eq!((live.card_def, live.v4.face_index), (def(FABLE), 1));
                copied_permanent::put(&mut state, attacker, Zone::Battlefield);
                attack_and_boast(&mut state, me, &[attacker], paid);
                let (own, mana_value) = match back {
                    Back::Turned | Back::Token => (FABLE, 3),
                    Back::Servo => ("Servo Token", 0),
                    Back::Image => ("Phantasmal Image", 0),
                };
                let record = payment(&state);
                assert_eq!(record.card_def, def(own));
                // Only the Image's card says anything else than what it was.
                let note = (back == Back::Image).then_some(PaidCharacteristicsV1 {
                    mana_value: 0,
                    artifact: false,
                });
                let label = format!("{me:?}, {back:?}");
                assert_eq!(record.permanent_v1, PaidPermanentV1(note), "{label}");
                let target = me.opponent();
                let expected = life(&state, target) - 2 - mana_value;
                check_life(&state, &lists, (target, expected), &label, |_, _| {
                    Expect::RightIfAny
                });
            }
        }
    }

    /// A manifested Phantasmal Image copies nothing. It counts 0 like every
    /// face-down permanent (708.2a), not its own 2.
    #[test]
    fn issue1622_a_manifested_phantasmal_image_counts_zero() {
        for me in SEATS {
            let cards = ["Hollow One", BOMBARDIERS, "Island", "Phantasmal Image"];
            let (mut state, lists) = game(me, &cards);
            let [hollow, attacker] =
                ["Hollow One", BOMBARDIERS].map(|name| hand_card(&state, me, def(name)));
            copied_permanent::put(&mut state, hollow, Zone::Battlefield);
            let image = state.players[me.index()].library[0];
            assert_eq!(state.objects.get(image).card_def, def("Phantasmal Image"));
            enter(&mut state, me, image, true);
            copied_permanent::put(&mut state, attacker, Zone::Battlefield);
            attack_and_boast(&mut state, me, &[attacker], image);
            assert!(!payment(&state).face_down_v1.is_empty());
            assert!(payment(&state).permanent_v1.is_empty());
            let target = me.opponent();
            let expected = life(&state, target) - 2;
            let label = format!("{me:?}, manifested");
            check_life(&state, &lists, (target, expected), &label, |_, _| {
                Expect::RightIfAny
            });
        }
    }

    /// Curie, Emergent Intelligence exiles an artifact creature as a cost. The
    /// payment says if that one was face down. So it does if Llanowar Elves
    /// borrow the ability from her card. Mycosynth Lattice makes each creature
    /// here an artifact.
    #[test]
    fn issue1622_a_face_down_permanent_exiled_as_a_cost_is_marked() {
        const CURIE: &str = "Curie, Emergent Intelligence";
        const ELVES: &str = "Llanowar Elves";
        const SWIFTSPEAR: &str = "Monastery Swiftspear";
        for me in SEATS {
            for (face_down, borrowed) in
                [(true, false), (false, false), (true, true), (false, true)]
            {
                let cauldron = "Agatha's Soul Cauldron";
                let cards = [CURIE, ELVES, "Mycosynth Lattice", cauldron, SWIFTSPEAR];
                let (mut state, lists) = game(me, &cards);
                let hand = [CURIE, ELVES, "Mycosynth Lattice"]
                    .map(|name| hand_card(&state, me, def(name)));
                let [curie, elves, lattice] = hand;
                let [cauldron, paid] = [0, 1].map(|at| state.players[me.index()].library[at]);
                for card in [lattice, elves, cauldron] {
                    let entry = ProposedEvent::zone_change(card, Zone::Battlefield);
                    propose_and_commit(&mut state, entry);
                }
                enter(&mut state, me, paid, face_down);
                let source = if borrowed {
                    lend(&mut state, cauldron, curie, elves);
                    elves
                } else {
                    let entry = ProposedEvent::zone_change(curie, Zone::Battlefield);
                    propose_and_commit(&mut state, entry);
                    curie
                };
                float(&mut state, me, &[(ManaColor::U, 2)]);
                let ability = last_ability(&mut state, source);
                act(&mut state, Action::ActivateAbility(source, ability)).unwrap();
                pay_for_ability(&mut state, paid, me);
                let record = payment(&state);
                assert_eq!((record.object, record.zone), (paid, Zone::Exile));
                assert_eq!(record.mana_value(), Some(u16::from(!face_down)));
                let label = format!("{me:?}, face down: {face_down}, borrowed: {borrowed}");
                check_mark(&state, &lists, face_down, &label);
            }
        }
    }

    fn bombardiers(state: &GameState, me: PlayerId) -> Vec<ObjectId> {
        let mut found = state.players[me.index()].battlefield.clone();
        found.retain(|&card| state.objects.get(card).card_def == def(BOMBARDIERS));
        found
    }

    fn if_exported(expect: Expect) -> Expect {
        match expect {
            Expect::Right => Expect::RightIfAny,
            other => other,
        }
    }

    /// Rest in Peace exiles what is sacrificed. It was still face down.
    #[test]
    fn issue1622_a_sacrifice_that_is_exiled_keeps_its_mana_value_too() {
        for me in SEATS {
            for face_down in [true, false] {
                let cards = [BOMBARDIERS, "Rest in Peace", "Island", "Sol Ring", "Island"];
                let (state, lists, ring) = boast_with(me, face_down, &cards);
                assert_eq!(state.objects.get(ring).zone, Zone::Exile);
                let target = me.opponent();
                let expected = life(&state, target) - if face_down { 2 } else { 3 };
                let label = format!("{me:?}, exiled, face down: {face_down}");
                check_life(
                    &state,
                    &lists,
                    (target, expected),
                    &label,
                    |mode, viewer| if_exported(sees(me, face_down, mode, viewer)),
                );
            }
        }
    }

    /// The same Sol Ring pays for two waiting boasts, first face down and
    /// then face up: 2 and 3 damage.
    #[test]
    fn issue1622_one_card_pays_twice_with_two_mana_values() {
        for me in SEATS {
            let cards = [BOMBARDIERS, BOMBARDIERS, "Island", "Sol Ring", "Island"];
            let (mut state, lists, ring) = boast_with(me, true, &cards);
            propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(ring, Zone::Battlefield),
            );
            drive(&mut state, |_, _| None);
            let second = bombardiers(&state, me)[1];
            act(&mut state, Action::ActivateAbility(second, 0)).unwrap();
            pay_for_ability(&mut state, ring, me.opponent());
            let marks = state
                .stack
                .iter()
                .map(|row| {
                    let paid = row.v4.paid_cost_refs[0];
                    assert_eq!(paid.object, ring);
                    !paid.face_down_v1.is_empty()
                })
                .collect::<Vec<_>>();
            assert_eq!(marks, [true, false]);
            let target = me.opponent();
            let expected = life(&state, target) - 5;
            let label = format!("{me:?}, twice");
            check_life(
                &state,
                &lists,
                (target, expected),
                &label,
                |mode, viewer| if_exported(sees(me, true, mode, viewer)),
            );
        }
    }

    /// The boast deals 2 damage plus the mana value of what was sacrificed.
    #[test]
    fn issue1622_a_waiting_boast_keeps_the_right_mana_value() {
        for me in SEATS {
            for face_down in [true, false] {
                let (state, lists, _) = boast(me, face_down);
                let target = me.opponent();
                let expected = life(&state, target) - if face_down { 2 } else { 3 };
                let label = format!("{me:?}, face down: {face_down}");
                check_life(
                    &state,
                    &lists,
                    (target, expected),
                    &label,
                    |mode, viewer| sees(me, face_down, mode, viewer),
                );
            }
        }
    }

    /// The payment is history: it doesn't matter where the card goes next,
    /// also not if it comes back to the battlefield face up. An export that
    /// can't follow the card may refuse, but never deal another number.
    #[test]
    fn issue1622_a_waiting_boast_does_not_follow_the_card() {
        for me in SEATS {
            for to in [Zone::Hand, Zone::Library, Zone::Exile, Zone::Battlefield] {
                let (mut state, lists, ring) = boast(me, true);
                propose_and_commit(&mut state, ProposedEvent::zone_change(ring, to));
                assert_eq!(state.objects.get(ring).zone, to);
                let target = me.opponent();
                let expected = life(&state, target) - 2;
                let label = format!("{me:?}, then {to:?}");
                check_life(
                    &state,
                    &lists,
                    (target, expected),
                    &label,
                    |mode, viewer| match (sees(me, true, mode, viewer), to) {
                        (Expect::Right, Zone::Library) => Expect::RightIfAny,
                        (Expect::Right, Zone::Hand) if viewer != me => Expect::RightIfAny,
                        (wanted, _) => wanted,
                    },
                );
            }
        }
    }

    /// The number belongs to the payment, not to the card: if the same card
    /// pays again after a face-up stay, that payment counts its printed mana
    /// value.
    #[test]
    fn issue1622_each_payment_keeps_its_own_mana_value() {
        for me in SEATS {
            let (mut first, _, ring) = boast(me, true);
            for to in [Zone::Battlefield, Zone::Graveyard] {
                propose_and_commit(&mut first, ProposedEvent::zone_change(ring, to));
            }
            let mut again = first.clone();
            again.stack[0].v4.paid_cost_refs = vec![PaidCostRefV4::capture(&first, ring)];
            for (mut state, damage) in [(first, 2), (again, 3)] {
                let target = me.opponent();
                let expected = life(&state, target) - damage;
                pass_until_stack_empty(&mut state);
                assert_eq!(life(&state, target), expected, "{me:?}");
            }
        }
    }

    /// A game that an older version saved while the boast waits doesn't say
    /// that the permanent was face down. It loads and goes on with the
    /// printed mana value, as before.
    #[test]
    fn issue1622_an_older_save_goes_on_as_before() {
        for me in SEATS {
            let (state, ..) = boast(me, true);
            let mut saved = serde_json::to_value(&state).unwrap();
            let payments = &mut saved["stack"][0]["v4"]["paid_cost_refs"];
            for payment in payments.as_array_mut().unwrap() {
                payment.as_object_mut().unwrap().remove("face_down_v1");
            }
            let mut older: GameState = serde_json::from_value(saved).unwrap();
            let target = me.opponent();
            let expected = life(&older, target) - 3;
            pass_until_stack_empty(&mut older);
            assert_eq!(life(&older, target), expected);
        }
    }

    fn reloaded(state: &GameState) -> GameState {
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
    }

    /// The mark follows what is paid for, not whose ability it is. Agatha's
    /// Soul Cauldron lends Krark-Clan Shaman's ability, which doesn't read the
    /// mana value, to Oswald Fiddlebender, and Oswald's to the Shaman.
    #[test]
    fn issue1622_a_borrowed_ability_decides_if_the_sacrifice_is_marked() {
        const OSWALD: &str = "Oswald Fiddlebender";
        const SHAMAN: &str = "Krark-Clan Shaman";
        for me in SEATS {
            for (host, lender) in [(OSWALD, SHAMAN), (SHAMAN, OSWALD)] {
                let (mut state, _) = game(me, &["Island"; 5]);
                put(&mut state, me, "Mycosynth Lattice", Zone::Battlefield);
                let host = put(&mut state, me, host, Zone::Battlefield);
                let [cauldron, donor] = ["Agatha's Soul Cauldron", lender]
                    .map(|name| put(&mut state, me, name, Zone::Hand));
                let entry = ProposedEvent::zone_change(cauldron, Zone::Battlefield);
                propose_and_commit(&mut state, entry);
                lend(&mut state, cauldron, donor, host);
                let ring = put(&mut state, me, "Sol Ring", Zone::Library);
                enter(&mut state, me, ring, true);
                float(&mut state, me, &[(ManaColor::W, 1)]);
                let ability = last_ability(&mut state, host);
                act(&mut state, Action::ActivateAbility(host, ability)).unwrap();
                pay_for_ability(&mut state, ring, me);
                let reads = lender == OSWALD;
                assert_eq!(!payment(&state).face_down_v1.is_empty(), reads);
                assert_eq!(payment(&reloaded(&state)), payment(&state));
                if reads {
                    let [one, _] = ["Nihil Spellbomb", "Ichor Wellspring"]
                        .map(|name| put(&mut state, me, name, Zone::Library));
                    searching(&mut state, one);
                    find(&mut state, one);
                }
            }
        }
    }

    /// Games in which the owner puts cards that reach a graveyard together in
    /// an order (404.3), as in the registered Premodern games. The question
    /// comes in the middle of an operation. A save there is replayed from the
    /// start of that operation, and must match exactly.
    mod ordered_graveyards {
        use super::*;
        use crate::engine::RuntimeRulesV1;

        const VIGILANTE: &str = "Nantuko Vigilante";
        const FLARE: &str = "Essence Flare";
        const BOMBARDMENT: &str = "Goblin Bombardment";
        const MARKET: &str = "High Market";
        const THERAPY: &str = "Cabal Therapy";
        const BARGAIN: &str = "Reckoner's Bargain";

        /// The mark of a payment as a save writes it. A face-down permanent has
        /// a field of the same name, but that one holds an object.
        const WRITTEN: &str = r#""face_down_v1":true"#;

        /// `by` is asked which of their two Essence Flares goes first.
        struct Question {
            state: GameState,
            by: PlayerId,
            /// What was paid for.
            source: ObjectId,
            vigilante: ObjectId,
            flares: [ObjectId; 2],
        }

        /// `me` casts Nantuko Vigilante. In `by`'s main phase it is enchanted
        /// with two Essence Flares, and `me` sacrifices it for `name`. That
        /// leaves both Auras without a creature (704.5m).
        fn ask(me: PlayerId, by: PlayerId, name: &str, face_down: bool) -> Question {
            let mut lists = [Vec::new(), Vec::new()];
            lists[me.index()].extend([VIGILANTE, name]);
            lists[by.index()].extend([FLARE, FLARE]);
            let lists = lists.map(|mut names| {
                names.resize(8, "Island");
                names.into_iter().map(def).collect::<Vec<_>>()
            });
            let mut state = GameState::new_from_libraries_with_graveyard_order_v1(
                &lists[0],
                &lists[1],
                crate::rl::card_name,
                1622,
                me,
            );
            assert_eq!(
                state.engine.runtime_rules,
                RuntimeRulesV1::OWNER_ORDERED_GRAVEYARD_V1
            );
            for player in SEATS {
                for _ in 0..4 {
                    propose_and_commit(&mut state, ProposedEvent::draw(player));
                }
            }
            main_phase_of(&mut state, me);

            let vigilante = hand_card(&state, me, def(VIGILANTE));
            let mode = if face_down {
                float(&mut state, me, &[(ManaColor::C, 3)]);
                CastMode::Alternative
            } else {
                float(&mut state, me, &[(ManaColor::G, 1), (ManaColor::C, 3)]);
                CastMode::Normal
            };
            cast(&mut state, vigilante, mode, None);
            let live = state.objects.get(vigilante);
            assert_eq!(live.v4.face_down_v1.is_some(), face_down);
            let source = hand_card(&state, me, def(name));
            match name {
                BOMBARDMENT => {
                    float(&mut state, me, &[(ManaColor::R, 1), (ManaColor::C, 1)]);
                    cast(&mut state, source, CastMode::Normal, None);
                }
                MARKET => act(&mut state, Action::PlayLand(source)).unwrap(),
                THERAPY => {
                    let entry = ProposedEvent::zone_change(source, Zone::Graveyard);
                    propose_and_commit(&mut state, entry);
                }
                _ => {}
            }

            main_phase_of(&mut state, by);
            let flares = [0, 1].map(|_| {
                let flare = hand_card(&state, by, def(FLARE));
                float(&mut state, by, &[(ManaColor::U, 1)]);
                cast(&mut state, flare, CastMode::Normal, Some(vigilante));
                flare
            });
            assert_ne!(flares[0], flares[1]);
            if by != me {
                act(&mut state, Action::Pass).unwrap();
            }
            drive(&mut state, |_, decision| {
                assert!(matches!(
                    decision,
                    Decision::CastSpellOrPass { player, .. } if *player == me
                ));
                None
            });

            let action = match name {
                BOMBARDMENT | MARKET => Action::ActivateAbility(source, 0),
                _ => Action::CastSpell(source),
            };
            if name == BARGAIN {
                float(&mut state, me, &[(ManaColor::B, 1), (ManaColor::C, 1)]);
            }
            act(&mut state, action).unwrap();
            let target = Target::Player(me.opponent());
            drive(&mut state, |_, decision| match decision {
                Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(target)),
                Decision::ChooseCostTargets { candidates, .. } => {
                    assert!(candidates.contains(&vigilante));
                    Some(Action::ChooseCostTarget(vigilante))
                }
                Decision::ChooseEffectTargets { .. } => None,
                other => panic!("unexpected choice: {other:?}"),
            });
            let question = Question {
                state,
                by,
                source,
                vigilante,
                flares,
            };
            question.is_asked(&mut question.state.clone());
            question
        }

        /// Passes until `player` has priority in their own main phase.
        fn main_phase_of(state: &mut GameState, player: PlayerId) {
            drive(state, |state, decision| match decision {
                Decision::CastSpellOrPass { player: now, .. }
                    if state.step == Step::Main1
                        && state.active_player == player
                        && *now == player =>
                {
                    None
                }
                Decision::CastSpellOrPass { .. } => Some(Action::Pass),
                Decision::DeclareAttackers { .. } => Some(Action::DeclareAttackers(Vec::new())),
                other => panic!("unexpected choice: {other:?}"),
            });
        }

        /// Casts `card` and lets it resolve, which leaves it on the battlefield.
        fn cast(state: &mut GameState, card: ObjectId, mode: CastMode, aim: Option<ObjectId>) {
            act(state, Action::CastSpell(card)).unwrap();
            drive(state, |state, decision| match decision {
                Decision::ChooseCastMode { .. } => Some(Action::ChooseCastMode(mode)),
                Decision::ChooseTargets { .. } => {
                    aim.map(|aim| Action::ChooseTarget(Target::Object(aim)))
                }
                Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => Some(Action::Pass),
                _ => None,
            });
            assert!(state.stack.is_empty());
            assert_eq!(state.objects.get(card).zone, Zone::Battlefield);
        }

        fn text(state: &GameState) -> String {
            serde_json::to_string(state).unwrap()
        }

        /// `state` was edited, so its replay differs, and the game stops.
        fn stops(state: &GameState) {
            assert!(matches!(
                advance_until_decision(&mut reloaded(state)),
                Decision::Halted {
                    mechanic: engine::UnsupportedMechanic::InvalidEffectContinuation,
                    ..
                }
            ));
        }

        impl Question {
            /// The driver asks `by` to choose between exactly the two Flares.
            fn is_asked(&self, game: &mut GameState) {
                let Decision::ChooseEffectTargets {
                    player,
                    legal_targets,
                    can_finish,
                    ..
                } = advance_until_decision(game)
                else {
                    panic!("the owner puts the Auras in an order");
                };
                assert_eq!(player, self.by);
                assert!(!can_finish);
                assert_eq!(legal_targets.len(), 2);
                for flare in self.flares {
                    assert!(legal_targets.contains(&Target::Object(flare)));
                }
            }

            /// There is one payment, and each record of it agrees on the mark.
            fn check_payment(&self, game: &GameState, marked: bool) {
                let mut rows = game.stack.iter().filter(|row| row.source == self.source);
                let v4 = &rows.next().expect("it waits").v4;
                assert!(rows.next().is_none());
                let [paid] = v4.paid_cost_refs[..] else {
                    panic!("one payment");
                };
                assert_eq!((paid.object, paid.zone), (self.vigilante, Zone::Graveyard));
                assert_eq!(!paid.face_down_v1.is_empty(), marked);
                // Bombardment writes the payment down a second time.
                let second = v4.bombardment_lki_v1.0.map(|second| second.cost);
                let is_bombardment = game.objects.get(self.source).card_def == def(BOMBARDMENT);
                assert_eq!(second, is_bombardment.then_some(paid));
                let sacrifices = game.engine.event_history.iter().filter(|event| {
                    matches!(event, CommittedEvent::Sacrificed { object, .. }
                        if *object == self.vigilante)
                });
                assert_eq!(sacrifices.count(), 1, "it is paid only once");
            }

            /// Answers with each Flare first, in the live game and in its save,
            /// both after the driver asked again and right away. Each game is
            /// saved once more, plays on, and passes `check` at its end.
            fn both_orders(&self, marked: bool, check: impl Fn(&GameState)) {
                self.check_payment(&self.state, marked);
                let saved = reloaded(&self.state);
                assert_eq!(text(&saved), text(&self.state));
                assert_eq!(saved.state_hash(), self.state.state_hash());
                let [one, two] = self.flares;
                for (first, second) in [(one, two), (two, one)] {
                    for (game, asks) in [
                        (&self.state, true),
                        (&self.state, false),
                        (&saved, true),
                        (&saved, false),
                    ] {
                        let mut game = game.clone();
                        if asks {
                            self.is_asked(&mut game);
                        }
                        let answer = Action::ChooseEffectTarget(Target::Object(first));
                        engine::step(&mut game, answer).unwrap();
                        let decision = advance_until_decision(&mut game);
                        assert!(
                            matches!(decision, Decision::CastSpellOrPass { .. }),
                            "{decision:?}"
                        );
                        self.check_payment(&game, marked);
                        let yard = &game.players[self.by.index()].graveyard;
                        assert!(yard.ends_with(&[first, second]), "{yard:?}");
                        let again = reloaded(&game);
                        assert_eq!(text(&again), text(&game));
                        for mut game in [game, again] {
                            drive(&mut game, |state, decision| match decision {
                                Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => {
                                    Some(Action::Pass)
                                }
                                Decision::CastSpellOrPass { .. } => None,
                                // Cabal Therapy asks for a name.
                                Decision::ChooseEffectOption { .. } => {
                                    Some(Action::ChooseEffectOption(0))
                                }
                                other => panic!("unexpected choice: {other:?}"),
                            });
                            assert!(game.stack.is_empty());
                            assert_eq!(game.engine.halted, None);
                            check(&game);
                        }
                    }
                }
            }
        }

        /// Goblin Bombardment doesn't read the mana value, so its payment isn't
        /// marked, and a save from before #1622 is replayed to the same game.
        /// Such a save is modeled here: this version makes it, and writes no
        /// mark. All three cards are in registered Premodern decks. A face-up
        /// Vigilante is the unchanged neighbour.
        #[test]
        fn issue1622_an_older_save_goes_on_in_the_middle_of_a_graveyard_order() {
            for me in SEATS {
                for face_down in [true, false] {
                    let by = me.opponent();
                    let question = ask(me, by, BOMBARDMENT, face_down);
                    assert!(!text(&question.state).contains(WRITTEN));
                    let left = life(&question.state, by) - 1;
                    question.both_orders(false, |game| {
                        assert_eq!(life(game, by), left, "one damage");
                        let source = game.objects.get(question.source);
                        assert_eq!(source.zone, Zone::Battlefield);
                    });

                    // The comparison is as strict as before: a mark that the
                    // replay doesn't write stops the game.
                    let mut edited = question.state.clone();
                    let v4 = &mut edited.stack.last_mut().unwrap().v4;
                    v4.paid_cost_refs[0].face_down_v1 = FaceDownPaidV1(true);
                    let paid = v4.paid_cost_refs[0];
                    v4.bombardment_lki_v1.0.as_mut().unwrap().cost = paid;
                    stops(&edited);
                }
            }
        }

        /// The two other costs in registered Premodern decks that sacrifice any
        /// creature for something on the stack. Neither reads its mana value.
        /// Cabal Therapy is a sorcery, so there the Auras are the caster's own.
        #[test]
        fn issue1622_other_premodern_sacrifices_are_not_marked() {
            for me in SEATS {
                for face_down in [true, false] {
                    for (name, by, gained) in [(MARKET, me.opponent(), 1), (THERAPY, me, 0)] {
                        let question = ask(me, by, name, face_down);
                        assert!(!text(&question.state).contains(WRITTEN));
                        let expected = life(&question.state, me) + gained;
                        question.both_orders(false, |game| {
                            assert_eq!(life(game, me), expected, "{name}");
                        });
                    }
                }
            }
        }

        /// Reckoner's Bargain does read the mana value. Its mark is in the save
        /// too, and the replay writes the same one. This card is in no
        /// registered Premodern deck.
        #[test]
        fn issue1622_a_reader_keeps_its_mark_through_a_graveyard_order() {
            for me in SEATS {
                for face_down in [true, false] {
                    let question = ask(me, me.opponent(), BARGAIN, face_down);
                    assert_eq!(text(&question.state).contains(WRITTEN), face_down);
                    let printed =
                        crate::card_def::CARD_DEFS[usize::from(def(VIGILANTE))].mana_value;
                    let gained = if face_down { 0 } else { i32::from(printed) };
                    let expected = life(&question.state, me) + gained;
                    question.both_orders(face_down, |game| {
                        assert_eq!(life(game, me), expected);
                    });
                    if face_down {
                        stops(&unmarked(&question.state));
                    }
                }
            }
        }
    }
}
