//! Ward that Hexing Squelcher and Coppercoat Vanguard give other creatures,
//! beside an effect that removes all abilities (#1600). A creature loses the
//! ward of a source older than the removal and has that of a newer one (613.7).

use super::*;
use mtg_kernel::eternal_sideboard_s1g_v1::{alpine_name_options, alpine_option_name};

const SEATS: [PlayerId; 2] = [P0, P1];

/// A permanent that gives ward, and a creature without a trigger of its own
/// that gets it.
#[derive(Clone, Copy, Debug)]
struct Grant {
    source: &'static str,
    color: ManaColor,
    creature: &'static str,
    /// What the opponent loses by paying for one ward.
    life: i32,
}

const SQUELCHER: Grant = Grant {
    source: "Hexing Squelcher",
    color: ManaColor::R,
    creature: "Llanowar Elves",
    life: 2,
};
const VANGUARD: Grant = Grant {
    source: "Coppercoat Vanguard",
    color: ManaColor::W,
    creature: "Mother of Runes",
    life: 0,
};
const GRANTS: [Grant; 2] = [SQUELCHER, VANGUARD];

/// What a Lightning Bolt from the opponent meets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Met {
    wards: usize,
    life_paid: i32,
}

const NO_WARD: Met = Met {
    wards: 0,
    life_paid: 0,
};

fn one_ward(grant: Grant) -> Met {
    Met {
        wards: 1,
        life_paid: grant.life,
    }
}

/// `me` in their first main phase with priority.
fn main_phase(me: PlayerId) -> GameState {
    let mut state = islands();
    state.active_player = me;
    state.priority_player = me;
    state
}

/// `player` casts `name` from hand with exactly this mana, and it resolves.
fn enter(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    colored: &[ManaColor],
    generic: u8,
    targets: &[Target],
) -> ObjectId {
    let object = put(state, player, name, Zone::Hand);
    pool(state, player, colored, generic);
    cast(state, object, targets);
    settled(state);
    object
}

fn enter_source(state: &mut GameState, player: PlayerId, grant: Grant) -> ObjectId {
    let source = enter(state, player, grant.source, &[grant.color], 1, &[]);
    assert_eq!(zone(state, source), Zone::Battlefield);
    source
}

fn scream(state: &mut GameState, player: PlayerId, host: ObjectId) -> ObjectId {
    let host = [Target::Object(host)];
    let aura = enter(state, player, "Unable to Scream", &[ManaColor::U], 0, &host);
    assert_eq!(zone(state, aura), Zone::Battlefield);
    aura
}

/// `me` manifests `name` with Abhorrent Oculus in the opponent's upkeep, and
/// the game plays on to `me`'s next main phase.
fn manifest(state: &mut GameState, me: PlayerId, name: &str) -> ObjectId {
    put(state, me, "Abhorrent Oculus", Zone::Battlefield);
    // Both cards manifest dread looks at have that name.
    for _ in 0..2 {
        let card = put(state, me, name, Zone::Hand);
        state.players[me.index()].hand.retain(|&held| held != card);
        state.objects.get_mut(card).zone = Zone::Library;
        state.players[me.index()].library.insert(0, card);
    }
    play_to(state, me.opponent(), Step::Main1, me.opponent());
    play_to(state, me, Step::Main1, me);
    let hidden = state.players[me.index()]
        .battlefield
        .iter()
        .copied()
        .find(|&object| state.objects.get(object).v4.face_down_v1.is_some())
        .expect("Abhorrent Oculus manifested one");
    assert_eq!(state.objects.get(hidden).card_def, id(name));
    hidden
}

fn is_creature(state: &GameState, object: ObjectId) -> bool {
    engine::object_has_type(state, object, CardType::Creature)
}

/// Settles, choosing `target` wherever it is legal and paying for each ward.
fn settle_onto(state: &mut GameState, target: Target) {
    settle_with(state, |_, decision| match decision {
        Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&target) => {
            Action::ChooseTarget(target)
        }
        Decision::ChooseEffectBoolean { .. } => Action::ChooseEffectBoolean(true),
        other => first_answer(other),
    });
}

/// Plays on until `stop` holds before a decision. Nobody attacks.
fn play_until(state: &mut GameState, stop: impl Fn(&GameState) -> bool) {
    for _ in 0..400 {
        let decision = next(state);
        if stop(state) {
            return;
        }
        let action = match decision {
            Decision::CastSpellOrPass { .. } => Action::Pass,
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            other => first_answer(other),
        };
        act(state, action);
    }
    panic!("condition never held");
}

/// Plays on to a step of `active`'s turn in which `player` has priority.
fn play_to(state: &mut GameState, active: PlayerId, step: Step, player: PlayerId) {
    play_until(state, |state| {
        state.active_player == active && state.step == step && state.priority_player == player
    });
}

/// An opponent of `target`'s controller casts Lightning Bolt at it in a copy
/// of the game and pays for every ward, so that each ward asks. The Bolt
/// always resolves. A reload of the save must meet the same.
fn bolt(state: &GameState, target: ObjectId) -> Met {
    let me = state.objects.get(target).controller;
    let them = me.opponent();
    let run = |mut state: GameState| {
        let bolt = put(&mut state, them, "Lightning Bolt", Zone::Hand);
        let Decision::CastSpellOrPass { player, .. } = next(&mut state) else {
            panic!("expected priority");
        };
        if player != them {
            act(&mut state, Action::Pass);
        }
        pool(&mut state, them, &[ManaColor::R], 4);
        let life = state.players[them.index()].life;
        cast(&mut state, bolt, &[Target::Object(target)]);
        let mut wards = 0;
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseEffectBoolean { player, .. } => {
                assert_eq!(player, them, "the targeting player pays");
                wards += 1;
                Action::ChooseEffectBoolean(true)
            }
            other => panic!("unexpected choice: {other:?}"),
        });
        assert_eq!(zone(&state, target), Zone::Graveyard, "the Bolt resolved");
        Met {
            wards,
            life_paid: life - state.players[them.index()].life,
        }
    };
    let reloaded: GameState = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(state.state_hash(), reloaded.state_hash());
    let met = run(state.clone());
    assert_eq!(run(reloaded), met, "after a reload");
    met
}

/// `attacker`'s Azure Beastbinder attacks in this turn and takes the abilities
/// of `target` until `attacker`'s next turn. Any ward is paid for.
fn bind(state: &mut GameState, attacker: PlayerId, target: ObjectId) {
    let binder = put(state, attacker, "Azure Beastbinder", Zone::Battlefield);
    play_until(state, |state| {
        state.active_player == attacker && state.step == Step::DeclareAttackers
    });
    act(state, Action::DeclareAttackers(vec![binder]));
    if let Decision::ChooseAttackTarget { .. } = next(state) {
        let defender = Target::Player(attacker.opponent());
        act(state, Action::ChooseAttackTarget(defender));
    }
    pool(state, attacker, &[], 1);
    settle_onto(state, Target::Object(target));
}

// ---- The order of the grant and the removal --------------------------------------

#[test]
fn issue1600_a_later_removal_takes_the_granted_ward() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            enter_source(&mut state, me, grant);
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
            scream(&mut state, me, creature);
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
            // Coppercoat Vanguard's +1/+0 is no ability of the creature.
            let bonus = i32::from(grant.source == VANGUARD.source);
            assert_eq!(engine::effective_power(&state, creature), bonus);
            assert_eq!(engine::effective_toughness(&state, creature), 2);
        }
    }
}

#[test]
fn issue1600_a_source_that_entered_after_the_removal_gives_ward() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            scream(&mut state, me, creature);
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
            enter_source(&mut state, me, grant);
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
        }
    }
}

/// The creature has no attachment here and no trigger of its own.
#[test]
fn issue1600_a_removal_without_an_aura_takes_only_the_older_ward() {
    for me in SEATS {
        for grant in GRANTS {
            let them = me.opponent();
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            enter_source(&mut state, me, grant);
            bind(&mut state, them, creature);
            assert!(state.objects.get(creature).attachments.is_empty());
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
            // The effect lasts until the attacker's next turn.
            play_to(&mut state, me, Step::Main1, me);
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
            enter_source(&mut state, me, grant);
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
            // It ends, and both sources give ward.
            play_to(&mut state, them, Step::Main1, them);
            let both = Met {
                wards: 2,
                life_paid: 2 * grant.life,
            };
            assert_eq!(bolt(&state, creature), both, "{me:?} {grant:?}");
        }
    }
}

#[test]
fn issue1600_the_granted_ward_returns_when_the_removal_ends() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            enter_source(&mut state, me, grant);
            let aura = scream(&mut state, me, creature);
            let aura = [Target::Object(aura)];
            enter(&mut state, me, "Disenchant", &[ManaColor::W], 1, &aura);
            assert!(state.objects.get(creature).attachments.is_empty());
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
        }
    }
}

/// Hexing Squelcher and Coppercoat Vanguard, one before the removal and one
/// after it: only the newer one gives ward.
#[test]
fn issue1600_of_two_different_sources_only_the_newer_gives_ward() {
    for me in SEATS {
        for (older, newer) in [(SQUELCHER, VANGUARD), (VANGUARD, SQUELCHER)] {
            let mut state = main_phase(me);
            let creature = put(&mut state, me, VANGUARD.creature, Zone::Battlefield);
            enter_source(&mut state, me, older);
            scream(&mut state, me, creature);
            enter_source(&mut state, me, newer);
            assert_eq!(bolt(&state, creature), one_ward(newer), "{me:?} {newer:?}");
        }
    }
}

#[test]
fn issue1600_a_removal_leaves_another_creature_its_ward() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            let other = put(&mut state, me, grant.creature, Zone::Battlefield);
            enter_source(&mut state, me, grant);
            scream(&mut state, me, other);
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
        }
    }
}

#[test]
fn issue1600_a_source_without_its_abilities_gives_no_ward() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            let source = enter_source(&mut state, me, grant);
            scream(&mut state, me, source);
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
        }
    }
}

// ---- Tishana's Tidebinder and phasing --------------------------------------------

/// `player` puts Talon Gates of Madara onto the battlefield from hand, and it
/// phases `target` out.
fn phase_out(state: &mut GameState, player: PlayerId, target: ObjectId) {
    let gates = put(state, player, "Talon Gates of Madara", Zone::Hand);
    pool(state, player, &[], 4);
    activate(state, gates, 0, &[]);
    settle_onto(state, Target::Object(target));
    assert!(!in_play(state, target), "phased out");
}

fn in_play(state: &GameState, object: ObjectId) -> bool {
    SEATS
        .iter()
        .any(|seat| state.players[seat.index()].battlefield.contains(&object))
}

/// Phasing out ends the Tidebinder's effect for good (702.26f, #1214), so the
/// granted ward comes back and stays when the Tidebinder returns.
#[test]
fn issue1600_the_granted_ward_returns_when_the_tidebinder_phases_out() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let officer = put(&mut state, me, "Recruitment Officer", Zone::Battlefield);
            enter_source(&mut state, me, grant);
            pool(&mut state, me, &[ManaColor::W], 3);
            activate(&mut state, officer, 0, &[]);
            let ability = state.stack.last().unwrap().v4.stack_item_id;
            let tidebinder = put(&mut state, me, "Tishana's Tidebinder", Zone::Hand);
            pool(&mut state, me, &[ManaColor::U], 2);
            cast(&mut state, tidebinder, &[]);
            settle_onto(&mut state, Target::StackItem(ability));
            assert_eq!(bolt(&state, officer), NO_WARD, "{me:?} {grant:?}");
            phase_out(&mut state, me, tidebinder);
            assert_eq!(bolt(&state, officer), one_ward(grant), "{me:?} {grant:?}");
            play_to(&mut state, me.opponent(), Step::Main1, me.opponent());
            play_to(&mut state, me, Step::Main1, me);
            assert!(in_play(&state, tidebinder), "phased in");
            assert_eq!(bolt(&state, officer), one_ward(grant), "{me:?} {grant:?}");
        }
    }
}

// ---- Dress Down and a source that is no creature -----------------------------------

/// `me` controls a source under Swift Reconfiguration: an artifact, no longer
/// a creature, that keeps its abilities under Dress Down.
fn reconfigured_source(state: &mut GameState, me: PlayerId, grant: Grant) -> ObjectId {
    let source = enter_source(state, me, grant);
    let host = [Target::Object(source)];
    enter(
        state,
        me,
        "Swift Reconfiguration",
        &[ManaColor::W],
        0,
        &host,
    );
    assert!(!is_creature(state, source));
    source
}

fn dress_down(state: &mut GameState, me: PlayerId) -> ObjectId {
    let dress = enter(state, me, "Dress Down", &[ManaColor::U], 1, &[]);
    assert_eq!(zone(state, dress), Zone::Battlefield);
    dress
}

#[test]
fn issue1600_dress_down_takes_only_the_ward_of_an_older_source() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            reconfigured_source(&mut state, me, grant);
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
            dress_down(&mut state, me);
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");

            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            dress_down(&mut state, me);
            reconfigured_source(&mut state, me, grant);
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
        }
    }
}

/// Liquimetal Coating makes Dress Down an artifact, and Oko turns it into an
/// Elk without abilities. It removes nothing any more (#1603).
#[test]
fn issue1600_a_dress_down_without_its_ability_leaves_the_granted_ward() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            let coating = put(&mut state, me, "Liquimetal Coating", Zone::Battlefield);
            reconfigured_source(&mut state, me, grant);
            let dress = dress_down(&mut state, me);
            activate(&mut state, coating, 0, &[Target::Object(dress)]);
            settled(&mut state);
            let colors = [ManaColor::G, ManaColor::U];
            let oko = enter(&mut state, me, "Oko, Thief of Crowns", &colors, 1, &[]);
            activate(&mut state, oko, 1, &[Target::Object(dress)]);
            settled(&mut state);
            assert!(engine::has_effective_subtype(&state, dress, Subtype::Elk));
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
            // A later removal still counts.
            scream(&mut state, me, creature);
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
        }
    }
}

/// Opalescence makes two Dress Downs creatures. The older one applies first
/// and takes the ability of the newer one, so a source between them still
/// gives ward (613.7, 613.8b).
#[test]
fn issue1600_two_animated_dress_downs_leave_the_ward_of_a_source_between_them() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            dress_down(&mut state, me);
            reconfigured_source(&mut state, me, grant);
            let newer = dress_down(&mut state, me);
            let white = [ManaColor::W, ManaColor::W];
            enter(&mut state, me, "Opalescence", &white, 2, &[]);
            assert!(is_creature(&state, newer));
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
        }
    }
}

// ---- An Aura that no longer removes abilities ----------------------------------------

/// Liquimetal Coating and Karn turn Unable to Scream into a creature. An Aura
/// that is a creature can't enchant anything (303.4d), so the ward is back.
#[test]
fn issue1600_unable_to_scream_as_a_creature_leaves_the_granted_ward() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            let coating = put(&mut state, me, "Liquimetal Coating", Zone::Battlefield);
            enter_source(&mut state, me, grant);
            let aura = scream(&mut state, me, creature);
            let karn = enter(&mut state, me, "Karn, the Great Creator", &[], 4, &[]);
            activate(&mut state, coating, 0, &[Target::Object(aura)]);
            settled(&mut state);
            activate(&mut state, karn, 0, &[Target::Object(aura)]);
            settled(&mut state);
            // It should be in the graveyard, but today it stays attached.
            assert!(zone(&state, aura) == Zone::Graveyard || is_creature(&state, aura));
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
            // Karn's effect ends, which doesn't bring the Aura back.
            play_to(&mut state, me.opponent(), Step::Main1, me.opponent());
            play_to(&mut state, me, Step::Main1, me);
            assert!(!is_creature(&state, aura));
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
        }
    }
}

/// Azure Beastbinder takes the ability of Witness Protection, an artifact this
/// turn. The Elves have their abilities again, and the granted ward.
#[test]
fn issue1600_witness_protection_without_its_ability_leaves_the_granted_ward() {
    for me in SEATS {
        let them = me.opponent();
        let mut state = main_phase(me);
        let elves = put(&mut state, me, SQUELCHER.creature, Zone::Battlefield);
        let coating = put(&mut state, me, "Liquimetal Coating", Zone::Battlefield);
        enter_source(&mut state, me, SQUELCHER);
        let host = [Target::Object(elves)];
        let blue = [ManaColor::U];
        let aura = enter(&mut state, me, "Witness Protection", &blue, 0, &host);
        assert!(state.objects.get(elves).attachments.contains(&aura));
        play_to(&mut state, them, Step::Main1, me);
        activate(&mut state, coating, 0, &[Target::Object(aura)]);
        settled(&mut state);
        bind(&mut state, them, aura);
        assert_eq!(bolt(&state, elves), one_ward(SQUELCHER), "{me:?}");
        // Without "enchant creature" it can't stay attached either, so the
        // end of that effect changes nothing.
        play_to(&mut state, me, Step::Main1, me);
        play_to(&mut state, them, Step::Main1, them);
        assert_eq!(bolt(&state, elves), one_ward(SQUELCHER), "{me:?}");
    }
}

/// Azure Beastbinder takes the abilities of an Equipment. That says nothing
/// about Unable to Scream on the same creature.
#[test]
fn issue1600_an_equipment_without_abilities_doesnt_hide_a_removal() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            let equipment = put(&mut state, me, "Shadowspear", Zone::Battlefield);
            enter_source(&mut state, me, grant);
            pool(&mut state, me, &[], 2);
            activate(&mut state, equipment, 1, &[Target::Object(creature)]);
            settled(&mut state);
            bind(&mut state, me.opponent(), equipment);
            assert!(state.objects.get(creature).attachments.contains(&equipment));
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
            play_to(&mut state, me, Step::Main1, me);
            scream(&mut state, me, creature);
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
        }
    }
}

// ---- Timestamps the engine doesn't have ------------------------------------------------

/// A permanent gets a new timestamp when it turns face up (613.7f), so a
/// manifested source that turns up after the removal gives ward (#1541). One
/// that turned up before it doesn't.
#[test]
fn issue1600_a_source_turned_face_up_gives_ward_only_after_the_removal() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            let source = manifest(&mut state, me, grant.source);
            let turn_up = |state: &mut GameState| {
                pool(state, me, &[grant.color], 1);
                assert!(activatable(state, source, 255));
                act(state, Action::ActivateAbility(source, 255));
                assert!(state.objects.get(source).v4.face_down_v1.is_none());
            };
            let mut before = state.clone();
            turn_up(&mut before);
            assert_eq!(bolt(&before, creature), one_ward(grant), "{me:?} {grant:?}");
            scream(&mut before, me, creature);
            assert_eq!(bolt(&before, creature), NO_WARD, "{me:?} {grant:?}");

            scream(&mut state, me, creature);
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
            turn_up(&mut state);
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
        }
    }
}

/// `me` controls a creature, Sol Ring and a source under Unable to Scream,
/// which can still be copied but gives no ward itself. All are older than what
/// follows. Returns the creature, the Ring and the source.
fn copy_scene(state: &mut GameState, me: PlayerId, grant: Grant) -> [ObjectId; 3] {
    let creature = put(state, me, grant.creature, Zone::Battlefield);
    let ring = enter(state, me, "Sol Ring", &[], 1, &[]);
    let source = enter_source(state, me, grant);
    scream(state, me, source);
    assert_eq!(bolt(state, creature), NO_WARD, "{me:?} {grant:?}");
    [creature, ring, source]
}

/// `me` casts Saheeli, whose -2 turns `artifact` into a copy of `model`.
fn saheeli_copies(state: &mut GameState, me: PlayerId, artifact: ObjectId, model: ObjectId) {
    let colors = [ManaColor::U, ManaColor::R];
    let saheeli = enter(state, me, "Saheeli, Sublime Artificer", &colors, 1, &[]);
    let targets = [Target::Object(artifact), Target::Object(model)];
    activate(state, saheeli, 0, &targets);
    settled(state);
    let name = engine::effective_name(state, model);
    assert_eq!(engine::effective_name(state, artifact), name);
}

/// `me` casts Phantasmal Image, which enters as a copy of `model`.
fn image_of(state: &mut GameState, me: PlayerId, model: ObjectId) -> ObjectId {
    let mut creatures = SEATS
        .iter()
        .flat_map(|seat| state.players[seat.index()].battlefield.iter().copied())
        .filter(|&object| is_creature(state, object));
    let place = creatures.position(|object| object == model);
    let option = u16::try_from(place.unwrap() + 1).unwrap();
    let image = put(state, me, "Phantasmal Image", Zone::Hand);
    pool(state, me, &[ManaColor::U], 1);
    cast(state, image, &[]);
    settle_with(state, |_, decision| match decision {
        Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(option),
        other => panic!("unexpected choice: {other:?}"),
    });
    let name = engine::effective_name(state, model);
    assert_eq!(engine::effective_name(state, image), name);
    image
}

/// Saheeli's copy effect gives Sol Ring the ability that grants ward. This
/// reads 613.7a so that the grant has the later timestamp of that effect; the
/// engine only knows when Sol Ring entered.
#[test]
fn issue1600_a_source_copied_after_the_removal_gives_ward() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let [creature, ring, source] = copy_scene(&mut state, me, grant);
            scream(&mut state, me, creature);
            saheeli_copies(&mut state, me, ring, source);
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
            // Coppercoat Vanguard's +1/+0 comes from the source and the copy:
            // the source lost the ability that gives it.
            let bonus = i32::from(grant.source == VANGUARD.source);
            assert_eq!(engine::effective_power(&state, creature), bonus);
            // The copy lasts until end of turn.
            play_to(&mut state, me.opponent(), Step::Main1, me.opponent());
            assert_eq!(engine::effective_name(&state, ring), "Sol Ring");
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
            assert_eq!(engine::effective_power(&state, creature), 0);
        }
    }
}

#[test]
fn issue1600_a_source_copied_before_the_removal_gives_no_ward() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let [creature, ring, source] = copy_scene(&mut state, me, grant);
            saheeli_copies(&mut state, me, ring, source);
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
            scream(&mut state, me, creature);
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
            let bonus = i32::from(grant.source == VANGUARD.source);
            assert_eq!(engine::effective_power(&state, creature), bonus);
        }
    }
}

/// A permanent that entered as a copy has had the ability since it entered,
/// and the engine knows when that was.
#[test]
fn issue1600_a_source_that_entered_as_a_copy_counts_from_its_entry() {
    for me in SEATS {
        for grant in GRANTS {
            for before in [true, false] {
                let mut state = main_phase(me);
                let [creature, _, source] = copy_scene(&mut state, me, grant);
                if before {
                    image_of(&mut state, me, source);
                    assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
                    scream(&mut state, me, creature);
                    assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
                } else {
                    scream(&mut state, me, creature);
                    image_of(&mut state, me, source);
                    assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
                }
                let bonus = i32::from(grant.source == VANGUARD.source);
                assert_eq!(engine::effective_power(&state, creature), bonus);
            }
        }
    }
}

/// Absorbing Man copies in the first main phase of its controller.
#[test]
fn issue1600_absorbing_man_counts_from_its_copy() {
    for me in SEATS {
        for grant in GRANTS {
            for before in [true, false] {
                let mut state = main_phase(me);
                let [creature, _, source] = copy_scene(&mut state, me, grant);
                let man = put(&mut state, me, "Absorbing Man", Zone::Hand);
                event::propose_and_commit(
                    &mut state,
                    ProposedEvent::zone_change(man, Zone::Battlefield),
                );
                settled(&mut state);
                if !before {
                    scream(&mut state, me, creature);
                }
                play_to(&mut state, me.opponent(), Step::Main1, me.opponent());
                play_until(&mut state, |state| {
                    state.active_player == me && state.step == Step::Main1
                });
                settle_onto(&mut state, Target::Object(source));
                assert_eq!(state.objects.get(man).card_def, id(grant.source));
                assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
                if before {
                    scream(&mut state, me, creature);
                    assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
                }
            }
        }
    }
}

/// The game doesn't record when Shifting Woodland became a copy, only that it
/// entered before the removal. It keeps the ward it gives today.
#[test]
fn issue1600_a_woodland_copied_after_the_removal_gives_ward() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            let woodland = put(&mut state, me, "Shifting Woodland", Zone::Hand);
            act(&mut state, Action::PlayLand(woodland));
            settled(&mut state);
            scream(&mut state, me, creature);
            let card = put(&mut state, me, grant.source, Zone::Graveyard);
            for name in ["Lightning Bolt", "Sol Ring", "Island"] {
                put(&mut state, me, name, Zone::Graveyard);
            }
            pool(&mut state, me, &[ManaColor::G, ManaColor::G], 2);
            activate(&mut state, woodland, 0, &[Target::Object(card)]);
            settled(&mut state);
            assert_eq!(engine::effective_name(&state, woodland), grant.source);
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
        }
    }
}

/// The Wondrous Wasp's effect ends for good when it phases out in the end step
/// before its controller's turn, although `main` lets it come back (#1502).
#[test]
fn issue1600_the_wasp_takes_the_granted_ward_until_it_phases_out() {
    for me in SEATS {
        for grant in GRANTS {
            let them = me.opponent();
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            enter_source(&mut state, me, grant);
            play_to(&mut state, them, Step::Main1, them);
            let wasp = put(&mut state, them, "The Wondrous Wasp", Zone::Hand);
            pool(&mut state, them, &[ManaColor::U], 2);
            cast(&mut state, wasp, &[]);
            settle_onto(&mut state, Target::Object(creature));
            assert!(state.objects.get(creature).tapped, "the Wasp's trigger");
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
            play_to(&mut state, me, Step::End, me);
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
            phase_out(&mut state, me, wasp);
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
            play_to(&mut state, them, Step::Main1, them);
            assert!(in_play(&state, wasp), "phased in");
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
        }
    }
}

/// Oko's Elk has lost all abilities, so it only has the ward of a newer source.
#[test]
fn issue1600_okos_elk_has_only_the_ward_of_a_newer_source() {
    for me in SEATS {
        let mut state = main_phase(me);
        let elves = put(&mut state, me, SQUELCHER.creature, Zone::Battlefield);
        enter_source(&mut state, me, SQUELCHER);
        elk(&mut state, me, elves);
        assert_eq!(bolt(&state, elves), NO_WARD, "{me:?}");
        enter_source(&mut state, me, SQUELCHER);
        assert_eq!(bolt(&state, elves), one_ward(SQUELCHER), "{me:?}");
    }
}

/// `me` casts Oko, who turns `target` into an Elk without abilities.
fn elk(state: &mut GameState, me: PlayerId, target: ObjectId) {
    let colors = [ManaColor::G, ManaColor::U];
    let oko = enter(state, me, "Oko, Thief of Crowns", &colors, 1, &[]);
    activate(state, oko, 1, &[Target::Object(target)]);
    settled(state);
    assert!(engine::has_effective_subtype(state, target, Subtype::Elk));
}

// ---- Removals that don't count ----------------------------------------------------------

/// The opponent sees the same face-down creature, so both games must ask for
/// the same.
#[test]
fn issue1600_dress_down_tells_nothing_about_a_face_down_creature() {
    for me in SEATS {
        for hidden in ["Llanowar Elves", "Island"] {
            let mut state = main_phase(me);
            reconfigured_source(&mut state, me, SQUELCHER);
            let creature = manifest(&mut state, me, hidden);
            assert_eq!(bolt(&state, creature), one_ward(SQUELCHER), "{hidden}");
            dress_down(&mut state, me);
            assert_eq!(bolt(&state, creature), one_ward(SQUELCHER), "{hidden}");
        }
    }
}

/// The hidden card changes nothing, neither while the face-up Dress Down takes
/// the ward nor when it is a creature and no longer counts.
#[test]
fn issue1600_a_face_down_dress_down_tells_nothing_about_itself() {
    for me in SEATS {
        for grant in GRANTS {
            for hidden in ["Dress Down", "Island"] {
                let mut state = main_phase(me);
                let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
                reconfigured_source(&mut state, me, grant);
                manifest(&mut state, me, hidden);
                assert_eq!(
                    bolt(&state, creature),
                    one_ward(grant),
                    "{hidden} {grant:?}"
                );
                let dress = dress_down(&mut state, me);
                assert_eq!(bolt(&state, creature), NO_WARD, "{hidden} {grant:?}");
                let white = [ManaColor::W, ManaColor::W];
                enter(&mut state, me, "Opalescence", &white, 2, &[]);
                assert!(is_creature(&state, dress));
                assert_eq!(
                    bolt(&state, creature),
                    one_ward(grant),
                    "{hidden} {grant:?}"
                );
            }
        }
    }
}

/// Oko's Elk is no land any more, so an Alpine Moon that names it takes
/// nothing from it.
#[test]
fn issue1600_alpine_moon_leaves_the_ward_of_a_land_that_became_an_elk() {
    for me in SEATS {
        let them = me.opponent();
        let mut state = main_phase(me);
        let arbor = put(&mut state, me, "Dryad Arbor", Zone::Battlefield);
        elk(&mut state, me, arbor);
        enter_source(&mut state, me, SQUELCHER);
        play_to(&mut state, them, Step::Main1, them);
        let moon = put(&mut state, them, "Alpine Moon", Zone::Hand);
        pool(&mut state, them, &[ManaColor::R], 0);
        cast(&mut state, moon, &[]);
        let named = (0..alpine_name_options().len())
            .map(|option| u16::try_from(option).unwrap())
            .find(|&option| alpine_option_name(option) == Some("Dryad Arbor"))
            .unwrap();
        settle_with(&mut state, |_, decision| match decision {
            Decision::ChooseEffectOption { source, .. } if source == moon => {
                Action::ChooseEffectOption(named)
            }
            other => panic!("unexpected choice: {other:?}"),
        });
        assert_eq!(zone(&state, moon), Zone::Battlefield);
        assert!(!engine::object_has_type(&state, arbor, CardType::Land));
        assert_eq!(bolt(&state, arbor), one_ward(SQUELCHER), "{me:?}");
    }
}

/// Parallax Wave returns a source and a Dress Down together. The opponent's
/// Dress Down is older, because it is the opponent's turn (613.7m), but the
/// game puts them in the order of their exile.
#[test]
fn issue1600_a_dress_down_that_returned_with_the_source_leaves_its_ward() {
    for me in SEATS {
        for grant in GRANTS {
            let them = me.opponent();
            let mut state = main_phase(them);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            let source = put(&mut state, me, grant.source, Zone::Battlefield);
            let coating = put(&mut state, them, "Liquimetal Coating", Zone::Battlefield);
            let white = [ManaColor::W, ManaColor::W];
            let wave = enter(&mut state, them, "Parallax Wave", &white, 2, &[]);
            let karn = enter(&mut state, them, "Karn, the Great Creator", &[], 4, &[]);
            activate(&mut state, wave, 0, &[Target::Object(source)]);
            settle_onto(&mut state, Target::Object(source));
            assert_eq!(zone(&state, source), Zone::Exile);
            let dress = dress_down(&mut state, them);
            for (permanent, target) in [(coating, dress), (karn, dress), (wave, dress)] {
                activate(&mut state, permanent, 0, &[Target::Object(target)]);
                settled(&mut state);
            }
            assert_eq!(zone(&state, dress), Zone::Exile);
            let wave = [Target::Object(wave)];
            enter(&mut state, them, "Disenchant", &[ManaColor::W], 1, &wave);
            for card in [source, dress] {
                assert_eq!(zone(&state, card), Zone::Battlefield, "returned");
            }
            assert_eq!(
                bolt(&state, creature),
                NO_WARD,
                "the source lost its ability"
            );
            play_to(&mut state, them, Step::Main1, me);
            let host = [Target::Object(source)];
            let white = [ManaColor::W];
            enter(&mut state, me, "Swift Reconfiguration", &white, 0, &host);
            assert!(!is_creature(&state, source));
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
        }
    }
}

/// Day of Black Sun lasts until end of turn. In the first turn of a round, its
/// record still matches in the second. `popular_` in the name selects this
/// test in the CI job that has the card.
#[cfg(feature = "popular-202612-fixtures")]
#[test]
fn issue1600_popular_day_of_black_sun_leaves_the_ward_on_the_next_turn() {
    for me in SEATS {
        for grant in GRANTS {
            let them = me.opponent();
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            let hollow = put(&mut state, me, "Yavimaya Hollow", Zone::Battlefield);
            enter_source(&mut state, me, grant);
            pool(&mut state, me, &[ManaColor::G], 0);
            activate(&mut state, hollow, 0, &[Target::Object(creature)]);
            settled(&mut state);
            let sun = put(&mut state, me, "Day of Black Sun", Zone::Hand);
            pool(&mut state, me, &[ManaColor::B, ManaColor::B], 1);
            cast(&mut state, sun, &[]);
            act(&mut state, Action::ChooseEffectOption(1));
            settled(&mut state);
            assert_eq!(zone(&state, sun), Zone::Graveyard);
            assert_eq!(zone(&state, creature), Zone::Battlefield, "regenerated");
            assert!(state.objects.get(creature).tapped);
            play_to(&mut state, them, Step::Main1, them);
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
        }
    }
}
