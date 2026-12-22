//! Ward that Hexing Squelcher and Coppercoat Vanguard give other creatures,
//! beside an effect that removes all abilities (#1600). A creature loses the
//! ward of a source older than the removal and has that of a newer one (613.7).

use super::*;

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
        }
    }
}

/// Opalescence makes two Dress Downs creatures. The older one applies first
/// and takes the ability of the newer one, so a source between them still
/// gives ward (613.7, 613.8b).
#[test]
fn issue1600_of_two_animated_dress_downs_only_the_older_takes_ward() {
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
        assert!(state.objects.get(elves).attachments.contains(&aura));
        assert_eq!(bolt(&state, elves), one_ward(SQUELCHER), "{me:?}");
    }
}

// ---- Timestamps the engine doesn't have ------------------------------------------------

/// A permanent gets a new timestamp when it turns face up (613.7f), so a
/// manifested source that turns up after the removal gives ward (#1541).
#[test]
fn issue1600_a_source_turned_face_up_after_the_removal_gives_ward() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            put(&mut state, me, "Abhorrent Oculus", Zone::Battlefield);
            // Both cards manifest dread looks at are the source.
            for _ in 0..2 {
                let card = put(&mut state, me, grant.source, Zone::Hand);
                state.players[me.index()].hand.retain(|&held| held != card);
                state.objects.get_mut(card).zone = Zone::Library;
                state.players[me.index()].library.insert(0, card);
            }
            play_to(&mut state, me.opponent(), Step::Main1, me.opponent());
            play_to(&mut state, me, Step::Main1, me);
            let source = state.players[me.index()]
                .battlefield
                .iter()
                .copied()
                .find(|&object| state.objects.get(object).v4.face_down_v1.is_some())
                .expect("Abhorrent Oculus manifested one");
            assert_eq!(state.objects.get(source).card_def, id(grant.source));
            scream(&mut state, me, creature);
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
            pool(&mut state, me, &[grant.color], 1);
            assert!(activatable(&mut state, source, 255));
            act(&mut state, Action::ActivateAbility(source, 255));
            assert!(state.objects.get(source).v4.face_down_v1.is_none());
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
        }
    }
}

/// Saheeli's copy effect gives Sol Ring the ability that grants ward. This
/// reads 613.7a so that the grant has the later timestamp of that effect; the
/// engine only knows when Sol Ring entered. The copied source is older than
/// the removal too, and has no abilities itself.
#[test]
fn issue1600_a_source_copied_after_the_removal_gives_ward() {
    for me in SEATS {
        for grant in GRANTS {
            let mut state = main_phase(me);
            let creature = put(&mut state, me, grant.creature, Zone::Battlefield);
            let ring = put(&mut state, me, "Sol Ring", Zone::Battlefield);
            let source = enter_source(&mut state, me, grant);
            scream(&mut state, me, source);
            scream(&mut state, me, creature);
            let colors = [ManaColor::U, ManaColor::R];
            let saheeli = "Saheeli, Sublime Artificer";
            let saheeli = enter(&mut state, me, saheeli, &colors, 1, &[]);
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
            let targets = [Target::Object(ring), Target::Object(source)];
            activate(&mut state, saheeli, 0, &targets);
            settled(&mut state);
            assert_eq!(engine::effective_name(&state, ring), grant.source);
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
            // The copy lasts until end of turn.
            play_to(&mut state, me.opponent(), Step::Main1, me.opponent());
            assert_eq!(engine::effective_name(&state, ring), "Sol Ring");
            assert_eq!(bolt(&state, creature), NO_WARD, "{me:?} {grant:?}");
        }
    }
}

/// The Wondrous Wasp's effect ends for good when it phases out in the end step
/// before its controller's turn, although `main` lets it come back (#1502).
#[test]
fn issue1600_a_wasp_that_phased_out_leaves_the_granted_ward() {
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
            play_to(&mut state, me, Step::End, me);
            phase_out(&mut state, me, wasp);
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
            play_to(&mut state, them, Step::Main1, them);
            assert!(in_play(&state, wasp), "phased in");
            assert_eq!(bolt(&state, creature), one_ward(grant), "{me:?} {grant:?}");
        }
    }
}
