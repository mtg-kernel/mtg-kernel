//! A sacrificed face-down permanent had mana value 0 (708.2a). An ability or
//! spell that waits for that number must keep it through a save, and through
//! an export and import for either player (#1622).
use super::*;
use crate::engine::CastMode;
use crate::policy_observation_v6::tests::put;
use crate::state::{FaceDownPaidV1, PaidCostRefV4, Step};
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

/// A copy of the spell gains no life for the face-down permanent either.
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

/// Every other payment keeps its bytes and its hash. A face-down one says so
/// with one more field, which an older version ignores.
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

/// A cost sacrifices or exiles the permanent, which puts it into a graveyard
/// or exile. A save that marks a payment anywhere else is refused. Only the
/// record itself counts, not where the card is now.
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

/// `card` is in the graveyard. Agatha's Soul Cauldron exiles it and lends its
/// ability to `host`, which gets the +1/+1 counter from the Cauldron's trigger.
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
    use super::*;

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
        let mut attacked = false;
        drive(&mut state, |_, decision| match decision {
            Decision::DeclareAttackers { .. } => {
                attacked = true;
                Some(Action::DeclareAttackers(attackers.clone()))
            }
            Decision::CastSpellOrPass { player, .. } if attacked && *player == me => None,
            Decision::CastSpellOrPass { .. } => Some(Action::Pass),
            other => panic!("unexpected choice: {other:?}"),
        });
        float(&mut state, me.opponent(), &[(ManaColor::R, 1)]);
        act(&mut state, Action::ActivateAbility(attackers[0], 0)).unwrap();
        pay_for_ability(&mut state, ring, me.opponent());
        assert_eq!(!payment(&state).face_down_v1.is_empty(), face_down);
        (state, lists, ring)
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
}
