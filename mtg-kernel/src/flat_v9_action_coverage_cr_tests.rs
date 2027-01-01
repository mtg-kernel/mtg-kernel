//! FlatV9 action coverage, C/R addendum v3 (design
//! `FLAT-V9-ACTION-COVERAGE-ADDENDUM-CR-v3.md`): fixtures reproducing the
//! T13 diagnostic keys' shapes for families C, R1, R2, R3 and IR, and the
//! face-down knowledge of B42. Each scenario plays real engine entries for both
//! seats on a session from the production Cube reset (`RunV1::cube`, v3
//! Part B; a test-built state only where a test says so) and records every visited decision's FlatV9
//! outcome with the coverage harness. Before the fixes these tests pinned
//! base's refusal of each family (`Action(CorruptCurrentBinding)` for C,
//! `InvalidReference` for R1, R2 and R3, `InconsistentReference` for IR);
//! they now check each admission, its controls and its negatives, and
//! every run joins the Python export and the B3 base matrix.

use super::*;

/// Drives `state` with `answer` until it returns None at a decision.
fn drive_v1(
    state: &mut GameState,
    mut answer: impl FnMut(&GameState, &Decision) -> Option<Action>,
) {
    for _ in 0..64 {
        let decision = engine::advance_until_decision(state);
        match answer(state, &decision) {
            Some(action) => {
                engine::step(state, action).unwrap_or_else(|error| panic!("{decision:?}: {error}"))
            }
            None => return,
        }
    }
    panic!("the setup did not settle");
}

// ---- C: a noncast Phyrexian Metamorph's copy entry (keys u14/j71/s1, u2/j65/s1,
// u76/j49/s1) ---------------------------------------------------------------------

/// The four public copy candidates of the keys' menus: the actor's Sol Ring
/// and Myr Enforcer, the opponent's Kappa Cannoneer and Manifold Key.
/// Returns Kappa Cannoneer.
fn c_candidates_v1(state: &mut GameState, actor: PlayerId) -> ObjectId {
    put(state, actor, "Sol Ring", Zone::Battlefield);
    put(state, actor, "Myr Enforcer", Zone::Battlefield);
    let kappa = put(
        state,
        actor.opponent(),
        "Kappa Cannoneer",
        Zone::Battlefield,
    );
    put(state, actor.opponent(), "Manifold Key", Zone::Battlefield);
    kappa
}

/// `metamorph`'s copy menu: its own effect targets, then finish.
fn is_copy_menu_v1(menu: &[ActionSemanticV1], metamorph: ObjectId) -> bool {
    effect_source_v1(menu) == Some(metamorph) && menu.last().is_some_and(is_finish_v1)
}

/// Plays until `metamorph`'s copy menu: each decision takes `pick`'s row,
/// else a row naming the Metamorph, else Pass, else its first row.
fn drive_to_copy_menu_v1(
    run: &mut RunV1,
    metamorph: ObjectId,
    pick: impl Fn(&[ActionSemanticV1]) -> Option<usize>,
) {
    for _ in 0..48 {
        let menu = run.menu();
        if is_copy_menu_v1(&menu, metamorph) {
            return;
        }
        let index = pick(&menu)
            .or_else(|| menu.iter().position(object_target_v1(metamorph)))
            .or_else(|| menu.iter().position(is_pass_v1))
            .unwrap_or(0);
        run.answer(index);
    }
    panic!("{}: the copy menu never came\n{}", run.label, run.text());
}

/// Answers the copy menu: copies `donor`, or declines when None, then
/// plays on until the game is idle.
fn finish_copy_v1(run: &mut RunV1, metamorph: ObjectId, donor: Option<ObjectId>) {
    let menu = run.menu();
    assert!(is_copy_menu_v1(&menu, metamorph), "{}", run.text());
    match donor {
        Some(donor) => {
            run.take("copy", object_target_v1(donor));
            run.finish_if_offered();
        }
        None => run.take("decline the copy", is_finish_v1),
    }
    run.settle(|_, _| None);
}

/// A noncast entry's producer (design A2 C, B38 routes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RouteV1 {
    Reanimate,
    AnimateDead,
    Exhume,
    ShallowGrave,
    CorpseDance,
    RecurringNightmare,
    GoblinWelder,
    Flash,
    ThroughTheBreach,
}

impl RouteV1 {
    const ALL: [RouteV1; 9] = [
        RouteV1::Reanimate,
        RouteV1::AnimateDead,
        RouteV1::Exhume,
        RouteV1::ShallowGrave,
        RouteV1::CorpseDance,
        RouteV1::RecurringNightmare,
        RouteV1::GoblinWelder,
        RouteV1::Flash,
        RouteV1::ThroughTheBreach,
    ];

    fn slug(self) -> &'static str {
        match self {
            RouteV1::Reanimate => "reanimate",
            RouteV1::AnimateDead => "animate-dead",
            RouteV1::Exhume => "exhume",
            RouteV1::ShallowGrave => "shallow-grave",
            RouteV1::CorpseDance => "corpse-dance",
            RouteV1::RecurringNightmare => "recurring-nightmare",
            RouteV1::GoblinWelder => "goblin-welder",
            RouteV1::Flash => "flash",
            RouteV1::ThroughTheBreach => "through-the-breach",
        }
    }
}

/// The actor's Phyrexian Metamorph enters by `route` without being cast,
/// with the keys' four candidates; the actor copies Kappa Cannoneer
/// (`copy`) or declines.
fn route_metamorph_v1(actor: PlayerId, route: RouteV1, copy: bool) -> RunV1 {
    let mut state = cube_ready_v1(actor);
    let kappa = c_candidates_v1(&mut state, actor);
    let from = match route {
        RouteV1::Flash | RouteV1::ThroughTheBreach => Zone::Hand,
        _ => Zone::Graveyard,
    };
    let metamorph = put(&mut state, actor, "Phyrexian Metamorph", from);
    let (card, zone, mana): (&str, Zone, &[(ManaColor, u8)]) = match route {
        RouteV1::Reanimate => ("Reanimate", Zone::Hand, &[(ManaColor::B, 1)]),
        RouteV1::AnimateDead => ("Animate Dead", Zone::Hand, &[(ManaColor::B, 2)]),
        RouteV1::Exhume => ("Exhume", Zone::Hand, &[(ManaColor::B, 2)]),
        RouteV1::ShallowGrave => ("Shallow Grave", Zone::Hand, &[(ManaColor::B, 2)]),
        RouteV1::CorpseDance => ("Corpse Dance", Zone::Hand, &[(ManaColor::B, 3)]),
        RouteV1::RecurringNightmare => ("Recurring Nightmare", Zone::Battlefield, &[]),
        RouteV1::GoblinWelder => ("Goblin Welder", Zone::Battlefield, &[]),
        RouteV1::Flash => ("Flash", Zone::Hand, &[(ManaColor::U, 2)]),
        RouteV1::ThroughTheBreach => ("Through the Breach", Zone::Hand, &[(ManaColor::R, 5)]),
    };
    let producer = put(&mut state, actor, card, zone);
    add_mana_v1(&mut state, actor, mana);
    // Recurring Nightmare's sacrifice; Goblin Welder's artifact to trade.
    let fodder = match route {
        RouteV1::RecurringNightmare => {
            Some(put(&mut state, actor, "Llanowar Elves", Zone::Battlefield))
        }
        RouteV1::GoblinWelder => Some(put(&mut state, actor, "Black Lotus", Zone::Battlefield)),
        _ => None,
    };
    let name = format!(
        "cr-c-{}-{}",
        route.slug(),
        if copy { "copy" } else { "decline" }
    );
    let mut run = RunV1::cube(label_v1(&name, actor), actor, state);
    match route {
        RouteV1::RecurringNightmare | RouteV1::GoblinWelder => {
            run.take("activate", activate_v1(producer, None))
        }
        _ => run.take("cast", cast_v1(producer)),
    }
    drive_to_copy_menu_v1(&mut run, metamorph, |menu| {
        // Corpse Dance: no buyback. The sacrifice and Welder's trade name
        // the fodder.
        fodder
            .and_then(|fodder| menu.iter().position(object_target_v1(fodder)))
            .or_else(|| {
                menu.iter().position(|row| {
                    matches!(
                        row,
                        ActionSemanticV1::ChooseOptionalCostUse {
                            use_cost: false,
                            ..
                        }
                    )
                })
            })
    });
    finish_copy_v1(&mut run, metamorph, copy.then_some(kappa));
    run
}

/// Show and Tell: the actor shows its Phyrexian Metamorph; the opponent
/// shows `shown` from its hand (Llanowar Elves or Black Lotus) or nothing.
/// The Metamorph's copy menu, the physical stage, is the actor's.
fn show_and_tell_metamorph_v1(actor: PlayerId, shown: Option<&str>, copy: bool) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = cube_ready_v1(actor);
    let kappa = c_candidates_v1(&mut state, actor);
    let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Hand);
    let spell = put(&mut state, actor, "Show and Tell", Zone::Hand);
    let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Hand);
    let lotus = put(&mut state, opponent, "Black Lotus", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 3)]);
    let name = format!(
        "cr-c-show-and-tell-{}-{}",
        shown.map_or("none".to_owned(), |card| card
            .to_lowercase()
            .replace(' ', "-")),
        if copy { "copy" } else { "decline" }
    );
    let mut run = RunV1::cube(label_v1(&name, actor), actor, state);
    run.take("cast Show and Tell", cast_v1(spell));
    let shown = shown.map(|card| {
        if card == "Llanowar Elves" {
            elves
        } else {
            lotus
        }
    });
    drive_to_copy_menu_v1(&mut run, metamorph, |menu| {
        // The opponent's hand stage: its shown card, or finish without one.
        let opponent_stage = menu.iter().any(|row| {
            matches!(row, ActionSemanticV1::ChooseEffectTarget { actor: seat, .. }
                | ActionSemanticV1::FinishEffectSelection { actor: seat, .. }
                if *seat == PlayerSeatV1::from(opponent))
        });
        if !opponent_stage {
            return None;
        }
        match shown {
            Some(card) => menu.iter().position(object_target_v1(card)),
            None => menu.iter().position(is_finish_v1),
        }
    });
    finish_copy_v1(&mut run, metamorph, copy.then_some(kappa));
    run
}

/// Tinker for the actor's Phyrexian Metamorph at library `depth` among
/// eight Forests the actor does not know; Tinker sacrifices Black Lotus.
fn tinker_metamorph_v1(actor: PlayerId, depth: usize, copy: bool) -> RunV1 {
    let mut state = cube_ready_v1(actor);
    let kappa = c_candidates_v1(&mut state, actor);
    let lotus = put(&mut state, actor, "Black Lotus", Zone::Battlefield);
    let spell = put(&mut state, actor, "Tinker", Zone::Hand);
    let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Library);
    let library = &mut state.players[actor.index()].library;
    library.retain(|card| *card != metamorph);
    library.insert(depth.min(library.len()), metamorph);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 3)]);
    let name = format!(
        "cr-c-tinker-depth-{depth}-{}",
        if copy { "copy" } else { "decline" }
    );
    let mut run = RunV1::cube(label_v1(&name, actor), actor, state);
    run.take("cast Tinker", cast_v1(spell));
    drive_to_copy_menu_v1(&mut run, metamorph, |menu| {
        menu.iter().position(object_target_v1(lotus))
    });
    finish_copy_v1(&mut run, metamorph, copy.then_some(kappa));
    run
}

/// Oath of Druids at the actor's upkeep: the actor controls no creature and
/// the opponent controls Kappa Cannoneer, so the actor reveals Forests until
/// its Phyrexian Metamorph, which enters from its public library position.
fn oath_metamorph_v1(actor: PlayerId, copy: bool) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = cube_ready_v1(opponent);
    put(&mut state, actor, "Sol Ring", Zone::Battlefield);
    let kappa = put(&mut state, opponent, "Kappa Cannoneer", Zone::Battlefield);
    put(&mut state, opponent, "Manifold Key", Zone::Battlefield);
    put(&mut state, actor, "Oath of Druids", Zone::Battlefield);
    let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Library);
    let library = &mut state.players[actor.index()].library;
    library.retain(|card| *card != metamorph);
    library.insert(2, metamorph);
    let name = format!("cr-c-oath-{}", if copy { "copy" } else { "decline" });
    let mut run = RunV1::cube(label_v1(&name, actor), actor, state);
    drive_to_copy_menu_v1(&mut run, metamorph, |menu| {
        // Oath's reveal: yes. Combat: no attack.
        boolean_v1(menu, true)
    });
    finish_copy_v1(&mut run, metamorph, copy.then_some(kappa));
    run
}

/// Reanimate returns the actor's Phyrexian Metamorph with Painter's
/// Servant and Mox Diamond on the actor's battlefield and four lands in its
/// hand beside its seven opening Forests; the Metamorph copies `donor` and
/// answers its option 1. Painter's Servant's option is one of five colors;
/// Mox Diamond's is one of the eleven land cards in hand, or none.
fn reanimate_option_v1(actor: PlayerId, donor: &str) -> RunV1 {
    let mut state = cube_ready_v1(actor);
    let spell = put(&mut state, actor, "Reanimate", Zone::Hand);
    let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Graveyard);
    let painter = put(&mut state, actor, "Painter's Servant", Zone::Battlefield);
    state.objects.get_mut(painter).v4.chosen_color = Some(ManaColor::W);
    let mox = put(&mut state, actor, "Mox Diamond", Zone::Battlefield);
    for land in ["Forest", "Island", "Swamp", "Mountain"] {
        put(&mut state, actor, land, Zone::Hand);
    }
    add_mana_v1(&mut state, actor, &[(ManaColor::B, 1)]);
    let copied = if donor == "Painter's Servant" {
        painter
    } else {
        mox
    };
    let name = format!(
        "cr-c-reanimate-{}",
        donor.to_lowercase().replace(['\'', ' '], "-")
    );
    let mut run = RunV1::cube(label_v1(&name, actor), actor, state);
    run.take("cast Reanimate", cast_v1(spell));
    run.take("target the Metamorph", object_target_v1(metamorph));
    drive_to_copy_menu_v1(&mut run, metamorph, |_| None);
    run.take("copy the donor", object_target_v1(copied));
    run.finish_if_offered();
    let options = if donor == "Painter's Servant" { 5 } else { 12 };
    run.expect("the copied option", |menu| {
        options_of_v1(menu, metamorph, options)
    });
    run.answer(1);
    run.settle(|_, _| None);
    run
}

/// Every C run, for the Python export.
pub(super) fn c_runs_v1(actor: PlayerId) -> Vec<RunV1> {
    let mut runs: Vec<_> = RouteV1::ALL
        .into_iter()
        .flat_map(|route| [true, false].map(|copy| route_metamorph_v1(actor, route, copy)))
        .collect();
    runs.extend([
        show_and_tell_metamorph_v1(actor, Some("Llanowar Elves"), true),
        show_and_tell_metamorph_v1(actor, None, false),
        tinker_metamorph_v1(actor, 0, true),
        oath_metamorph_v1(actor, true),
        reanimate_option_v1(actor, "Painter's Servant"),
        reanimate_option_v1(actor, "Mox Diamond"),
    ]);
    runs
}

/// The actor's copy-menu visits of a run.
fn copy_visits_v1(run: &RunV1) -> Vec<&VisitV1> {
    run.visits
        .iter()
        .filter(|visit| {
            visit.seat == "actor"
                && (visit.menu.starts_with("choose_effect_target")
                    || visit.menu.starts_with("choose_effect_option"))
                && visit.predecessor != OutcomeV1::Encodes
        })
        .collect()
}

/// B38: every route's copy menu, copy and decline, encodes for both seats
/// where base refused it at stage 1, and every other decision is unchanged.
#[test]
fn flat_v9_cr_c_noncast_copy_menus_encode_on_every_route() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| {
            RouteV1::ALL.into_iter().flat_map(move |route| {
                [true, false].map(|copy| route_metamorph_v1(actor, route, copy))
            })
        })
        .collect();
    assert_cr_admitted_v1(&runs);
    for run in &runs {
        assert!(!copy_visits_v1(run).is_empty(), "{}", run.text());
        for visit in copy_visits_v1(run) {
            assert_eq!(
                visit.predecessor,
                action_v1(A::CorruptCurrentBinding),
                "{}",
                run.text()
            );
        }
    }
}

/// B38: Show and Tell's physical stage encodes for every pick of the
/// opponent's (a creature, an artifact, none). The engine reveals both
/// players' picks before the physical stage ("reveal selected cards only
/// after both hand answers"), so those picks are public there. B39: the
/// checkpoint's saved answers themselves are never read: with them cleared,
/// the actor's observation, the copy-entry marker and the authority are
/// unchanged.
#[test]
fn flat_v9_cr_c_show_and_tell_physical_stage_encodes_without_the_saved_answers() {
    for actor in SEATS {
        for shown in [Some("Llanowar Elves"), Some("Black Lotus"), None] {
            let run = show_and_tell_metamorph_v1(actor, shown, true);
            assert!(!copy_visits_v1(&run).is_empty(), "{}", run.text());
            for visit in copy_visits_v1(&run) {
                assert_eq!(visit.outcome, OutcomeV1::Encodes, "{}", run.text());
            }
        }
        // The physical stage's state, then the same state without its saved
        // answers.
        let opponent = actor.opponent();
        let mut state = cube_ready_v1(actor);
        let _ = c_candidates_v1(&mut state, actor);
        let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Hand);
        let spell = put(&mut state, actor, "Show and Tell", Zone::Hand);
        let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Hand);
        add_mana_v1(&mut state, actor, &[(ManaColor::U, 3)]);
        let mut run = RunV1::cube(label_v1("cr-c-show-and-tell-answers", actor), actor, state);
        run.take("cast Show and Tell", cast_v1(spell));
        drive_to_copy_menu_v1(&mut run, metamorph, |menu| {
            menu.iter().position(object_target_v1(elves))
        });
        let live = run.state().clone();
        let mut cleared = live.clone();
        let pending = cleared
            .engine
            .linked_aura_operation_v1
            .pending_meddling_mage_v1
            .as_mut()
            .expect("the physical stage's checkpoint");
        assert!(!pending.answers.is_empty(), "the hand answers are saved");
        pending.answers.clear();
        let surface = crate::policy_surface_v5::PolicySurfaceV5::new_with_priority_mode_v1(
            crate::surface_v2::PriorityModeV1::EngineWindowsV1,
            crate::surface_v2::SuppressionAuditMode::Off,
        );
        let observe = |state: &GameState| {
            let _scope = crate::flat_policy_v6::v9_scope_v1();
            serde_json::to_value(
                crate::rl::observe_policy_v6_unhashed_for_cube_flat_policy(
                    state, &surface, actor, 0, 0, 0, 1,
                )
                .expect("the physical stage observes"),
            )
            .unwrap()
        };
        assert_eq!(observe(&live), observe(&cleared));
        assert_eq!(
            crate::flat_policy_v6::copy_entry_choice_v1::copy_entry_marker_v1(&live, actor)
                .unwrap(),
            crate::flat_policy_v6::copy_entry_choice_v1::copy_entry_marker_v1(&cleared, actor)
                .unwrap()
        );
        assert_eq!(
            crate::flat_policy_v6::copy_entry_authority_v1(&live),
            crate::flat_policy_v6::copy_entry_authority_v1(&cleared)
        );
    }
}

/// #1135: Show and Tell's copy-entry checkpoint keeps the world its
/// resolution started from and replays it to authenticate the checkpoint.
/// Restored from a save, that nested world passes the restore checks before
/// the replay reads it. Here a card of the nested world is marked on the
/// stack with no spell row, which those checks refuse in a restored game.
/// The checkpoint's digest is recomputed, so the digest check alone does not
/// refuse the save.
#[test]
fn flat_v9_cr_c_checkpoint_original_world_is_checked_before_its_replay() {
    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut state = cube_ready_v1(actor);
    let _ = c_candidates_v1(&mut state, actor);
    let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Hand);
    let spell = put(&mut state, actor, "Show and Tell", Zone::Hand);
    let elves = put(&mut state, opponent, "Llanowar Elves", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::U, 3)]);
    let mut run = RunV1::cube(
        label_v1("cr-c-show-and-tell-nested-world", actor),
        actor,
        state,
    );
    run.take("cast Show and Tell", cast_v1(spell));
    drive_to_copy_menu_v1(&mut run, metamorph, |menu| {
        menu.iter().position(object_target_v1(elves))
    });
    let restore = |state: &GameState| -> GameState {
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
    };
    let live = run.state().clone();
    crate::linked_aura_operation_v1::validate(&restore(&live)).unwrap();

    let mut altered = live.clone();
    let pending = altered
        .engine
        .linked_aura_operation_v1
        .pending_meddling_mage_v1
        .as_mut()
        .expect("the copy-entry checkpoint");
    assert!(matches!(
        pending.operation,
        crate::linked_aura_operation_v1::OperationV1::Advance
            | crate::linked_aura_operation_v1::OperationV1::Step(_)
    ));
    let stray = pending.original.players[opponent.index()].library[0];
    pending.original.objects.get_mut(stray).zone = Zone::Stack;
    let reason = "physical stack source has no spell row";
    // The nested world alone, restored as a game, is refused.
    assert_eq!(
        engine::validate_restored_cast_receipts_v1(&mut restore(&pending.original)),
        Err((stray, reason.to_string()))
    );
    redigest_checkpoint_v1(&mut altered);
    let error = crate::linked_aura_operation_v1::validate(&restore(&altered)).unwrap_err();
    assert!(
        error.contains(&format!("entry operation's original world: {reason}")),
        "{error}"
    );
}

/// A linked operation's origin digest of `world`, in the version of the
/// digest `recorded`, as `redigest_checkpoint_v1` recomputes it.
fn origin_digest_like_v1(world: &GameState, recorded: &str) -> String {
    if recorded.starts_with("v2:") {
        let history = &world.engine.event_history;
        let mut digest = Sha256::new();
        digest.update(b"mtg-kernel/linked-aura-origin/v2");
        digest.update(u64::try_from(history.len()).unwrap().to_le_bytes());
        digest.update(history.chain_digest_v2());
        history.omitted_v2(|| digest.update(serde_json::to_vec(world).unwrap()));
        format!("v2:{:x}", digest.finalize())
    } else {
        format!("{:x}", Sha256::digest(serde_json::to_vec(world).unwrap()))
    }
}

/// Review of PR #1165, finding 5 (#1135). Weather the Storm is countered
/// while its Storm trigger waits, and Aether Vial then puts Meddling Mage
/// onto the battlefield. The Mage's naming checkpoint keeps the world its
/// entry started from, with the trigger still on the stack below the Vial
/// ability and its producer gone. Restored from a save, that nested world's
/// Storm bindings are checked after its range check and before its replay:
/// with the trigger's producer identity altered there (and the operation's
/// origin digest recomputed), the checkpoint is refused for the nested
/// world's Storm binding, not by the comparison after a replay.
#[test]
fn flat_v9_cr_c_checkpoint_original_world_storm_binding_is_checked_before_its_replay() {
    use crate::effect::EffectOp;
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
    use crate::event::CommittedEvent;
    use crate::state::Target;

    let actor = PlayerId::P0;
    let opponent = actor.opponent();
    let mut state = ready_v1(actor);
    let weather = put(&mut state, actor, "Weather the Storm", Zone::Hand);
    let counter = put(&mut state, opponent, "Counterspell", Zone::Hand);
    let vial = put(&mut state, actor, "Aether Vial", Zone::Battlefield);
    state.objects.get_mut(vial).counters.charge = 2;
    let mage = put(&mut state, actor, "Meddling Mage", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
    add_mana_v1(&mut state, opponent, &[(ManaColor::U, 2)]);
    assert!(matches!(
        engine::advance_until_decision(&mut state),
        Decision::CastSpellOrPass { castable_spells, .. } if castable_spells.contains(&weather)
    ));
    engine::issue_and_step_for_test(&mut state, Action::CastSpell(weather)).unwrap();
    // P1 counters Weather the Storm; its Storm trigger stays on the stack.
    drive_v1(&mut state, |state, decision| match decision {
        Decision::OrderTriggers { pending, .. } => {
            Some(Action::OrderTriggers((0..pending.len()).collect()))
        }
        Decision::CastSpellOrPass {
            player,
            castable_spells,
            ..
        } if *player == opponent && castable_spells.contains(&counter) => {
            Some(Action::CastSpell(counter))
        }
        Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(Target::Object(weather))),
        Decision::CastSpellOrPass { .. } if state.objects.get(weather).zone == Zone::Stack => {
            Some(Action::Pass)
        }
        _ => None,
    });
    assert_eq!(state.objects.get(weather).zone, Zone::Graveyard);
    assert!(matches!(
        state.stack.as_slice(),
        [row] if matches!(row.inline_effect, Some(EffectOp::CreateStormCopies { .. }))
    ));
    engine::issue_and_step_for_test(&mut state, Action::ActivateAbility(vial, 0)).unwrap();
    drive_v1(&mut state, |state, decision| {
        if state
            .engine
            .linked_aura_operation_v1
            .pending_meddling_mage_v1
            .is_some()
        {
            return None;
        }
        match decision {
            Decision::ChooseEffectTargets { legal_targets, .. }
                if legal_targets.contains(&Target::Object(mage)) =>
            {
                Some(Action::ChooseEffectTarget(Target::Object(mage)))
            }
            Decision::CastSpellOrPass { .. } => Some(Action::Pass),
            other => panic!("before the Mage's naming checkpoint: {other:?}"),
        }
    });
    let restore = |state: &GameState| -> GameState {
        serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
    };
    let live = state.clone();
    crate::linked_aura_operation_v1::validate(&restore(&live)).unwrap();

    let mut altered = live.clone();
    let pending = altered
        .engine
        .linked_aura_operation_v1
        .pending_meddling_mage_v1
        .as_mut()
        .expect("the Mage's naming checkpoint");
    let at = usize::try_from(
        pending
            .operation_history_index
            .expect("the Mage's started operation"),
    )
    .unwrap();
    let trigger = pending
        .original
        .stack
        .iter_mut()
        .find(|row| matches!(row.inline_effect, Some(EffectOp::CreateStormCopies { .. })))
        .expect("the Storm trigger waits in the nested world");
    let Some(EffectOp::CreateStormCopies { binding }) = &mut trigger.inline_effect else {
        unreachable!();
    };
    binding.producing_stack_item.0 += 1000;
    let world = (*pending.original).clone();
    let CommittedEvent::MeddlingMageEntryV1 { journal } = &mut altered.engine.event_history[at]
    else {
        panic!("the Mage's started operation is journaled at {at}");
    };
    match journal.as_mut() {
        JournalV1::Started {
            original_sha256, ..
        }
        | JournalV1::StartedWithNamesV2 {
            original_sha256, ..
        } => *original_sha256 = origin_digest_like_v1(&world, original_sha256),
        other => panic!("not a started operation: {other:?}"),
    }
    let restored = restore(&altered);
    // The game's own Storm trigger is unaltered: only the nested world's is.
    engine::validate_storm_cast_receipts_v1(&restored).unwrap();
    let error = crate::linked_aura_operation_v1::validate(&restored).unwrap_err();
    assert!(
        error.contains("entry operation's original world: Storm"),
        "{error}"
    );
}

/// B38: Tinker's unknown entrant binds as a one-card decision-local library;
/// moving it to any depth among the unknown Forests leaves the copy menu's
/// tensors and pairing byte-identical.
#[test]
fn flat_v9_cr_c_tinker_entrant_binds_without_its_depth() {
    for actor in SEATS {
        let runs: Vec<_> = [0, 3, 8]
            .into_iter()
            .map(|depth| tinker_metamorph_v1(actor, depth, true))
            .collect();
        assert_cr_admitted_v1(&runs);
        let menus: Vec<Vec<_>> = runs
            .iter()
            .map(|run| {
                copy_visits_v1(run)
                    .iter()
                    .map(|visit| visit.digest.clone())
                    .collect()
            })
            .collect();
        assert!(!menus[0].is_empty(), "{}", runs[0].text());
        assert!(menus.windows(2).all(|pair| pair[0] == pair[1]), "{menus:?}");
    }
}

/// B38: Oath of Druids' entrant binds at its public library position.
#[test]
fn flat_v9_cr_c_oath_entrant_binds_at_its_public_position() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| {
            [
                oath_metamorph_v1(actor, true),
                oath_metamorph_v1(actor, false),
            ]
        })
        .collect();
    assert_cr_admitted_v1(&runs);
    for run in &runs {
        assert!(!copy_visits_v1(run).is_empty(), "{}", run.text());
    }
}

/// B39: copying Painter's Servant or Mox Diamond gives five option rows each
/// (five colors; decline and four lands). Both encode and differ through the
/// donor reference.
#[test]
fn flat_v9_cr_c_option_meaning_reaches_the_tensors() {
    // The Python reference pins these card ids (features_v12.py).
    assert_eq!(
        crate::card_def::card_id_by_name("Painter's Servant"),
        Some(1010)
    );
    assert_eq!(crate::card_def::card_id_by_name("Mox Diamond"), Some(773));
    for actor in SEATS {
        let runs = [
            reanimate_option_v1(actor, "Painter's Servant"),
            reanimate_option_v1(actor, "Mox Diamond"),
        ];
        assert_cr_admitted_v1(&runs);
        let options: Vec<_> = runs
            .iter()
            .map(|run| {
                run.visits
                    .iter()
                    .find(|visit| {
                        visit.seat == "actor" && visit.menu.starts_with("choose_effect_option")
                    })
                    .unwrap_or_else(|| panic!("{}", run.text()))
                    .digest
                    .clone()
            })
            .collect();
        assert_ne!(
            options[0], options[1],
            "the donor separates the two option menus"
        );
    }
}

/// B38 negatives: an altered candidate list, an altered bound and a
/// non-Metamorph entrant refuse as base refused (stage 1), and FlatV8's
/// FlatForbiddenElided observation still refuses the checkpoint.
#[test]
fn flat_v9_cr_c_altered_copy_menus_refuse() {
    use crate::engine::Decision;
    use crate::policy_surface_v5::PolicyDecisionV5;
    use crate::surface::SurfaceDecision;
    for actor in SEATS {
        let mut state = cube_ready_v1(actor);
        let _ = c_candidates_v1(&mut state, actor);
        let spell = put(&mut state, actor, "Reanimate", Zone::Hand);
        let metamorph = put(&mut state, actor, "Phyrexian Metamorph", Zone::Graveyard);
        add_mana_v1(&mut state, actor, &[(ManaColor::B, 1)]);
        let mut run = RunV1::cube(label_v1("cr-c-altered", actor), actor, state);
        run.take("cast Reanimate", cast_v1(spell));
        run.take("target the Metamorph", object_target_v1(metamorph));
        drive_to_copy_menu_v1(&mut run, metamorph, |_| None);
        assert_eq!(run.visit(), OutcomeV1::Encodes, "{}", run.text());
        let checkpoint = run.state().clone();
        // An altered candidate list: the last candidate dropped from the
        // decision and its rows.
        let mut session = run.session.clone();
        session.alter_current_v9(|origin, candidates| {
            if let PolicyDecisionV5::Surface(SurfaceDecision::Decision(
                Decision::ChooseEffectTargets { legal_targets, .. },
            )) = origin
            {
                legal_targets.pop();
            }
            candidates.remove(candidates.len() - 2);
        });
        assert_eq!(
            encode_v1(&session).err(),
            Some(action_v1(A::CorruptCurrentBinding)),
            "an altered candidate list"
        );
        // An altered bound: two targets allowed.
        let mut session = run.session.clone();
        session.alter_current_v9(|origin, candidates| {
            if let PolicyDecisionV5::Surface(SurfaceDecision::Decision(
                Decision::ChooseEffectTargets { max_targets, .. },
            )) = origin
            {
                *max_targets = 2;
            }
            for candidate in candidates.iter_mut() {
                if let ActionSemanticV1::ChooseEffectTarget { max_targets, .. } =
                    &mut candidate.semantic
                {
                    *max_targets = 2;
                }
            }
        });
        assert_eq!(
            encode_v1(&session).err(),
            Some(action_v1(A::CorruptCurrentBinding)),
            "an altered bound"
        );
        // A non-Metamorph entrant: the checkpoint's entrant recorded as Sol
        // Ring.
        let mut altered = checkpoint.clone();
        let sol_ring = crate::card_def::card_id_by_name("Sol Ring").unwrap();
        if let Some(pending) = altered
            .engine
            .linked_aura_operation_v1
            .pending_meddling_mage_v1
            .as_mut()
        {
            if let crate::linked_aura_operation_v1::GeneralChoiceV36::ReanimateMetamorphV1 {
                choice,
                ..
            } = &mut pending.choice
            {
                choice.physical.card_def = sol_ring;
            }
        }
        // FlatV9's guard proves no authority for it; the engine itself also
        // refuses to resume the altered checkpoint.
        assert!(crate::flat_policy_v6::copy_entry_authority_v1(&altered).is_none());
        let (identity, _) = renumbering_v1(&altered, 0);
        let session = imported_session_v1(&run.session, altered, &identity);
        match session.current_response() {
            crate::rl_session::FastActorResponseV1::Decision(_) => assert_eq!(
                encode_v1(&session).err(),
                Some(action_v1(A::CorruptCurrentBinding)),
                "a non-Metamorph entrant"
            ),
            other => eprintln!("the engine refuses the altered checkpoint: {other:?}"),
        }
        // FlatForbiddenElided keeps its refusal (copy_entry_v1.rs's test).
        assert!(crate::copy_entry_v1::flat_requires_successor(&checkpoint));
    }
}

// ---- R1: a departed Shelldock Isle's hideaway link (keys u3/j71/s1, u1/j98/s0) ----

/// How a Shelldock Isle fixture ends.
#[derive(Clone, Copy, PartialEq, Eq)]
enum IsleEndV1 {
    /// The Isle stays on the battlefield (control).
    Stays,
    /// The opponent channels Boseiju, Who Endures at the Isle, which leaves
    /// while the hidden card stays in exile (the keys' shape).
    Destroyed,
    /// The actor activates the Isle, and Boseiju destroys it with its own
    /// ability on the stack, whose record names the departed Isle (control).
    DestroyedWithAbility,
}

/// The actor plays Shelldock Isle and hides one of the top four cards; then
/// `end`.
fn shelldock_v1(actor: PlayerId, end: IsleEndV1) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = cube_ready_v1(actor);
    let isle = put(&mut state, actor, "Shelldock Isle", Zone::Hand);
    let boseiju = put(&mut state, opponent, "Boseiju, Who Endures", Zone::Hand);
    add_mana_v1(
        &mut state,
        opponent,
        &[(ManaColor::G, 1), (ManaColor::C, 1)],
    );
    let name = match end {
        IsleEndV1::Stays => "cr-r1-shelldock-stays",
        IsleEndV1::Destroyed => "cr-r1-shelldock-departed",
        IsleEndV1::DestroyedWithAbility => "cr-r1-shelldock-departed-with-ability",
    };
    let mut setup = RunV1::cube(label_v1(&format!("{name}-setup"), actor), actor, state);
    setup.take(
        "play Shelldock Isle",
        |row| matches!(row, ActionSemanticV1::PlayLand { source, .. } if source.arena_id == isle.0),
    );
    setup.settle(|_, menu| {
        menu.iter()
            .position(|row| matches!(row, ActionSemanticV1::ChooseEffectTarget { .. }))
    });
    let mut state = setup.state().clone();
    assert!(
        state.exile.iter().any(|&card| state
            .objects
            .get(card)
            .v4
            .face_down_v1
            .is_some_and(|face| face.hidden_by.is_some_and(|link| link.object == isle))),
        "the Isle hid a card\n{}",
        setup.text()
    );
    if end == IsleEndV1::DestroyedWithAbility {
        // Test-built: the Isle untapped, with the mana for its ability.
        state.objects.get_mut(isle).tapped = false;
        add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
    }
    state.engine.event_log.clear();
    let mut run = RunV1::cube(label_v1(name, actor), actor, state);
    match end {
        IsleEndV1::Stays => {
            run.take("pass", is_pass_v1);
            run.settle(|_, _| None);
        }
        IsleEndV1::Destroyed | IsleEndV1::DestroyedWithAbility => {
            if end == IsleEndV1::DestroyedWithAbility {
                run.take("activate Shelldock Isle", activate_v1(isle, None));
            }
            run.take("pass", is_pass_v1);
            run.pass_until("the channel", |menu| {
                menu.iter().any(activate_v1(boseiju, None))
            });
            run.take("channel Boseiju", activate_v1(boseiju, None));
            run.take("destroy the Isle", object_target_v1(isle));
            run.settle(|_, _| None);
            assert_eq!(
                run.state().objects.get(isle).zone,
                Zone::Graveyard,
                "{}",
                run.text()
            );
        }
    }
    run
}

/// The number of departed hideaway links a visit's export carries.
fn hideaway_links_v1(visit: &VisitV1) -> usize {
    visit
        .export
        .as_ref()
        .and_then(|export| {
            export["observation"]["extensions"]["flat_v9"]
                .get("departed_hideaway_links")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len)
        })
        .unwrap_or(0)
}

/// B40: after Boseiju destroys the Isle, every decision of both seats
/// encodes, and its export names exactly the dropped link, the hidden
/// card and the departed Isle.
#[test]
fn flat_v9_cr_r1_departed_hideaway_link_drops() {
    // The Python reference pins these card ids (features_v12.py).
    assert_eq!(
        crate::card_def::card_id_by_name("Face-down card"),
        Some(418)
    );
    assert_eq!(
        crate::card_def::card_id_by_name("Shelldock Isle"),
        Some(1452)
    );
    assert_eq!(
        crate::card_def::card_id_by_name("Collector's Cage"),
        Some(420)
    );
    let runs: Vec<_> = SEATS
        .into_iter()
        .map(|actor| shelldock_v1(actor, IsleEndV1::Destroyed))
        .collect();
    assert_cr_admitted_v1(&runs);
    for run in &runs {
        let dropped: Vec<_> = run
            .visits
            .iter()
            .filter(|visit| visit.predecessor != OutcomeV1::Encodes)
            .collect();
        assert!(!dropped.is_empty(), "{}", run.text());
        for visit in &run.visits {
            let expected = usize::from(visit.predecessor != OutcomeV1::Encodes);
            assert_eq!(
                hideaway_links_v1(visit),
                expected,
                "{} step {}: the export names exactly the dropped link\n{}",
                run.label,
                visit.step,
                run.text()
            );
        }
    }
}

/// B40's controls: the Isle on the battlefield, the Isle destroyed with its
/// own ability on the stack, and Tidehollow Sculler's countered return. Each
/// link resolves through a live row, a stack record or a linked-exile
/// record, so nothing is dropped and the states stay base successes (the B3
/// matrix checks their bytes). After the destroyed Isle's ability resolves,
/// its link has no record left, and that state is the keys' shape.
#[test]
fn flat_v9_cr_r1_resolved_links_are_kept() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| {
            [
                shelldock_v1(actor, IsleEndV1::Stays),
                shelldock_v1(actor, IsleEndV1::DestroyedWithAbility),
                sculler_countered_v1(actor),
            ]
        })
        .collect();
    assert_cr_admitted_v1(&runs);
    for run in &runs {
        let with_ability = run.label.contains("with-ability");
        for visit in &run.visits {
            let dropped = hideaway_links_v1(visit);
            if !with_ability || visit.predecessor == OutcomeV1::Encodes {
                // Nothing is dropped without a departed hideaway link, and a
                // base success never drops one. (The Sculler run's
                // Tidebinder target menu is family S, admitted on its own.)
                assert_eq!(dropped, 0, "{}", run.text());
            } else {
                // Once the Isle's own ability has resolved, its departed
                // incarnation has no record left: the keys' shape, dropped.
                assert_eq!(dropped, 1, "{}", run.text());
            }
        }
        // The settled end of each control is a base success.
        let last = run.visits.last().unwrap();
        assert!(
            with_ability || last.predecessor == OutcomeV1::Encodes,
            "{}",
            run.text()
        );
    }
}

/// The actor's Tidehollow Sculler exiles the opponent's Lightning Bolt;
/// the opponent then bolts the Sculler with another and counters its return
/// trigger with a flashed Tishana's Tidebinder, so the exiled card stays
/// linked to the departed Sculler through its linked-exile record.
fn sculler_countered_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = cube_ready_v1(actor);
    let sculler = put(&mut state, actor, "Tidehollow Sculler", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::W, 1), (ManaColor::B, 1)]);
    let exiled = put(&mut state, opponent, "Lightning Bolt", Zone::Hand);
    let bolt = put(&mut state, opponent, "Lightning Bolt", Zone::Hand);
    let tidebinder = put(&mut state, opponent, "Tishana's Tidebinder", Zone::Hand);
    add_mana_v1(
        &mut state,
        opponent,
        &[(ManaColor::R, 1), (ManaColor::U, 1), (ManaColor::C, 2)],
    );
    let mut run = RunV1::cube(label_v1("cr-r1-sculler-countered", actor), actor, state);
    run.take("cast Tidehollow Sculler", cast_v1(sculler));
    // The Sculler's trigger targets the opponent where the engine asks, then
    // the actor takes one of the opponent's two Lightning Bolts.
    run.pass_until("the Sculler's trigger", |menu| {
        menu.iter()
            .any(|row| player_target_v1(opponent)(row) || object_target_v1(exiled)(row))
    });
    if run.menu().iter().any(player_target_v1(opponent)) {
        run.take("target the opponent", player_target_v1(opponent));
        run.finish_if_offered();
        run.pass_until("the Sculler's choice", |menu| {
            menu.iter().any(object_target_v1(exiled))
        });
    }
    run.take("exile a Lightning Bolt", object_target_v1(exiled));
    run.finish_if_offered();
    run.pass_until("the opponent's Bolt", |menu| menu.iter().any(cast_v1(bolt)));
    run.take("cast Lightning Bolt", cast_v1(bolt));
    run.take("target the Sculler", object_target_v1(sculler));
    // Once the Sculler's return trigger is on the stack, the opponent flashes
    // in the Tidebinder.
    for _ in 0..32 {
        let waiting = run.state().stack.iter().any(|item| {
            item.source == sculler && item.kind == crate::state::StackItemKind::TriggeredAbility
        });
        let menu = run.menu();
        if waiting && menu.iter().any(cast_v1(tidebinder)) {
            break;
        }
        let index = menu.iter().position(is_pass_v1).unwrap_or_else(|| {
            panic!(
                "waiting for the return trigger {menu:#?}
{}",
                run.text()
            )
        });
        run.answer(index);
    }
    run.take("cast Tishana's Tidebinder", cast_v1(tidebinder));
    run.pass_until("Tidebinder's target menu", |menu| {
        menu.iter().any(stack_target_v1(sculler))
    });
    run.take("counter the return trigger", stack_target_v1(sculler));
    run.finish_if_offered();
    run.settle(|_, _| None);
    assert_eq!(
        run.state().objects.get(exiled).zone,
        Zone::Exile,
        "{}",
        run.text()
    );
    run
}

// ---- R2 and R3: a face-down manifested creature (keys u1/j58/s0, u58/j70/s0) ------

/// The opponent's Abhorrent Oculus manifests dread at the actor's upkeep. The
/// opponent's library holds `card` on top of its Forests, so it looks at
/// `card` and a Forest, manifests `card` face down as a 2/2 and puts the
/// Forest into its graveyard: two runs with different `card`s differ only in
/// the face-down card's identity. Returns the state at the actor's first main
/// phase, and the manifested permanent.
fn manifested_state_v1(actor: PlayerId, card: &str) -> (GameState, ObjectId) {
    manifest_with_journal_v1(actor, card, false)
}

fn manifest_with_journal_v1(actor: PlayerId, card: &str, reveals: bool) -> (GameState, ObjectId) {
    let opponent = actor.opponent();
    let mut state = cube_ready_v1(opponent);
    if reveals {
        state.reveal_meaning_v3.enable();
    }
    let top = put(&mut state, opponent, card, Zone::Library);
    let library = &mut state.players[opponent.index()].library;
    library.retain(|object| *object != top);
    library.insert(0, top);
    for _ in 0..6 {
        put(&mut state, opponent, "Island", Zone::Graveyard);
    }
    let oculus = put(&mut state, opponent, "Abhorrent Oculus", Zone::Hand);
    add_mana_v1(
        &mut state,
        opponent,
        &[(ManaColor::U, 1), (ManaColor::C, 2)],
    );
    let manifest = crate::card_def::card_id_by_name(card).expect("fixture card");
    let mut cast = false;
    drive_v1(&mut state, |state, decision| match decision {
        _ if state.active_player == actor
            && state.step == Step::Main1
            && matches!(decision, Decision::CastSpellOrPass { .. }) =>
        {
            None
        }
        Decision::CastSpellOrPass { player, .. } if *player == opponent && !cast => {
            cast = true;
            Some(Action::CastSpell(oculus))
        }
        Decision::CastSpellOrPass { .. } => Some(Action::Pass),
        Decision::ChooseCostTargets { candidates, .. } => {
            Some(Action::ChooseCostTarget(candidates[0]))
        }
        // Manifest dread: the looked-at `card`.
        Decision::ChooseEffectTargets { legal_targets, .. } => Some(Action::ChooseEffectTarget(
            legal_targets
                .iter()
                .copied()
                .find(|target| {
                    matches!(target, crate::state::Target::Object(object)
                        if state.objects.get(*object).card_def == manifest)
                })
                .unwrap_or(legal_targets[0]),
        )),
        Decision::ChooseEffectOption { .. } => Some(Action::ChooseEffectOption(0)),
        Decision::DeclareAttackers { .. } => Some(Action::DeclareAttackers(Vec::new())),
        Decision::DeclareBlockers { .. } => Some(Action::DeclareBlockers(Vec::new())),
        Decision::OrderTriggers { pending, .. } => {
            Some(Action::OrderTriggers((0..pending.len()).collect()))
        }
        other => panic!("the manifest setup: {other:?}"),
    });
    let manifested = state.players[opponent.index()]
        .battlefield
        .iter()
        .copied()
        .find(|&object| state.objects.get(object).v4.face_down_v1.is_some())
        .expect("Oculus manifested a card");
    assert_eq!(
        state.objects.get(manifested).card_def,
        manifest,
        "the opponent manifested the fixture's card"
    );
    (state, manifested)
}

/// FlatV9 exports the non-looker's observation. Infoset v2 and v3 refuse
/// the active face-down permanent in exactly the same words in both games.
fn ornament_view_v1(run: &RunV1, card: ObjectId) -> (Vec<ActionSemanticV1>, serde_json::Value) {
    let state = run.state();
    assert!(state.objects.get(card).v4.face_down_v1.is_some());
    let decision = decision_v1(&run.session);
    assert_eq!(player_of_v1(decision.acting_player), run.actor);
    check_manifest_refusal(state, run.actor);
    let export = run.session.flat_v9_observation_json_v1(decision).unwrap();
    (run.session.actor_visible_semantics_v9().unwrap(), export)
}

fn check_manifest_refusal(state: &GameState, viewer: PlayerId) {
    use crate::infoset_v1::{
        export_reveal_v4, export_v2, export_v3, ExportErrorV1, ExportInputV1, RefusalCodeV1,
    };
    let mut lists = [Vec::new(), Vec::new()];
    for (_, object) in state.objects.iter() {
        if !object.v4.is_token {
            lists[object.owner.index()].push(object.card_def);
        }
    }
    for list in &mut lists {
        list.sort_unstable();
    }
    let input = ExportInputV1 {
        state,
        journal: state.observation_journal.notes(),
        viewer,
        decklists: [&lists[0], &lists[1]],
        marks: None,
    };
    let mut results = vec![export_v2(&input), export_v3(&input)];
    if state.reveal_meaning_v3.enabled() {
        results.push(export_reveal_v4(&input));
    }
    for result in results {
        assert_eq!(
            result.unwrap_err(),
            ExportErrorV1::refuse(
                RefusalCodeV1::R2,
                "active face-down object is not representable in infoset v2",
            )
        );
    }
}

/// Reconstruct the older driver's record at the first dredge prompt. It
/// counted printed definitions, even for an opponent's nameless manifest.
/// Only a full save has this record. The non-looker gets no v2-v4 payload.
fn check_older_ornament_draw(hidden: &str, bottom: &str) {
    use crate::eternal_cards_v1::owned_draws_v1::JournalV1;
    use crate::event::CommittedEvent;
    use crate::state::Target;
    const ORNAMENT: &str = "Bonder's Ornament";
    for actor in SEATS {
        let other = actor.opponent();
        let (mut state, _) = manifest_with_journal_v1(actor, hidden, true);
        put(&mut state, other, bottom, Zone::Library);
        let source = put(&mut state, actor, ORNAMENT, Zone::Battlefield);
        let thug = put(&mut state, actor, "Golgari Thug", Zone::Graveyard);
        add_mana_v1(&mut state, actor, &[(ManaColor::C, 4)]);
        assert!(state.players[actor.index()].library.len() >= 4);
        engine::issue_and_step_for_test(&mut state, Action::ActivateAbility(source, 0)).unwrap();
        drive_v1(&mut state, |_, decision| match decision {
            Decision::CastSpellOrPass { .. } => Some(Action::Pass),
            Decision::ChooseEffectTargets {
                player,
                legal_targets,
                ..
            } if *player == actor && *legal_targets == [Target::Object(thug)] => None,
            other => panic!("expected the Thug dredge prompt, got {other:?}"),
        });
        let prompt = engine::advance_until_decision(&mut state);
        let hands = |s: &GameState| SEATS.map(|p| s.players[p.index()].hand.len());
        let before = hands(&state);
        assert!(state.reveal_meaning_v3.enabled());
        check_manifest_refusal(&state, actor);

        let mut records = 0;
        for event in state.engine.event_history.iter_mut() {
            let CommittedEvent::EternalOwnedDrawV1 { journal } = event else {
                continue;
            };
            if let JournalV1::BonderResolutionV1 {
                first, eligible, ..
            } = &mut **journal
            {
                assert_eq!(*first, actor);
                assert!(eligible[actor.index()]);
                eligible[other.index()] = hidden == ORNAMENT;
                records += 1;
            }
        }
        assert_eq!(records, 1);
        check_manifest_refusal(&state, actor);
        let bytes = serde_json::to_vec(&state).unwrap();
        let mut loaded: GameState = serde_json::from_slice(&bytes).unwrap();
        let answer = Action::ChooseEffectTarget(Target::Object(thug));
        if hidden == ORNAMENT {
            let mechanic = engine::UnsupportedMechanic::InvalidEffectContinuation;
            assert_eq!(
                engine::advance_until_decision(&mut loaded),
                Decision::Halted { mechanic, source }
            );
            assert!(engine::step(&mut loaded, answer).is_err());
            assert_eq!(loaded.engine.halted.take(), Some((mechanic, source)));
            assert!(serde_json::to_vec(&loaded).unwrap() == bytes);
        } else {
            assert_eq!(engine::advance_until_decision(&mut loaded), prompt);
            engine::step(&mut loaded, answer).unwrap();
            assert!(matches!(
                engine::advance_until_decision(&mut loaded),
                Decision::CastSpellOrPass { .. }
            ));
            assert_eq!(loaded.objects.get(thug).zone, Zone::Hand);
            let after = hands(&loaded);
            assert_eq!(after[actor.index()], before[actor.index()] + 1);
            assert_eq!(after[other.index()], before[other.index()]);
        }
    }
}

#[test]
fn issue1872_older_full_save_with_a_manifested_ornament_stops_at_dredge() {
    check_older_ornament_draw("Bonder's Ornament", "Forest");
}

#[test]
fn issue1872_older_full_save_with_a_manifested_forest_resumes_at_dredge() {
    check_older_ornament_draw("Forest", "Bonder's Ornament");
}

/// The activating player sees the same menu and exported observation whether
/// Oculus manifested an Ornament or a Forest. The other card is still hidden
/// in the library, so the public decklists are the same too.
fn check_manifested_ornament_v1(phased: bool) {
    const ORNAMENT: &str = "Bonder's Ornament";
    for actor in SEATS {
        let other = actor.opponent();
        let games = [(ORNAMENT, "Forest"), ("Forest", ORNAMENT)].map(|(hidden, bottom)| {
            let (mut state, manifest) = manifested_state_v1(actor, hidden);
            put(&mut state, other, bottom, Zone::Library);
            let source = put(&mut state, actor, ORNAMENT, Zone::Battlefield);
            add_mana_v1(&mut state, actor, &[(ManaColor::C, 4)]);
            let charm = phased.then(|| {
                add_mana_v1(&mut state, actor, &[(ManaColor::U, 1)]);
                put(&mut state, actor, "Vision Charm", Zone::Hand)
            });
            let mut run = RunV1::cube(label_v1("manifest-ornament", actor), actor, state);
            run.take("activate Ornament", activate_v1(source, Some(0)));
            if let Some(charm) = charm {
                run.take("cast Vision Charm", cast_v1(charm));
                run.take("phase out an artifact", |row| {
                    matches!(row, ActionSemanticV1::ChooseSpellMode { mode_index: 2, .. })
                });
                run.take("phase out the Ornament", object_target_v1(source));
                run.take("pass", is_pass_v1);
                run.take("pass", is_pass_v1);
            }
            let phased_out = crate::state::object_is_phased_out(run.state(), source);
            assert_eq!(phased_out, phased);
            assert_eq!(run.state().stack.len(), 1);
            assert_eq!(run.state().stack[0].source, source);

            let bytes = serde_json::to_vec(run.state()).unwrap();
            let state = serde_json::from_slice(&bytes).unwrap();
            let loaded = RunV1::cube(label_v1("loaded-ornament", actor), actor, state);
            [run, loaded].map(|mut run| {
                let waiting = ornament_view_v1(&run, manifest);
                let hands = |run: &RunV1| {
                    [actor, other].map(|seat| run.state().players[seat.index()].hand.len())
                };
                let [mine, theirs] = hands(&run);
                run.settle(|_, _| None);
                assert_eq!(hands(&run), [mine + usize::from(!phased), theirs]);
                let menus: Vec<_> = run
                    .visits
                    .iter()
                    .filter(|visit| visit.seat == "actor")
                    .map(|visit| visit.menu_sha256.clone())
                    .collect();
                (waiting, menus, ornament_view_v1(&run, manifest))
            })
        });
        assert_eq!(games[0], games[1], "{actor:?}, phased {phased}");
    }
}

#[test]
fn issue1872_a_manifested_ornament_does_not_draw_when_the_source_phases_out() {
    check_manifested_ornament_v1(true);
}

#[test]
fn issue1872_only_the_face_up_ornament_draws() {
    check_manifested_ornament_v1(false);
}

/// A run's label for the manifested `card`: the base label for the keys'
/// Forest, a suffixed one for a substituted card.
fn manifest_label_v1(name: &str, card: &str, actor: PlayerId) -> String {
    if card == "Forest" {
        label_v1(name, actor)
    } else {
        label_v1(
            &format!("{name}-{}", card.to_lowercase().replace(' ', "-")),
            actor,
        )
    }
}

/// Every decision of `seat` with its FlatV9 tensor digest.
fn seat_digests_v1(run: &RunV1, seat: &str) -> Vec<(String, Option<String>)> {
    run.visits
        .iter()
        .filter(|visit| visit.seat == seat)
        .map(|visit| (visit.menu.clone(), visit.digest.clone()))
        .collect()
}

/// R2: the actor's Firebolt targets the opponent's manifested creature.
fn firebolt_manifest_v1(actor: PlayerId, card: &str) -> RunV1 {
    let (mut state, manifested) = manifested_state_v1(actor, card);
    let firebolt = put(&mut state, actor, "Firebolt", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 1)]);
    let mut run = RunV1::cube(
        manifest_label_v1("cr-r2-firebolt-manifest", card, actor),
        actor,
        state,
    );
    run.take("cast Firebolt", cast_v1(firebolt));
    run.take(
        "target the manifested creature",
        object_target_v1(manifested),
    );
    run.settle(|_, _| None);
    run
}

/// R3: the opponent attacks with its manifested creature and the actor,
/// holding a Myr Enforcer, decides whether to block it.
fn manifest_attacker_v1(actor: PlayerId, card: &str) -> RunV1 {
    let (mut state, manifested) = manifested_state_v1(actor, card);
    put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
    let mut run = RunV1::cube(
        manifest_label_v1("cr-r3-manifest-attacker", card, actor),
        actor,
        state,
    );
    // The actor's turn passes without an attack; on the opponent's turn the
    // manifested creature attacks alone and the actor blocks it.
    let mut blocked = false;
    for _ in 0..128 {
        let menu = run.menu();
        if blocked && run.state().step == Step::Main2 && menu.iter().any(is_pass_v1) {
            run.visit();
            break;
        }
        if menu
            .iter()
            .any(|row| matches!(row, ActionSemanticV1::ChooseBlockerInclusion { .. }))
        {
            blocked = true;
        }
        let index = menu
            .iter()
            .position(|row| match row {
                ActionSemanticV1::ChooseAttackerInclusion {
                    attacker, include, ..
                } => (attacker.arena_id == manifested.0) == *include,
                ActionSemanticV1::ChooseBlockerInclusion { include, .. } => *include,
                _ => false,
            })
            .or_else(|| menu.iter().position(is_pass_v1))
            .unwrap_or(0);
        run.answer(index);
    }
    assert!(
        run.visits
            .iter()
            .any(|visit| visit.menu.starts_with("choose_blocker_inclusion")),
        "{}",
        run.text()
    );
    run
}

/// The runs hold the B3 base matrix (FlatV4, V7, V8 and V3 give the base's
/// outcome everywhere and every base success keeps its FlatV9 tensors),
/// encode every visited decision and hold B21 at every admitted one.
fn assert_cr_admitted_v1(runs: &[RunV1]) {
    assert_base_matrix_v1(runs, None);
    for run in runs {
        eprintln!("{}", run.text());
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
        if let Some((step, failure)) = run.invariance.first() {
            panic!(
                "{}: B21 fails at the admitted decision at step {step}: {failure}\n{}",
                run.label,
                run.text()
            );
        }
    }
}

/// The non-looker's views while the manifested card is face down: up to its
/// last decision only FlatV9 admits (the card dies face up afterwards, and a
/// graveyard card is public).
fn face_down_views_v1(run: &RunV1) -> Vec<(String, Option<String>)> {
    let views = seat_digests_v1(run, "actor");
    let actor_visits: Vec<_> = run
        .visits
        .iter()
        .filter(|visit| visit.seat == "actor")
        .collect();
    let last = actor_visits
        .iter()
        .rposition(|visit| visit.predecessor != OutcomeV1::Encodes)
        .unwrap_or_else(|| panic!("an admitted face-down decision\n{}", run.text()));
    views[..=last].to_vec()
}

/// B41: another manifested card leaves every decision of the non-looker,
/// the actor, byte-identical while the card is face down.
fn assert_face_down_substitution_v1(make: impl Fn(PlayerId, &str) -> RunV1) {
    for actor in SEATS {
        let (forest, island) = (make(actor, "Forest"), make(actor, "Island"));
        assert_eq!(
            face_down_views_v1(&forest),
            face_down_views_v1(&island),
            "{}\n{}",
            forest.text(),
            island.text()
        );
        assert_ne!(
            seat_digests_v1(&forest, "opponent"),
            seat_digests_v1(&island, "opponent"),
            "the controller looks at its manifested card"
        );
    }
}

/// R2 (B41): the non-looker's Firebolt targets the manifested creature. Its
/// target menu encodes with the face-down sentinel in the action object, as
/// the scorer's row has it, and resolves end to end with no stale binding.
#[test]
fn flat_v9_cr_r2_face_down_target_encodes_for_the_non_looker() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .map(|actor| firebolt_manifest_v1(actor, "Forest"))
        .collect();
    assert_cr_admitted_v1(&runs);
    for run in &runs {
        assert!(
            run.visits.iter().any(|visit| visit.seat == "actor"
                && visit.menu.starts_with("choose_target")
                && visit.predecessor != OutcomeV1::Encodes),
            "the non-looker's face-down target menu is one only FlatV9 admits\n{}",
            run.text()
        );
    }
    assert_face_down_substitution_v1(firebolt_manifest_v1);
}

/// B41's R3 condition, on the original capture (final review): `u58/j70/s0`
/// at P1's policy step 843 establishes attacker 25 face down. The capture
/// (`data/flat_policy_v9/r3_capture_u58_j70_s0.json`, an extract of the
/// diagnostic replay's `invalid-blocker.capture.json` with that file's
/// SHA-256) refused the defender P1's blocker inclusion against ObjectId(25),
/// whose public reference in every candidate names the face-down sentinel.
/// Its own record of object 25 is face down, looked at only by its
/// controller P0, and entered the battlefield from the library (manifest
/// dread), among the two declared attackers. That is the shape
/// `manifest_attacker_v1` plays. The source member is committed byte for
/// byte beside the extract (`r3_capture_u58_j70_s0.source.json`, round 7):
/// its SHA-256 is the one the extract records, and every extracted field
/// derives from it.
#[test]
fn flat_v9_cr_r3_capture_has_attacker_25_face_down() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../data/flat_policy_v9/r3_capture_u58_j70_s0.json"
    );
    let extract: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let capture = &extract["capture"];
    let source_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../data/flat_policy_v9/r3_capture_u58_j70_s0.source.json"
    );
    let raw = std::fs::read(source_path).unwrap();
    let digest = format!("{:x}", Sha256::digest(&raw));
    assert_eq!(
        digest,
        "2b1e82e99e1eeab1c21d889288dabb760bb19d4077f3bbc445ac6f982243ea9a"
    );
    assert_eq!(
        extract["source"],
        serde_json::json!({
            "archive": "r3-attacker-history.tar",
            "member": "diagnostic-replays/invalid-blocker.capture.json",
            "sha256": digest,
        })
    );
    let source: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    let copied = [
        "schema",
        "stage",
        "decision_kind",
        "actor",
        "policy_step",
        "environment_revision",
        "physical_decision_id",
        "turn",
        "step",
        "detail",
        "origin_debug",
    ];
    let mut keys: Vec<&str> = capture
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    let mut wanted: Vec<&str> = copied.iter().copied().chain(["candidates"]).collect();
    wanted.sort_unstable();
    assert_eq!(keys, wanted);
    for key in copied {
        assert_eq!(capture[key], source[key], "{key}");
    }
    let semantics: Vec<_> = source["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|candidate| candidate["semantic"].clone())
        .collect();
    assert_eq!(capture["candidates"], serde_json::Value::Array(semantics));
    let history = &source["flat_v9_refusal_detail_v1"]["detail"]["r3_history"];
    assert_eq!(extract["attacker"], history["object"]);
    assert_eq!(extract["combat"], history["combat"]);
    let events: Vec<_> = history["history"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event.as_str().unwrap().contains("ObjectId(25)"))
        .cloned()
        .collect();
    assert_eq!(
        extract["attacker_history"],
        serde_json::Value::Array(events)
    );
    assert_eq!(extract["key"], "u58/j70/s0");
    assert_eq!(capture["policy_step"], 843);
    assert_eq!(capture["actor"], 1);
    assert_eq!(capture["decision_kind"], "BlockerInclusion");
    assert_eq!(capture["detail"], "InvalidReference");
    let sentinel = crate::card_def::card_id_by_name("Face-down creature").unwrap();
    let candidates = capture["candidates"].as_array().unwrap();
    assert!(!candidates.is_empty());
    for candidate in candidates {
        assert_eq!(candidate["action_kind"], "choose_blocker_inclusion");
        assert_eq!(candidate["attacker"]["arena_id"], 25);
        assert_eq!(candidate["attacker"]["controller"], "p0");
        assert_eq!(candidate["attacker"]["card_db_id"], u64::from(sentinel));
    }
    let attacker = &extract["attacker"];
    assert_eq!(attacker["controller"], 0);
    assert_eq!(attacker["zone"], "Battlefield");
    assert_eq!(
        attacker["v4"]["face_down_v1"]["lookers"], 1,
        "face down, looked at only by its controller P0"
    );
    assert!(
        extract["attacker_history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event
                .as_str()
                .unwrap()
                .starts_with("ZoneChange { object: ObjectId(25), from: Library, to: Battlefield")),
        "{extract}"
    );
    assert!(extract["combat"]
        .as_str()
        .unwrap()
        .contains("attackers: [ObjectId(35), ObjectId(25)]"));
}

/// R3 (B41, the capture's cause): the defender, a non-looker, decides
/// whether to block a land manifested face down by Abhorrent Oculus's
/// manifest dread. Its blocker inclusion encodes with the face-down sentinel
/// in the action object and applies end to end; the controller's own attack
/// keeps the real card it looked at.
#[test]
fn flat_v9_cr_r3_face_down_attacker_encodes_for_the_defender() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .map(|actor| manifest_attacker_v1(actor, "Forest"))
        .collect();
    assert_cr_admitted_v1(&runs);
    let sentinel = crate::card_def::card_id_by_name("Face-down creature").unwrap();
    let forest = crate::card_def::card_id_by_name("Forest").unwrap();
    for run in &runs {
        let inclusions: Vec<_> = run
            .visits
            .iter()
            .filter(|visit| {
                visit.seat == "actor" && visit.menu.starts_with("choose_blocker_inclusion")
            })
            .collect();
        assert!(
            inclusions
                .iter()
                .any(|visit| visit.predecessor != OutcomeV1::Encodes),
            "the defender's blocker inclusion is one only FlatV9 admits\n{}",
            run.text()
        );
        for visit in inclusions {
            // The action objects carry the sentinel's token, never the
            // manifested Forest's (card tokens are card ids plus one).
            let export = visit.export.as_ref().expect("an encoded decision exports");
            let tokens: Vec<u64> = export["tensor"]["action_ref_card_ids"]
                .as_array()
                .expect("action reference tokens")
                .iter()
                .map(|token| token.as_u64().unwrap())
                .collect();
            assert!(tokens.contains(&(u64::from(sentinel) + 1)), "{tokens:?}");
            assert!(!tokens.contains(&(u64::from(forest) + 1)), "{tokens:?}");
            // Every reference the menu names for the attacker is the sentinel.
            for action in export["legal_actions"].as_array().unwrap() {
                assert_eq!(
                    action["semantic"]["attacker"]["card_db_id"].as_u64(),
                    Some(u64::from(sentinel)),
                    "{action}"
                );
            }
        }
    }
    assert_face_down_substitution_v1(manifest_attacker_v1);
}

/// #1716: an Aura card that manifest dread put onto the battlefield stays
/// there face down, attacks and can be blocked. Every decision encodes and
/// survives its rebuilds, and the defender sees the same as with a Forest.
#[test]
fn issue1716_flat_v9_reads_a_manifested_aura_card_like_any_other() {
    for actor in SEATS {
        let forest = manifest_attacker_v1(actor, "Forest");
        let face_down = face_down_views_v1(&forest);
        for card in ["Swift Reconfiguration", "Animate Dead"] {
            let run = manifest_attacker_v1(actor, card);
            assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
            if let Some((step, failure)) = run.invariance.first() {
                panic!("{card}, step {step}: {failure}\n{}", run.text());
            }
            // The rest shows the card face up in its owner's graveyard.
            let mut views = seat_digests_v1(&run, "actor");
            views.truncate(face_down.len());
            assert_eq!(views, face_down, "{}\n{}", run.text(), forest.text());
        }
    }
}

/// #1716: the same plays, saved and loaded at every decision of both players. The
/// loaded game asks the same player the same, and FlatV9 reads it the same, also where
/// an older encoder reads the decision too.
#[test]
fn issue1716_flat_v9_reads_a_manifested_aura_card_the_same_after_every_load() {
    for actor in SEATS {
        for card in ["Swift Reconfiguration", "Animate Dead"] {
            let played = manifest_attacker_v1(actor, card);
            let (mut state, manifested) = manifested_state_v1(actor, card);
            put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
            let label = manifest_label_v1("cr-r3-manifest-loaded", card, actor);
            let mut run = RunV1::cube(label, actor, state);
            // The questions while the card was face down, by player.
            let mut face_down = Vec::new();
            for visit in &played.visits {
                assert_eq!(run.visit(), OutcomeV1::Encodes, "{}", run.text());
                let now = run.visits.last().unwrap();
                assert_eq!(now.menu_sha256, visit.menu_sha256, "{}", run.text());
                let bytes = serde_json::to_vec(run.state()).unwrap();
                let saved: GameState = serde_json::from_slice(&bytes).unwrap();
                let loaded = rebuilt_at_v1(&run.session, saved, &[], &now.substeps).unwrap();
                let asked = [&run.session, &loaded].map(|session| {
                    let asked = decision_v1(session);
                    (
                        asked.acting_player,
                        asked.substep_index,
                        asked.substep_count,
                    )
                });
                assert_eq!(asked[0], asked[1], "{}", run.text());
                assert_eq!(
                    loaded.diagnostic_current_action_semantics().unwrap(),
                    run.menu()
                );
                let digest = imported_digest_v1(&loaded).unwrap();
                assert_eq!(now.digest.as_ref(), Some(&digest), "{}", run.text());

                let shown = run.state().objects.get(manifested);
                if shown.zone == Zone::Battlefield && shown.v4.face_down_v1.is_some() {
                    face_down.push((now.seat, now.menu.clone()));
                }
                if let Some(answer) = visit.answer {
                    run.answer(usize::try_from(answer).unwrap());
                }
            }
            let asked = |seat: &str, kind: &str| {
                face_down
                    .iter()
                    .any(|(player, menu)| *player == seat && menu.contains(kind))
            };
            assert!(
                asked("opponent", "choose_attacker_inclusion"),
                "{face_down:?}"
            );
            assert!(asked("actor", "choose_blocker_inclusion"), "{face_down:?}");
        }
    }
}

/// A question, its menu, and the digest of FlatV9's input for it.
type AskedV1 = (
    crate::rl_session::FastActorDecisionV1,
    Vec<ActionSemanticV1>,
    String,
);

/// The play of `manifest_attacker_v1` while `card` is face down, saved and loaded
/// at every decision: what the loaded games ask the actor, and what they ask the
/// opponent, who looked at the card.
fn loaded_manifest_views_v1(actor: PlayerId, card: &str) -> [Vec<AskedV1>; 2] {
    let played = manifest_attacker_v1(actor, card);
    let (mut state, manifested) = manifested_state_v1(actor, card);
    put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
    let label = manifest_label_v1("cr-r3-manifest-twins", card, actor);
    let mut run = RunV1::cube(label, actor, state);
    let [mut actors, mut opponents] = [Vec::new(), Vec::new()];
    for visit in &played.visits {
        assert_eq!(run.visit(), OutcomeV1::Encodes, "{}", run.text());
        let now = run.visits.last().unwrap();
        let bytes = serde_json::to_vec(run.state()).unwrap();
        let saved: GameState = serde_json::from_slice(&bytes).unwrap();
        let hidden = saved.objects.get(manifested);
        if hidden.zone != Zone::Battlefield || hidden.v4.face_down_v1.is_none() {
            break;
        }
        // Each save has its own hidden card.
        assert_eq!(
            Some(hidden.card_def),
            crate::card_def::card_id_by_name(card)
        );
        let loaded = rebuilt_at_v1(&run.session, saved, &[], &now.substeps).unwrap();
        let asked = (
            decision_v1(&loaded),
            loaded.diagnostic_current_action_semantics().unwrap(),
            imported_digest_v1(&loaded).unwrap(),
        );
        if now.seat == "actor" {
            actors.push(asked);
        } else {
            opponents.push(asked);
        }
        if let Some(answer) = visit.answer {
            run.answer(usize::try_from(answer).unwrap());
        }
    }
    [actors, opponents]
}

/// #1716: two games that differ only in the face-down card, an Aura card or a Forest,
/// both saved and loaded at every decision. The loaded games ask the player who never
/// saw the card the same questions, with the same menus and the same input for FlatV9.
#[test]
fn issue1716_flat_v9_reads_loaded_games_with_different_face_down_cards_the_same() {
    for actor in SEATS {
        let forest = loaded_manifest_views_v1(actor, "Forest");
        assert!(
            forest[0].iter().any(|(_, menu, _)| menu
                .iter()
                .any(|row| matches!(row, ActionSemanticV1::ChooseBlockerInclusion { .. }))),
            "{actor:?} is asked to block the face-down card"
        );
        for card in ["Swift Reconfiguration", "Animate Dead"] {
            let aura = loaded_manifest_views_v1(actor, card);
            assert_eq!(aura[0].len(), forest[0].len(), "{card}, {actor:?}");
            for (at, (aura, forest)) in aura[0].iter().zip(&forest[0]).enumerate() {
                assert_eq!(aura, forest, "{card}, {actor:?}, decision {at}");
            }
            // The opponent looked at the card, so their input may tell the two apart.
            assert_ne!(aura[1], forest[1], "{card}, {actor:?}");
        }
    }
}

/// Round-5 delta review, finding 1, where B21 runs: the defender holds two
/// Myr Enforcers against the manifested attacker, so its blocker inclusion
/// is a two-candidate scan only the non-looker's FlatV9 admits; it includes
/// the first candidate and excludes the second. At the second, B21's
/// rebuilds restore the scan's cursor and selection and replay none of the
/// prefix, so B21 holds; a record of both substeps reads back with B21
/// checked at each, the reader's own rebuild replaying the prefix.
#[test]
fn flat_v9_cr_r3_partial_blocker_scan_holds_b21() {
    let root = std::env::temp_dir().join(format!(
        "mtg-kernel-flat-v9-cr-partial-blocks-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    for actor in SEATS {
        let (mut state, manifested) = manifested_state_v1(actor, "Forest");
        for _ in 0..2 {
            put(&mut state, actor, "Myr Enforcer", Zone::Battlefield);
        }
        let mut session = cube_session_v1(state);
        let mut visits = Vec::new();
        let mut substeps: Vec<u32> = Vec::new();
        for _ in 0..128 {
            let crate::rl_session::FastActorResponseV1::Decision(d) = session.current_response()
            else {
                break;
            };
            let menu = session.diagnostic_current_action_semantics().unwrap();
            let blocking = menu
                .iter()
                .any(|row| matches!(row, ActionSemanticV1::ChooseBlockerInclusion { .. }));
            if blocking {
                assert_eq!(usize::try_from(d.substep_index).unwrap(), substeps.len());
                assert_eq!(d.substep_count, 2);
                assert_ne!(
                    predecessor_v1(&session),
                    OutcomeV1::Encodes,
                    "only FlatV9 admits the blocks of a face-down attacker"
                );
                let (tensor, pairs) = encode_v1(&session).unwrap();
                let digest = tensor_digest_v1(&tensor, &pairs);
                assert_eq!(
                    invariance_breaks_v1(&session, Some(&digest), false, &substeps),
                    None,
                    "substep {}",
                    d.substep_index
                );
            }
            let index = menu
                .iter()
                .position(|row| match row {
                    ActionSemanticV1::ChooseAttackerInclusion {
                        attacker, include, ..
                    } => (attacker.arena_id == manifested.0) == *include,
                    ActionSemanticV1::ChooseBlockerInclusion { include, .. } => {
                        *include == substeps.is_empty()
                    }
                    _ => false,
                })
                .or_else(|| menu.iter().position(is_pass_v1))
                .unwrap_or(0);
            let index = u32::try_from(index).unwrap();
            if blocking {
                // Each substep's visit carries the answer then applied (final
                // review, finding 4).
                visits.push(recorded_visit_v1(
                    &session,
                    visits.len(),
                    &substeps,
                    Some(index),
                ));
            }
            session.step(d.episode_id, d.step, index).unwrap();
            if blocking {
                substeps.push(index);
                if substeps.len() == 2 {
                    break;
                }
            }
        }
        assert_eq!(visits.len(), 2, "both blocker candidates were visited");
        let label = label_v1("cr-r3-partial-blocks", actor);
        std::fs::write(
            root.join(format!("{label}.json")),
            serde_json::to_vec(&recorded_record_v1(&label, SESSION_CUBE_RESET_V1, &visits))
                .unwrap(),
        )
        .unwrap();
    }
    let report = read_recorded_states_v1(&root);
    assert_eq!(report.failures, Vec::<String>::new());
    assert_eq!((report.visits, report.checked), (4, 4));
    let _ = std::fs::remove_dir_all(&root);
}

/// B41's historical authority, test-built: no pool card turns a face-up
/// permanent face down, and the pool has no cloak or disguise, so a
/// permanent's own printed activation never waits on the stack with a
/// face-down source. (A granted ability can: Swift Reconfiguration on a
/// manifest gives it Crew 5, whose activation names the face-down source;
/// no fixture plays that line.) The opponent manifests Mother of Runes, and
/// the record is that card's own ability: activated in a copy of the game
/// where the manifest is face up and able to tap, targeting itself, then
/// put on the real game's stack
/// with its source contract captured from the face-down incarnation. The
/// engine resolves it from the card's printed ability, as any printed
/// activation (an ability re-pointed to a card without one has no
/// definition to resolve). No face-up Mother of Runes is in the real game.
/// The non-looker, the actor, decides with that record on the stack.
fn face_down_record_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let (mut state, manifested) = manifested_state_v1(actor, "Mother of Runes");
    // The activation, in a copy of the game where the manifest is face up.
    let mut activated = state.clone();
    let object = activated.objects.get_mut(manifested);
    object.v4.face_down_v1 = None;
    object.summoning_sick = false;
    let mut done = false;
    drive_v1(&mut activated, |state, decision| match decision {
        Decision::CastSpellOrPass {
            player,
            activatable_abilities,
            ..
        } if *player == opponent && !done => {
            done = true;
            let (source, index) = activatable_abilities
                .iter()
                .copied()
                .find(|(source, _)| *source == manifested)
                .expect("Mother of Runes' ability");
            Some(Action::ActivateAbility(source, index))
        }
        Decision::ChooseTargets { .. } => Some(Action::ChooseTarget(crate::state::Target::Object(
            manifested,
        ))),
        Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => None,
        Decision::CastSpellOrPass { .. } => Some(Action::Pass),
        other => panic!("Mother of Runes' activation: {other:?}"),
    });
    let mut ability = activated
        .stack
        .iter()
        .find(|item| item.source == manifested)
        .cloned()
        .expect("the activation waits on the stack");
    // Test-built: the record names the face-down incarnation.
    let contract = crate::state::AbilitySourceContractV4::capture(&state, manifested);
    ability.v4.ability_source_contract = Some(contract);
    state.stack.push(ability);
    let mut run = RunV1::cube(label_v1("cr-r-face-down-record", actor), actor, state);
    run.settle(|_, _| None);
    run
}

/// The stack record's encoded endpoint in a non-looker's `tensor`: exactly
/// one stack-target edge, whose source node carries `sentinel` and is its
/// target too.
fn assert_record_endpoint_v1(tensor: &serde_json::Value, sentinel: u64, run: &RunV1) {
    let ints = |field: &str| -> Vec<u64> {
        tensor[field]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_u64().unwrap())
            .collect()
    };
    let (ids, sources, targets) = (
        ints("object_card_ids"),
        ints("edge_source_indices"),
        ints("edge_target_indices"),
    );
    let features: Vec<f64> = tensor["edge_features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_f64().unwrap())
        .collect();
    assert!(!sources.is_empty(), "{}", run.text());
    let width = features.len() / sources.len();
    let role = crate::flat_policy_v2::FlatRelationRoleV2::StackTarget as usize;
    let edges: Vec<(usize, usize)> = (0..sources.len())
        .filter(|&edge| features[edge * width + role] == 1.0)
        .map(|edge| {
            (
                usize::try_from(sources[edge]).unwrap(),
                usize::try_from(targets[edge]).unwrap(),
            )
        })
        .collect();
    assert_eq!(edges.len(), 1, "one stack-target edge\n{}", run.text());
    let (source, target) = edges[0];
    assert_eq!(
        ids[source],
        sentinel,
        "the record's endpoint carries the sentinel\n{}",
        run.text()
    );
    assert_eq!(source, target, "{}", run.text());
}

/// B41: with a record naming the face-down incarnation on the stack, every
/// decision of the non-looker encodes with the sentinel wherever the record
/// shows (never the manifested Mother of Runes' token), and the record's
/// encoded endpoint is the face-down incarnation's sentinel node; the
/// looker's decisions keep base's outcome, refusal or success.
#[test]
fn flat_v9_cr_r_face_down_record_keeps_its_registered_authority() {
    let mother = crate::card_def::card_id_by_name("Mother of Runes").unwrap();
    let sentinel = u64::from(crate::card_def::card_id_by_name("Face-down creature").unwrap()) + 1;
    for actor in SEATS {
        let run = face_down_record_v1(actor);
        eprintln!("{}", run.text());
        for visit in &run.visits {
            if visit.seat == "actor" {
                assert_eq!(visit.outcome, OutcomeV1::Encodes, "{}", run.text());
                let export = visit.export.as_ref().expect("an encoded decision exports");
                if visit.step == run.visits[0].step {
                    // The encoded record endpoint (final review, finding 5):
                    // while the record waits, its one stack-target edge
                    // leaves the face-down incarnation's node, which carries
                    // the sentinel, and targets that node (Mother of Runes
                    // targets itself).
                    assert_record_endpoint_v1(&export["tensor"], sentinel, &run);
                }
                for field in ["object_card_ids", "action_ref_card_ids"] {
                    let tokens: Vec<u64> = export["tensor"][field]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|token| token.as_u64().unwrap())
                        .collect();
                    assert!(
                        !tokens.contains(&(u64::from(mother) + 1)),
                        "{field}: {tokens:?}"
                    );
                }
            } else {
                assert_eq!(
                    visit.outcome == OutcomeV1::Encodes,
                    visit.predecessor == OutcomeV1::Encodes,
                    "the looker keeps base's outcome\n{}",
                    run.text()
                );
            }
        }
    }
}

// ---- B41, the natural lines: an ability granted to a face-down permanent ----------
//
// No pool card turns a face-up permanent face down, so a face-down source
// reaches the stack naturally only through an ability granted to a manifest.
// The pool has two such grants: Swift Reconfiguration (an Aura: the
// enchanted permanent is a Vehicle artifact with Crew 5) and Agatha's Soul
// Cauldron (a static grant: creatures you control with +1/+1 counters have
// the activated abilities of the creature cards it exiled). Each is played
// from Abhorrent Oculus's manifest dread to the stack.

/// The opponent's Abhorrent Oculus, whose manifest dread made the manifest.
fn oculus_v1(state: &GameState, opponent: PlayerId) -> ObjectId {
    let oculus = crate::card_def::card_id_by_name("Abhorrent Oculus").unwrap();
    state.players[opponent.index()]
        .battlefield
        .iter()
        .copied()
        .find(|&object| state.objects.get(object).card_def == oculus)
        .expect("Abhorrent Oculus on the battlefield")
}

/// Asserts the live stack's top item is a record of the face-down
/// `manifested` (its source and source contract name the face-down
/// incarnation) and returns it.
fn face_down_record_on_top_v1(run: &RunV1, manifested: ObjectId) -> crate::state::StackItem {
    let state = run.state();
    let item = state
        .stack
        .last()
        .cloned()
        .unwrap_or_else(|| panic!("{}: an empty stack\n{}", run.label, run.text()));
    assert_eq!(item.source, manifested, "{}", run.text());
    assert!(state.objects.get(manifested).v4.face_down_v1.is_some());
    assert_eq!(
        item.v4.ability_source_contract,
        Some(crate::state::AbilitySourceContractV4::capture(
            state, manifested
        )),
        "the record names the face-down incarnation"
    );
    item
}

/// B41, the first natural line: the opponent manifests `card` (manifest
/// dread on the actor's upkeep), flashes Swift Reconfiguration onto the
/// manifest in the actor's main phase, which makes the face-down permanent
/// a Vehicle artifact with Crew 5, and crews it by tapping Oculus. The crew
/// ability waits on the stack with the face-down incarnation as its source
/// while the actor, the non-looker, decides. With `remove`, the actor
/// channels Boseiju, Who Endures at Swift Reconfiguration, which leaves
/// before the crew ability resolves; the ability still resolves from its
/// own record (CR 113.7a).
fn swift_crew_manifest_v1(actor: PlayerId, card: &str, remove: bool) -> RunV1 {
    swift_crew_manifest_in_v1(actor, card, remove, None)
}

/// Final review, finding 1: `swift_crew_manifest_v1`'s line, with the actor
/// (the non-looker) answering the crew ability with Tishana's Tidebinder,
/// whose trigger targets that ability (a stack entry whose captured source
/// is the manifest) and counters it. While the trigger waits, the looker's
/// decisions carry the stack-target edge to the manifest's existing row.
fn swift_crew_tidebinder_v1(actor: PlayerId, card: &str) -> RunV1 {
    swift_crew_manifest_in_v1(actor, card, false, Some(actor))
}

/// Round 7, finding 1 (the looker's side): `swift_crew_manifest_v1`'s line,
/// with the opponent, the looker, answering its own crew ability with
/// Tishana's Tidebinder, so the looker holds the trigger's target menu.
fn swift_crew_looker_tidebinder_v1(actor: PlayerId, card: &str) -> RunV1 {
    swift_crew_manifest_in_v1(actor, card, false, Some(actor.opponent()))
}

/// `tidebinder`: the seat that answers the crew ability with Tishana's
/// Tidebinder, if any.
fn swift_crew_manifest_in_v1(
    actor: PlayerId,
    card: &str,
    remove: bool,
    tidebinder: Option<PlayerId>,
) -> RunV1 {
    let opponent = actor.opponent();
    let (mut state, manifested) = manifested_state_v1(actor, card);
    let oculus = oculus_v1(&state, opponent);
    let swift = put(&mut state, opponent, "Swift Reconfiguration", Zone::Hand);
    add_mana_v1(&mut state, opponent, &[(ManaColor::W, 1)]);
    let boseiju = remove.then(|| {
        add_mana_v1(&mut state, actor, &[(ManaColor::G, 1), (ManaColor::C, 1)]);
        put(&mut state, actor, "Boseiju, Who Endures", Zone::Hand)
    });
    let name = match (remove, tidebinder) {
        (true, _) => "cr-r-swift-crew-removed",
        (false, Some(holder)) if holder == actor => "cr-r-swift-crew-tidebinder",
        (false, Some(_)) => "cr-r-swift-crew-looker-tidebinder",
        (false, None) => "cr-r-swift-crew",
    };
    let tidebinder = tidebinder.map(|holder| {
        add_mana_v1(&mut state, holder, &[(ManaColor::U, 1), (ManaColor::C, 2)]);
        put(&mut state, holder, "Tishana's Tidebinder", Zone::Hand)
    });
    let mut run = RunV1::cube(manifest_label_v1(name, card, actor), actor, state);
    let crew = crate::eternal_cube_c9b_v1::SWIFT_RECONFIGURATION_CREW_INDEX;
    run.pass_until("Swift Reconfiguration on offer", |menu| {
        menu.iter().any(cast_v1(swift))
    });
    run.take("cast Swift Reconfiguration", cast_v1(swift));
    run.take("enchant the manifest", object_target_v1(manifested));
    run.pass_until("Crew 5 on offer", |menu| {
        menu.iter().any(activate_v1(manifested, Some(crew)))
    });
    run.take("crew the manifest", activate_v1(manifested, Some(crew)));
    run.take("tap Abhorrent Oculus", object_target_v1(oculus));
    run.take("finish crewing", is_finish_v1);
    let record = face_down_record_on_top_v1(&run, manifested);
    assert!(record.v4.cauldron_grant.is_empty());
    if let Some(boseiju) = boseiju {
        run.pass_until("Boseiju's channel over the crew ability", |menu| {
            menu.iter().any(activate_v1(boseiju, None))
        });
        run.take("channel Boseiju", activate_v1(boseiju, None));
        run.take("destroy Swift Reconfiguration", object_target_v1(swift));
    }
    if let Some(tidebinder) = tidebinder {
        tidebinder_targets_entry_v1(&mut run, tidebinder, manifested);
        run.settle(|_, _| None);
        // The trigger countered the crew ability: the manifest was never
        // crewed.
        assert!(
            !crate::standard_cards_v1::is_crewed_creature(run.state(), manifested),
            "{}",
            run.text()
        );
        return run;
    }
    run.settle(|_, _| None);
    if remove {
        assert_ne!(run.state().objects.get(swift).zone, Zone::Battlefield);
    }
    // The crew ability resolved from its own record: the manifest is a
    // crewed creature until end of turn. A known engine issue (#1114, not
    // changed here): Crew's effect marks its source crewed, which makes it
    // a creature but not an artifact, so a source that is no longer an
    // artifact when Crew resolves (here, once Swift Reconfiguration has
    // left) stays a non-artifact creature, where the rules (Crew: "becomes
    // an artifact creature until end of turn"; CR 113.7a) make it an
    // artifact creature. The exact engine type set pins that behavior
    // (final review, finding 5): Artifact and Creature while the Aura makes
    // the manifest a Vehicle artifact, Creature alone once it has left.
    assert!(
        crate::standard_cards_v1::is_crewed_creature(run.state(), manifested),
        "the crew ability resolved from its record: the manifest is crewed\n{}",
        run.text()
    );
    let types: Vec<_> = crate::card_def::CardType::ALL
        .into_iter()
        .filter(|&card_type| crate::engine::object_has_type(run.state(), manifested, card_type))
        .collect();
    let expected: &[crate::card_def::CardType] = if remove {
        &[crate::card_def::CardType::Creature]
    } else {
        &[
            crate::card_def::CardType::Creature,
            crate::card_def::CardType::Artifact,
        ]
    };
    assert_eq!(
        types,
        expected,
        "the crewed manifest's engine types (#1114)\n{}",
        run.text()
    );
    run
}

/// B41, the second natural line: the opponent manifests `card`, then
/// activates Agatha's Soul Cauldron at Walking Ballista in its graveyard;
/// the Cauldron's trigger puts a +1/+1 counter on the manifest, which so
/// gains Ballista's activated abilities. The opponent removes that counter
/// to have the manifest deal 1 damage to the actor; the ability waits on the
/// stack with the face-down incarnation as its source and the Cauldron's
/// grant as its provenance while the actor, the non-looker, decides. The
/// cost removed the manifest's only counter, so the grant has ended while
/// the ping waits, and the ping resolves from its record and deals its
/// damage: B41's historical authority, reached naturally.
fn cauldron_manifest_v1(actor: PlayerId, card: &str) -> RunV1 {
    cauldron_manifest_activation_v1(actor, card).0
}

/// `cauldron_manifest_v1`'s run, with the step of the opponent's decision
/// that activates the granted ping.
fn cauldron_manifest_activation_v1(actor: PlayerId, card: &str) -> (RunV1, u64) {
    let opponent = actor.opponent();
    let (mut state, manifested) = manifested_state_v1(actor, card);
    let cauldron = put(
        &mut state,
        opponent,
        "Agatha's Soul Cauldron",
        Zone::Battlefield,
    );
    let ballista = put(&mut state, opponent, "Walking Ballista", Zone::Graveyard);
    let mut run = RunV1::cube(
        manifest_label_v1("cr-r-cauldron-grant", card, actor),
        actor,
        state,
    );
    run.pass_until("Agatha's Soul Cauldron on offer", |menu| {
        menu.iter().any(activate_v1(cauldron, None))
    });
    run.take(
        "activate Agatha's Soul Cauldron",
        activate_v1(cauldron, None),
    );
    run.take("exile Walking Ballista", object_target_v1(ballista));
    run.pass_until("the Cauldron's counter on offer", |menu| {
        menu.iter().any(object_target_v1(manifested))
    });
    run.take(
        "put the counter on the manifest",
        object_target_v1(manifested),
    );
    // Ballista's other ability costs {4}, which the opponent lacks, so the
    // only granted row offered is the counter-removal ping.
    let granted = move |row: &ActionSemanticV1| {
        matches!(row, ActionSemanticV1::ActivateAbility {
            source, granted_ability: crate::rl::GrantedAbilityPublicV1(Some((donor, _))), ..
        } if source.arena_id == manifested.0 && donor.arena_id == ballista.0)
    };
    run.pass_until("Ballista's granted ping on offer", |menu| {
        menu.iter().any(granted)
    });
    assert_eq!(
        run.state().objects.get(manifested).counters.plus1_plus1,
        1,
        "the Cauldron's counter is the manifest's only one"
    );
    run.take("remove the counter to ping", granted);
    let activation = run.visits.last().unwrap().step;
    run.take("ping the actor", player_target_v1(actor));
    let record = face_down_record_on_top_v1(&run, manifested);
    assert!(!record.v4.cauldron_grant.is_empty(), "{}", run.text());
    // The ping's cost removed the manifest's only counter, so the grant has
    // ended while the ping waits: B41's historical authority, reached
    // naturally. The ping must resolve from its record and deal its damage.
    assert_eq!(run.state().objects.get(manifested).counters.plus1_plus1, 0);
    assert!(
        crate::standard_cards_v1::cauldron_granted_abilities(run.state(), manifested).is_empty(),
        "the host no longer has the granted ability"
    );
    let life = run.state().players[actor.index()].life;
    run.settle(|_, _| None);
    assert_eq!(
        run.state().players[actor.index()].life,
        life - 1,
        "the ping resolved from its record and dealt its 1 damage\n{}",
        run.text()
    );
    (run, activation)
}

/// B41 on a natural face-down record: every decision of the non-looker, the
/// actor, encodes and never carries the manifested card's token. The
/// looker's decisions are held to base FlatV9's own outcome by the B3 base
/// matrix (`assert_renumbering_invariant_v1`), not to the predecessors':
/// base FlatV9 already encodes the Cauldron line's decisions with the ping
/// pending, where the FlatV4-generation predecessors refuse.
fn assert_face_down_record_v1(run: &RunV1, card: &str) {
    let card = crate::card_def::card_id_by_name(card).unwrap();
    for visit in run.visits.iter().filter(|visit| visit.seat == "actor") {
        assert_eq!(visit.outcome, OutcomeV1::Encodes, "{}", run.text());
        let export = visit.export.as_ref().expect("an encoded decision exports");
        for field in ["object_card_ids", "action_ref_card_ids"] {
            let tokens: Vec<u64> = export["tensor"][field]
                .as_array()
                .unwrap()
                .iter()
                .map(|token| token.as_u64().unwrap())
                .collect();
            assert!(
                !tokens.contains(&(u64::from(card) + 1)),
                "{} step {}: {field}: {tokens:?}",
                run.label,
                visit.step
            );
        }
    }
}

/// B41: another manifested card leaves every decision of the non-looker
/// byte-identical, while the looker's differ: `a` and `b` with different
/// printed activated abilities, so a granted ability's place cannot carry
/// the hidden card either.
fn assert_face_down_substitution_between_v1(
    make: impl Fn(PlayerId, &str) -> RunV1,
    a: &str,
    b: &str,
) {
    for actor in SEATS {
        let (first, second) = (make(actor, a), make(actor, b));
        // Neither card's token reaches the non-looker (final review,
        // finding 5).
        assert_face_down_record_v1(&first, a);
        assert_face_down_record_v1(&second, b);
        assert_eq!(
            seat_digests_v1(&first, "actor"),
            seat_digests_v1(&second, "actor"),
            "{}\n{}",
            first.text(),
            second.text()
        );
        assert_ne!(
            seat_digests_v1(&first, "opponent"),
            seat_digests_v1(&second, "opponent"),
            "the controller looks at its manifested card"
        );
    }
}

/// B41's first natural line, Swift Reconfiguration's Crew 5 on a manifest,
/// for both seats, with and without the Aura removed while the crew ability
/// waits: the runs hold the B3 base matrix and B21, the record keeps its
/// registered authority (the non-looker never carries the manifested
/// card's token and every decision of its encodes), and another manifested
/// card leaves the non-looker's decisions byte-identical.
#[test]
fn flat_v9_cr_r_swift_crew_names_the_face_down_source() {
    for remove in [false, true] {
        let runs: Vec<_> = SEATS
            .into_iter()
            .map(|actor| swift_crew_manifest_v1(actor, "Lightning Bolt", remove))
            .collect();
        assert_renumbering_invariant_v1(&runs);
        for run in &runs {
            assert_face_down_record_v1(run, "Lightning Bolt");
        }
        assert_face_down_substitution_between_v1(
            |actor, card| swift_crew_manifest_v1(actor, card, remove),
            "Lightning Bolt",
            "Mother of Runes",
        );
    }
}

/// The Cauldron line's manifested cards: Lightning Bolt has no printed
/// activated ability and Mother of Runes has one.
const CAULDRON_CARDS_V1: [&str; 2] = ["Lightning Bolt", "Mother of Runes"];

/// The same Ballista ping has resolved and spent the manifest's only
/// counter. The controller's saved slot follows the printed abilities,
/// but the other player's view must not disclose how many there were.
#[test]
fn issue1506_a_cauldron_ping_does_not_reveal_a_manifests_printed_abilities() {
    use crate::policy_surface_v5::PolicySurfaceV5;
    use crate::rl::observe_policy_v5;

    for viewer in SEATS {
        let [bolt, mother] = CAULDRON_CARDS_V1.map(|card| {
            let run = cauldron_manifest_v1(viewer, card);
            let state = run.state();
            let host = state.players[viewer.opponent().index()]
                .battlefield
                .iter()
                .copied()
                .find(|&id| state.objects.get(id).v4.face_down_v1.is_some())
                .unwrap();
            let loaded: GameState =
                serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
            let views = [state, &loaded].map(|game| {
                let surface = PolicySurfaceV5::new();
                let view = observe_policy_v5(game, &surface, viewer, 0, 0, 0, 1).unwrap();
                let card = view.projection.surface.battlefield[viewer.opponent().index()]
                    .iter()
                    .find(|card| card.stable.arena_id == host.0)
                    .unwrap();
                assert_eq!(card.ability_uses_this_turn.len(), 1);
                (card.ability_uses_this_turn[0].ability_index, view)
            });
            assert_eq!(views[0], views[1], "{viewer:?} after reload");
            views
        });
        assert_eq!(bolt[0].0, mother[0].0, "{viewer:?} sees the same grant");
        assert_eq!(bolt, mother, "{viewer:?} sees the same game");
    }
}

/// The non-looker's decisions of `run` from step `from` on keep base
/// FlatV9's bytes: each is a base FlatV9 success in the B3 base matrix and
/// its live tensors have the base's digest (final review, finding 5). (While
/// the corpus is being recorded the matrix is not read.)
fn assert_non_looker_keeps_base_bytes_from_v1(run: &RunV1, from: u64) {
    if b3_corpus_dir_v1().is_some() {
        return;
    }
    let expected = b3_base_matrix_v1()["runs"]
        .get(&run.label)
        .and_then(serde_json::Value::as_array)
        .unwrap_or_else(|| panic!("{}: not in the B3 base matrix", run.label));
    assert_eq!(expected.len(), run.visits.len(), "{}: visits", run.label);
    let mut checked = 0;
    for (visit, entry) in run.visits.iter().zip(expected) {
        if visit.seat != "actor" || visit.step < from {
            continue;
        }
        assert_eq!(entry["step"].as_u64(), Some(visit.step), "{}", run.label);
        assert_eq!(
            entry["outcomes"][0],
            "Encodes",
            "{} step {}: a base FlatV9 success\n{}",
            run.label,
            visit.step,
            run.text()
        );
        assert_eq!(
            visit.digest.as_deref(),
            entry["v9_digest"].as_str(),
            "{} step {}: the non-looker keeps base FlatV9's bytes (#1116)\n{}",
            run.label,
            visit.step,
            run.text()
        );
        checked += 1;
    }
    assert!(
        checked >= 2,
        "{}: the non-looker decides while the ping waits and after it resolves\n{}",
        run.label,
        run.text()
    );
}

/// B41's second natural line, a Cauldron-granted ability of a manifest, for
/// both seats, with Lightning Bolt and with Mother of Runes manifested. Every
/// run holds the B3 base matrix and B21, and its record keeps its registered
/// authority: every decision of the non-looker encodes and never carries the
/// hidden card's token. Until the opponent activates the granted ping, the
/// non-looker's decisions are byte-identical for the two cards. From the
/// activation on they are not: the Cauldron numbers its granted abilities
/// after the host card's printed ones, and base FlatV9's bytes there already
/// distinguish the two hosts (#1116, a known base behavior), so each run's
/// decisions from the activation on are held to base's bytes instead.
#[test]
fn flat_v9_cr_r_cauldron_grant_names_the_face_down_source() {
    let mut runs = Vec::new();
    let mut activations = Vec::new();
    for actor in SEATS {
        for card in CAULDRON_CARDS_V1 {
            let (run, activation) = cauldron_manifest_activation_v1(actor, card);
            runs.push(run);
            activations.push(activation);
        }
    }
    assert_renumbering_invariant_v1(&runs);
    for ((run, card), &activation) in runs
        .iter()
        .zip(CAULDRON_CARDS_V1.into_iter().cycle())
        .zip(&activations)
    {
        assert_face_down_record_v1(run, card);
        assert_non_looker_keeps_base_bytes_from_v1(run, activation);
    }
    for (pair, activation) in runs.chunks(2).zip(activations.chunks(2)) {
        let [bolt, mother] = pair else {
            unreachable!("two cards for each seat")
        };
        assert_eq!(
            activation[0], activation[1],
            "both lines activate the ping at one step"
        );
        let before = |run: &RunV1| -> Vec<(String, Option<String>)> {
            run.visits
                .iter()
                .filter(|visit| visit.seat == "actor" && visit.step < activation[0])
                .map(|visit| (visit.menu.clone(), visit.digest.clone()))
                .collect()
        };
        assert!(!before(bolt).is_empty(), "{}", bolt.text());
        assert_eq!(
            before(bolt),
            before(mother),
            "{}\n{}",
            bolt.text(),
            mother.text()
        );
        assert_ne!(
            seat_digests_v1(bolt, "opponent"),
            seat_digests_v1(mother, "opponent"),
            "the controller looks at its manifested card"
        );
    }
}

// ---- The looker's views of a manifest (final review, finding 1) --------------------

/// B25 with a manifested candidate: at the actor's main phase the opponent's
/// Flash puts Phantasmal Image, whose copy menu (issued while Flash is
/// suspended) offers the opponent's own manifest, which the opponent looked
/// at. The opponent copies Abhorrent Oculus, then Flash sacrifices the copy.
fn flash_image_manifest_v1(actor: PlayerId, card: &str) -> RunV1 {
    let opponent = actor.opponent();
    let (mut state, manifested) = manifested_state_v1(actor, card);
    let oculus = oculus_v1(&state, opponent);
    let flash = put(&mut state, opponent, "Flash", Zone::Hand);
    let image = put(&mut state, opponent, "Phantasmal Image", Zone::Hand);
    add_mana_v1(&mut state, opponent, &[(ManaColor::U, 2)]);
    let mut run = RunV1::cube(
        manifest_label_v1("cr-i-flash-image-manifest", card, actor),
        actor,
        state,
    );
    run.pass_until("the opponent's Flash on offer", |menu| {
        menu.iter().any(cast_v1(flash))
    });
    run.take("cast Flash", cast_v1(flash));
    run.pass_until("Flash's creature choice", |menu| {
        menu.iter().any(object_target_v1(image))
    });
    run.take("put Phantasmal Image", object_target_v1(image));
    run.finish_if_offered();
    run.visit();
    // The copy menu, in its options form: decline, then one option per
    // creature, the opponent's Oculus and its own manifest (the interposed
    // marker's candidates name each by public reference, B25).
    assert!(
        options_of_v1(&run.menu(), image, 3),
        "the copy menu offers Oculus and the manifest\n{}",
        run.text()
    );
    let candidates = run.visits.last().unwrap().export.as_ref().unwrap()["observation"]
        ["extensions"]["flat_v9"]["interposed_effect_choice"]
        .to_string();
    assert!(
        candidates.contains(&format!("\"arena_id\":{},", manifested.0)),
        "the manifest is a candidate: {candidates}\n{}",
        run.text()
    );
    choose_copy_v1(&mut run, image, oculus);
    run.settle(|_, menu| options_of_v1(menu, flash, 2).then_some(1));
    run
}

/// B39 with a manifested candidate: at the actor's main phase the opponent's
/// Flash puts Phyrexian Metamorph, whose copy entry offers the opponent's own
/// manifest, which the opponent looked at. The opponent declines the copy.
fn flash_metamorph_manifest_v1(actor: PlayerId, card: &str) -> RunV1 {
    let opponent = actor.opponent();
    let (mut state, manifested) = manifested_state_v1(actor, card);
    let flash = put(&mut state, opponent, "Flash", Zone::Hand);
    let metamorph = put(&mut state, opponent, "Phyrexian Metamorph", Zone::Hand);
    add_mana_v1(&mut state, opponent, &[(ManaColor::U, 2)]);
    let mut run = RunV1::cube(
        manifest_label_v1("cr-c-flash-metamorph-manifest", card, actor),
        actor,
        state,
    );
    run.pass_until("the opponent's Flash on offer", |menu| {
        menu.iter().any(cast_v1(flash))
    });
    run.take("cast Flash", cast_v1(flash));
    drive_to_copy_menu_v1(&mut run, metamorph, |_| None);
    assert!(
        run.menu().iter().any(object_target_v1(manifested)),
        "the copy menu offers the manifest\n{}",
        run.text()
    );
    finish_copy_v1(&mut run, metamorph, None);
    run
}

/// Final review, finding 1: the looker's views of a manifest, for both
/// seats. Tishana's Tidebinder targets the Crew ability waiting with the
/// manifest as its source (an S stack target), and Flash puts Phantasmal
/// Image (B25) and Phyrexian Metamorph (B39) with the opponent's own
/// manifest among the copy candidates. Every run holds B3 and B21, every
/// decision of the looker (the opponent, the manifest's controller) encodes,
/// and the non-looker never carries the manifested card's token. The runs
/// join the Python export, whose parity test holds the reference to these
/// tensors bit for bit.
#[test]
fn flat_v9_cr_r_looker_views_of_a_manifest_encode() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| {
            [
                swift_crew_tidebinder_v1(actor, "Lightning Bolt"),
                flash_image_manifest_v1(actor, "Lightning Bolt"),
                flash_metamorph_manifest_v1(actor, "Lightning Bolt"),
            ]
        })
        .collect();
    assert_renumbering_invariant_v1(&runs);
    for run in &runs {
        eprintln!("{}", run.text());
        assert_face_down_record_v1(run, "Lightning Bolt");
        for visit in run.visits.iter().filter(|visit| visit.seat == "opponent") {
            assert_eq!(
                visit.outcome,
                OutcomeV1::Encodes,
                "the looker's {} at step {}\n{}",
                visit.menu,
                visit.step,
                run.text()
            );
        }
    }
    let tidebinder = &runs[0];
    assert!(
        tidebinder
            .visits
            .iter()
            .any(|visit| visit.seat == "opponent" && visit.stack_targets),
        "the looker decides with the stack target waiting\n{}",
        tidebinder.text()
    );
}

/// Round 7, finding 1 (the looker's side): the looker answers its own crew
/// ability with Tishana's Tidebinder and holds the trigger's target menu.
/// The menu's StackItem row names the crew record's public source, the
/// face-down sentinel, while the looker's row of that source carries the
/// card it looked at, so FlatV9 refuses the menu with the scorer's
/// `InvalidReference` (base refuses every S menu), as the Python reference
/// must. Every other decision encodes, the non-looker's never carrying the
/// card.
#[test]
fn flat_v9_cr_r_looker_targeting_its_own_crew_refuses() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .map(|actor| swift_crew_looker_tidebinder_v1(actor, "Lightning Bolt"))
        .collect();
    assert_renumbering_invariant_v1(&runs);
    for run in &runs {
        eprintln!("{}", run.text());
        assert_face_down_record_v1(run, "Lightning Bolt");
        let refused: Vec<_> = run
            .visits
            .iter()
            .filter(|visit| visit.outcome != OutcomeV1::Encodes)
            .collect();
        let [visit] = refused.as_slice() else {
            panic!("one refusal, the looker's target menu\n{}", run.text());
        };
        assert_eq!(
            (visit.seat, visit.outcome),
            (
                "opponent",
                OutcomeV1::Refuses(FlatDecisionErrorV2::InvalidReference)
            ),
            "{}",
            run.text()
        );
        let export = visit.export.as_ref().expect("a refusal exports");
        assert!(
            export["legal_actions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|action| action["semantic"]["target"]["target_kind"] == "stack_item"),
            "the looker's StackItem target menu: {}",
            export["menu"]
        );
        assert!(
            !export["observation"].is_null(),
            "the Python reference reads it"
        );
    }
}

// ---- IR: an inherited copy target whose controller changed (key u66/j12/s0) -------

/// Gives `actor` Dack Fayden's emblem through a real -6 at its main phase in
/// `state`, and plays on until the stack is empty again.
fn dack_emblem_v1(state: &mut GameState, actor: PlayerId) {
    let dack = put(state, actor, "Dack Fayden", Zone::Hand);
    propose_and_commit(state, ProposedEvent::zone_change(dack, Zone::Battlefield));
    crate::planeswalker_v1::add_loyalty_counters(state, dack, 3);
    let mut activated = false;
    drive_v1(state, |state, decision| match decision {
        Decision::CastSpellOrPass {
            player,
            activatable_abilities,
            ..
        } if *player == actor && !activated => {
            activated = true;
            let (source, index) = activatable_abilities
                .iter()
                .copied()
                .rfind(|(source, _)| *source == dack)
                .expect("Dack's -6");
            Some(Action::ActivateAbility(source, index))
        }
        Decision::CastSpellOrPass { player, .. }
            if *player == actor && activated && state.stack.is_empty() =>
        {
            None
        }
        Decision::CastSpellOrPass { .. } => Some(Action::Pass),
        other => panic!("Dack's emblem: {other:?}"),
    });
}

/// `actor`'s state with Dack Fayden's emblem, from a real -6, at its first
/// main phase.
fn dack_emblem_state_v1(actor: PlayerId) -> GameState {
    let mut state = cube_ready_v1(actor);
    dack_emblem_v1(&mut state, actor);
    state
}

/// The actor holds Dack Fayden's emblem and casts Chain Lightning at the
/// opponent's `target` (a Myr Enforcer, or the key's Gingerbrute token): the
/// emblem's trigger takes it, and as Chain Lightning resolves its new
/// controller, the actor, pays to copy it (`pay`) or declines, with the
/// inherited target captured under the old controller. A paid copy keeps or
/// changes its target.
fn dack_chain_lightning_v1(actor: PlayerId, target: &str, pay: bool) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = dack_emblem_state_v1(actor);
    let victim = put(&mut state, opponent, target, Zone::Battlefield);
    let bolt = put(&mut state, actor, "Chain Lightning", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 3)]);
    let name = format!(
        "cr-ir-dack-chain-{}-{}",
        target.to_lowercase().replace(' ', "-"),
        if pay { "pay" } else { "decline" }
    );
    let mut run = RunV1::cube(label_v1(&name, actor), actor, state);
    run.take("cast Chain Lightning", cast_v1(bolt));
    run.take("target it", object_target_v1(victim));
    run.settle(|_, menu| {
        menu.iter().position(|row| {
            matches!(row, ActionSemanticV1::ChooseSpellCopyPayment { pay: own, .. } if *own == pay)
        })
    });
    assert!(
        run.visits
            .iter()
            .any(|visit| visit.menu.starts_with("choose_spell_copy_payment")),
        "{}",
        run.text()
    );
    run
}

/// B43: with Dack Fayden's emblem, the inherited copy target takes its live
/// controller, the actor, at the payment and, when paid, the copy's target
/// stages, for the Myr Enforcer and the key's Gingerbrute token alike; every
/// decision encodes, and the payment is one only FlatV9 admits.
#[test]
fn flat_v9_cr_ir_inherited_target_takes_the_live_controller() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| {
            ["Myr Enforcer", "Gingerbrute Token"]
                .into_iter()
                .flat_map(move |target| {
                    [true, false]
                        .into_iter()
                        .map(move |pay| dack_chain_lightning_v1(actor, target, pay))
                })
        })
        .collect();
    assert_cr_admitted_v1(&runs);
    for run in &runs {
        assert!(
            run.visits
                .iter()
                .any(|visit| visit.menu.starts_with("choose_spell_copy_payment")
                    && visit.predecessor != OutcomeV1::Encodes),
            "{}",
            run.text()
        );
    }
}

/// IR with a face-down target: the opponent's Abhorrent Oculus manifests a
/// Forest; the actor takes Dack Fayden's emblem and casts Chain Lightning at
/// the manifested creature, which the emblem's trigger takes, so the actor
/// now looks at it too. The actor then pays to copy (`pay`) or declines.
fn dack_oculus_v1(actor: PlayerId, pay: bool) -> RunV1 {
    let (mut state, manifested) = manifested_state_v1(actor, "Forest");
    dack_emblem_v1(&mut state, actor);
    let bolt = put(&mut state, actor, "Chain Lightning", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 3)]);
    let name = if pay {
        "cr-ir-dack-oculus-pay"
    } else {
        "cr-ir-dack-oculus-decline"
    };
    let mut run = RunV1::cube(label_v1(name, actor), actor, state);
    run.take("cast Chain Lightning", cast_v1(bolt));
    run.take(
        "target the manifested creature",
        object_target_v1(manifested),
    );
    run.settle(|_, menu| {
        menu.iter().position(|row| {
            matches!(row, ActionSemanticV1::ChooseSpellCopyPayment { pay: own, .. } if *own == pay)
        })
    });
    assert!(
        run.visits
            .iter()
            .any(|visit| visit.menu.starts_with("choose_spell_copy_payment")),
        "{}",
        run.text()
    );
    run
}

/// At the priority window after Dack's emblem takes the manifest, the actor
/// cracks Polluted Delta above Chain Lightning's old-controller target.
fn dack_oculus_fetch_tie_v1(actor: PlayerId) -> (RunV1, [ObjectId; 2]) {
    let (mut state, manifested) = manifested_state_v1(actor, "Forest");
    dack_emblem_v1(&mut state, actor);
    let bolt = put(&mut state, actor, "Chain Lightning", Zone::Hand);
    let delta = put(&mut state, actor, "Polluted Delta", Zone::Battlefield);
    let islands = fetch_tie_islands_v1(&mut state, actor);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 3)]);
    let mut run = RunV1::cube(label_v1("cr-ir-dack-oculus-fetch-tie", actor), actor, state);
    run.take("cast Chain Lightning", cast_v1(bolt));
    run.take(
        "target the manifested creature",
        object_target_v1(manifested),
    );
    for _ in 0..8 {
        if run.state().objects.get(manifested).controller == actor {
            break;
        }
        run.take("pass for the emblem trigger", is_pass_v1);
    }
    assert_eq!(run.state().objects.get(manifested).controller, actor);
    assert!(
        matches!(run.state().stack.as_slice(), [item] if item.source == bolt),
        "Chain Lightning is still on the stack\n{}",
        run.text()
    );
    run.take("crack Polluted Delta", activate_v1(delta, None));
    run.pass_until("the Delta's search", |menu| {
        menu.iter().any(object_target_v1(islands[1]))
    });
    run.visit();
    (run, islands)
}

#[test]
fn flat_v9_cr_ir_face_down_grant_search_tie() {
    for actor in SEATS {
        let (run, expected_order) = dack_oculus_fetch_tie_v1(actor);
        assert_cr_admitted_v1(std::slice::from_ref(&run));
        let visit = run.visits.last().unwrap();
        assert_eq!(
            visit.predecessor,
            OutcomeV1::Refuses(FlatDecisionErrorV2::InconsistentReference),
            "{}",
            run.text()
        );
        assert_fetch_tie_v1(&run, expected_order);
    }
}

/// B43: Dack's emblem takes an Oculus manifest. Through the payment and the
/// copy's target selection both seats encode, and the new controller's view
/// at the payment carries its grant of the card it now looks at.
#[test]
fn flat_v9_cr_ir_dack_on_an_oculus_manifest() {
    let forest = crate::card_def::card_id_by_name("Forest").unwrap();
    let runs: Vec<_> = SEATS
        .into_iter()
        .flat_map(|actor| [true, false].map(|pay| dack_oculus_v1(actor, pay)))
        .collect();
    assert_cr_admitted_v1(&runs);
    for run in &runs {
        let payment = run
            .visits
            .iter()
            .find(|visit| visit.menu.starts_with("choose_spell_copy_payment"))
            .unwrap_or_else(|| panic!("{}", run.text()));
        let grants = grants_v1(payment);
        assert!(
            grants
                .iter()
                .any(|grant| grant["card_db_id"].as_u64() == Some(u64::from(forest))),
            "the new controller looks at its manifested card: {grants:?}"
        );
    }
}

/// The actor's session at the copy payment of `dack_chain_lightning_v1`'s
/// game (Dack's emblem, Chain Lightning at the opponent's Myr Enforcer).
fn dack_payment_session_v1(actor: PlayerId) -> FastActorSessionV1 {
    let opponent = actor.opponent();
    let mut state = dack_emblem_state_v1(actor);
    let enforcer = put(&mut state, opponent, "Myr Enforcer", Zone::Battlefield);
    let bolt = put(&mut state, actor, "Chain Lightning", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 3)]);
    let mut run = RunV1::cube(label_v1("cr-ir-dack-payment", actor), actor, state);
    run.take("cast Chain Lightning", cast_v1(bolt));
    run.take("target the Enforcer", object_target_v1(enforcer));
    run.pass_until("the copy payment", |menu| {
        menu.iter()
            .any(|row| matches!(row, ActionSemanticV1::ChooseSpellCopyPayment { .. }))
    });
    run.session
}

/// B43's conditions on the raw observation: the genuine payment gets the
/// live controller; with the parent's stack target naming another
/// controller (unequal raw targets), or with the copy's chooser changed to
/// the other seat, the inherited target keeps its recorded controller, so
/// the encode refuses as base does.
#[test]
fn flat_v9_cr_ir_rewrite_requires_equal_targets_and_the_live_chooser() {
    use crate::flat_policy_v6::inherited_target_v1::rewrite_inherited_target_v1;
    use crate::rl::TargetRefV1;
    for actor in SEATS {
        let session = dack_payment_session_v1(actor);
        let d = decision_v1(&session);
        let raw = {
            let _scope = crate::flat_policy_v6::v9_scope_v1();
            session.flat_policy_observation_raw_v4(d).unwrap()
        };
        let inherited_controller = |observation: &crate::policy_observation_v6::ObservationV6| {
            let pending = observation
                .projection
                .surface
                .engine_context
                .pending_spell_copy
                .as_ref()
                .expect("a pending spell copy");
            match &pending.inherited_target {
                TargetRefV1::Object { object } => object.controller,
                other => panic!("an object target: {other:?}"),
            }
        };
        let live = PlayerSeatV1::from(actor);
        let recorded = inherited_controller(&raw);
        assert_ne!(recorded, live, "the recorded controller is the old one");
        let mut genuine = raw.clone();
        rewrite_inherited_target_v1(&mut genuine);
        assert_eq!(inherited_controller(&genuine), live);
        // Unequal raw targets: the parent's stack target names the live
        // controller while the inherited target keeps the old one.
        let mut unequal = raw.clone();
        for item in &mut unequal.projection.surface.stack {
            for target in &mut item.targets {
                if let TargetRefV1::Object { object } = target {
                    object.controller = live;
                }
            }
        }
        rewrite_inherited_target_v1(&mut unequal);
        assert_eq!(inherited_controller(&unequal), recorded);
        // A chooser who is not the live controller.
        let mut chooser = raw.clone();
        let pending = chooser
            .projection
            .surface
            .engine_context
            .pending_spell_copy
            .as_mut()
            .unwrap();
        pending.player = PlayerSeatV1::from(actor.opponent());
        rewrite_inherited_target_v1(&mut chooser);
        assert_eq!(inherited_controller(&chooser), recorded);
    }
}

/// B43's control: Chain Lightning at the opponent's Myr Enforcer without a
/// control change. The payment is the opponent's own, a base success, and
/// every decision encodes unchanged (the B3 base matrix pins its tensors).
fn chain_lightning_plain_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = cube_ready_v1(actor);
    let enforcer = put(&mut state, opponent, "Myr Enforcer", Zone::Battlefield);
    let bolt = put(&mut state, actor, "Chain Lightning", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 1)]);
    add_mana_v1(&mut state, opponent, &[(ManaColor::R, 2)]);
    let mut run = RunV1::cube(label_v1("cr-ir-chain-plain", actor), actor, state);
    run.take("cast Chain Lightning", cast_v1(bolt));
    run.take("target the Enforcer", object_target_v1(enforcer));
    run.settle(|_, menu| {
        menu.iter().position(|row| {
            matches!(
                row,
                ActionSemanticV1::ChooseSpellCopyPayment { pay: false, .. }
            )
        })
    });
    assert!(
        run.visits
            .iter()
            .any(|visit| visit.menu.starts_with("choose_spell_copy_payment")
                && visit.predecessor == OutcomeV1::Encodes),
        "{}",
        run.text()
    );
    run
}

#[test]
fn flat_v9_cr_ir_no_control_change_stays_a_base_success() {
    let runs: Vec<_> = SEATS.into_iter().map(chain_lightning_plain_v1).collect();
    assert_cr_admitted_v1(&runs);
}

/// B43's Wishclaw control, test-built. No natural Cube line was found:
/// Chain Lightning is a sorcery, so nothing can wait on the stack below it,
/// and Wishclaw Talisman's give-away resolves above it, so no outstanding
/// ability with the old controller sits beside the copy payment. The actor
/// holds Dack Fayden's emblem and casts Chain Lightning at the opponent's
/// Mother of Runes, which the emblem's trigger takes. At the copy payment,
/// an activation of Mother of Runes made while the opponent controlled it
/// (in a copy of the same game) is placed below Chain Lightning, so its
/// record names the target under its old controller. The state encodes at
/// base and keeps base's tensors (the B3 base matrix pins them); the Python
/// reference binds the unmodified inherited target to the record's own row
/// (B44 (h), B-A4).
fn outstanding_old_controller_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = dack_emblem_state_v1(actor);
    let mother = put(&mut state, opponent, "Mother of Runes", Zone::Battlefield);
    // The opponent's activation, while it controls Mother of Runes.
    let mut activated = state.clone();
    let mut done = false;
    drive_v1(&mut activated, |state, decision| match decision {
        Decision::CastSpellOrPass {
            player,
            activatable_abilities,
            ..
        } if *player == opponent && !done => {
            done = true;
            let (source, index) = activatable_abilities
                .iter()
                .copied()
                .find(|(source, _)| *source == mother)
                .expect("Mother of Runes' ability");
            Some(Action::ActivateAbility(source, index))
        }
        Decision::ChooseTargets { .. } => {
            Some(Action::ChooseTarget(crate::state::Target::Object(mother)))
        }
        Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => None,
        Decision::CastSpellOrPass { .. } => Some(Action::Pass),
        other => panic!("Mother of Runes' activation: {other:?}"),
    });
    let ability = activated
        .stack
        .iter()
        .find(|item| item.source == mother)
        .cloned()
        .expect("the activation waits on the stack");
    assert_eq!(
        ability
            .v4
            .ability_source_contract
            .map(|contract| contract.controller),
        Some(opponent),
        "the record captured the old controller"
    );
    // The real game: Chain Lightning at Mother of Runes, taken by the emblem,
    // up to the copy payment.
    let bolt = put(&mut state, actor, "Chain Lightning", Zone::Hand);
    add_mana_v1(&mut state, actor, &[(ManaColor::R, 3)]);
    let mut setup = RunV1::cube(label_v1("cr-ir-outstanding-setup", actor), actor, state);
    setup.take("cast Chain Lightning", cast_v1(bolt));
    setup.take("target Mother of Runes", object_target_v1(mother));
    setup.pass_until("the copy payment", |menu| {
        menu.iter()
            .any(|row| matches!(row, ActionSemanticV1::ChooseSpellCopyPayment { .. }))
    });
    let mut state = setup.state().clone();
    assert_eq!(state.objects.get(mother).controller, actor);
    // Test-built: the outstanding activation below Chain Lightning, with a
    // stack-item id of its own.
    let mut ability = ability;
    let fresh = state
        .stack
        .iter()
        .map(|item| item.v4.stack_item_id.0)
        .max()
        .unwrap_or(0)
        + 1000;
    ability.v4.stack_item_id = crate::ids::StackItemId(fresh);
    state.stack.insert(0, ability);
    let mut run = RunV1::cube(
        label_v1("cr-ir-outstanding-old-controller", actor),
        actor,
        state,
    );
    run.settle(|_, menu| {
        menu.iter().position(|row| {
            matches!(
                row,
                ActionSemanticV1::ChooseSpellCopyPayment { pay: false, .. }
            )
        })
    });
    run
}

/// B43's control: with an outstanding record of the old controller, the
/// inherited target keeps its recorded controller, and the copy payment
/// stays the base success it was (same outcome and, through the B3 base
/// matrix, the same tensors).
#[test]
fn flat_v9_cr_ir_outstanding_old_controller_stays_a_base_success() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .map(outstanding_old_controller_v1)
        .collect();
    assert_cr_admitted_v1(&runs);
    for run in &runs {
        assert!(
            run.visits
                .iter()
                .any(|visit| visit.menu.starts_with("choose_spell_copy_payment")
                    && visit.predecessor == OutcomeV1::Encodes),
            "the payment is a base success\n{}",
            run.text()
        );
    }
}

// ---- P: face-down knowledge (B42) ---------------------------------------------------

/// Round 7, finding 2: Nadu, Winged Wisdom grants its targeting trigger to
/// `actor`'s face-down manifest, which `actor` looked at (manifest dread on
/// the opponent's upkeep makes `actor` its controller). The opponent's
/// Lightning Bolt at the manifest, cast in a copy of the game before Nadu
/// enters, is the targeting that queues Nadu's trigger with the face-down
/// manifest as its source, beside the nine Guide of Souls triggers of a
/// batch of Elvish Mystics: a group of ten, above the seven-trigger cap,
/// which a Cube (limited40) session orders one occurrence at a time. The
/// row of Nadu's trigger names the manifest, whose card `actor` knows:
/// native's ordinary action object carries that card (B41), as the
/// looker's object row and canonical form do (B42).
pub(super) fn staged_granted_manifest_source_v1(actor: PlayerId) -> FastActorSessionV1 {
    let opponent = actor.opponent();
    let (mut state, manifested) = manifested_state_v1(opponent, "Lightning Bolt");
    assert_eq!(state.objects.get(manifested).controller, actor);
    let mut cast = state.clone();
    let bolt = put(&mut cast, opponent, "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut cast, opponent, &[(ManaColor::R, 1)]);
    let mut setup = RunV1::cube(
        label_v1("p-staged-granted-manifest-source-setup", actor),
        actor,
        cast,
    );
    setup.pass_until("Lightning Bolt on offer", |menu| {
        menu.iter().any(cast_v1(bolt))
    });
    setup.take("cast Lightning Bolt", cast_v1(bolt));
    setup.take("target the manifest", object_target_v1(manifested));
    let item = setup
        .state()
        .stack
        .iter()
        .find(|item| item.source == bolt)
        .cloned()
        .unwrap_or_else(|| panic!("the Bolt waits on the stack\n{}", setup.text()));
    assert_eq!(item.targets, [crate::state::Target::Object(manifested)]);
    put(&mut state, actor, "Nadu, Winged Wisdom", Zone::Battlefield);
    put(&mut state, actor, "Guide of Souls", Zone::Battlefield);
    let mystics: Vec<_> = (0..9)
        .map(|_| put(&mut state, actor, "Elvish Mystic", Zone::Hand))
        .collect();
    state.engine.event_log.clear();
    propose_and_commit_batch(
        &mut state,
        mystics
            .iter()
            .map(|&mystic| ProposedEvent::zone_change(mystic, Zone::Battlefield))
            .collect(),
    );
    let triggers = crate::trigger::collect_and_process(&mut state);
    assert_eq!(triggers.len(), 9);
    state.engine.pending_triggers.extend(triggers);
    crate::eternal_cube_c9b_v1::note_targeting(&mut state, &item);
    let pending = &state.engine.pending_triggers;
    assert_eq!(pending.len(), 10, "Nadu's trigger joined the group");
    assert_eq!(pending[9].source, manifested);
    assert_eq!(pending[9].controller, actor);
    assert!(state.objects.get(manifested).v4.face_down_v1.is_some());
    state.engine.event_log.clear();
    let session = cube_session_v1(state);
    assert_eq!(
        player_of_v1(decision_v1(&session).acting_player),
        actor,
        "the trigger's controller orders the group"
    );
    let menu = session.diagnostic_current_action_semantics().unwrap();
    assert!(
        menu.len() == 10
            && menu
                .iter()
                .all(|row| matches!(row, ActionSemanticV1::ChooseTriggerOrderNext { .. })),
        "{menu:#?}"
    );
    session
}

/// Round 7, finding 2: the staged order whose group holds Nadu's trigger
/// from the actor's face-down manifest encodes for its looker, with B21, and
/// the row of that trigger carries the card the looker knows, never the
/// face-down sentinel.
#[test]
fn flat_v9_cr_p_staged_granted_manifest_source_encodes() {
    let bolt = crate::card_def::card_id_by_name("Lightning Bolt").unwrap();
    let sentinel = crate::card_def::card_id_by_name("Face-down creature").unwrap();
    for actor in SEATS {
        let label = label_v1("p-staged-granted-manifest-source", actor);
        let session = staged_granted_manifest_source_v1(actor);
        assert_encodes_v1(&label, &session);
        let (tensor, _) = encode_v1(&session).unwrap();
        assert!(
            tensor.action_ref_card_ids.contains(&(i64::from(bolt) + 1)),
            "{label}: {:?}",
            tensor.action_ref_card_ids
        );
        assert!(
            !tensor
                .action_ref_card_ids
                .contains(&(i64::from(sentinel) + 1)),
            "{label}: {:?}",
            tensor.action_ref_card_ids
        );
    }
}

/// The face-down grants of a visit's exported observation.
fn grants_v1(visit: &VisitV1) -> Vec<serde_json::Value> {
    visit
        .export
        .as_ref()
        .and_then(|export| export["observation"].get("known_face_down_cards").cloned())
        .and_then(|grants| grants.as_array().cloned())
        .unwrap_or_default()
}

/// B42: each seat's observation carries exactly the grants its own looker
/// bits allow. The manifest's controller's views name the Forest it looked
/// at; the other seat's never carry a grant.
#[test]
fn flat_v9_cr_p_grants_follow_each_seats_looker_bit() {
    let forest = crate::card_def::card_id_by_name("Forest").unwrap();
    for actor in SEATS {
        let run = manifest_attacker_v1(actor, "Forest");
        let (mut looker, mut other) = (0, 0);
        // Up to the block: the blocked manifest then dies and is face up.
        let block = run
            .visits
            .iter()
            .position(|visit| visit.menu.starts_with("choose_blocker_inclusion"))
            .unwrap_or_else(|| panic!("{}", run.text()));
        for visit in run.visits[..=block]
            .iter()
            .filter(|visit| visit.export.is_some())
        {
            let grants = grants_v1(visit);
            if visit.seat == "actor" {
                assert_eq!(grants, Vec::<serde_json::Value>::new(), "{}", run.text());
                other += 1;
            } else {
                assert_eq!(grants.len(), 1, "{}", run.text());
                assert_eq!(grants[0]["card_db_id"].as_u64(), Some(u64::from(forest)));
                looker += 1;
            }
        }
        assert!(looker > 0 && other > 0, "{}", run.text());
    }
}

/// B42's retained knowledge: the actor's Shelldock Isle hides a card; the
/// opponent takes the Isle (test-built control change) and so looks at the
/// card too; then the actor's Wasteland destroys the Isle. Each seat keeps
/// its look, the opponent with no public trace of it.
fn shelldock_taken_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let mut state = cube_ready_v1(actor);
    let isle = put(&mut state, actor, "Shelldock Isle", Zone::Hand);
    let wasteland = put(&mut state, actor, "Wasteland", Zone::Battlefield);
    let mut setup = RunV1::cube(label_v1("cr-p-shelldock-taken-setup", actor), actor, state);
    setup.take(
        "play Shelldock Isle",
        |row| matches!(row, ActionSemanticV1::PlayLand { source, .. } if source.arena_id == isle.0),
    );
    setup.settle(|_, menu| {
        menu.iter()
            .position(|row| matches!(row, ActionSemanticV1::ChooseEffectTarget { .. }))
    });
    let mut state = setup.state().clone();
    // Test-built: the opponent takes the Isle.
    crate::standard_cards_v1::gain_control(&mut state, isle, opponent);
    state.engine.event_log.clear();
    let mut run = RunV1::cube(label_v1("cr-p-shelldock-taken", actor), actor, state);
    run.take("activate Wasteland", activate_v1(wasteland, None));
    run.take("destroy the Isle", object_target_v1(isle));
    run.settle(|_, _| None);
    assert_eq!(
        run.state().objects.get(isle).zone,
        Zone::Graveyard,
        "{}",
        run.text()
    );
    // The opponent's priority with the Isle gone.
    run.take("pass", is_pass_v1);
    run.visit();
    run
}

/// B42: after the Isle changed control and left, both seats' views carry
/// their grant of the hidden card, and every decision encodes.
#[test]
fn flat_v9_cr_p_retained_hideaway_knowledge() {
    for actor in SEATS {
        let run = shelldock_taken_v1(actor);
        assert_cr_admitted_v1(std::slice::from_ref(&run));
        for seat in ["actor", "opponent"] {
            let last = run
                .visits
                .iter()
                .rev()
                .find(|visit| visit.seat == seat)
                .unwrap_or_else(|| panic!("{}", run.text()));
            assert_eq!(grants_v1(last).len(), 1, "{seat}\n{}", run.text());
        }
    }
}

/// B42: the actor's Memory Jar exiles both hands face down (each seat's seven
/// opening Forests, an Island and a Lightning Bolt); each owner then looks at
/// its own nine exiled cards, never the other's.
fn memory_jar_v1(actor: PlayerId) -> RunV1 {
    let mut state = cube_ready_v1(actor);
    let jar = put(&mut state, actor, "Memory Jar", Zone::Battlefield);
    for seat in SEATS {
        for card in ["Island", "Lightning Bolt"] {
            put(&mut state, seat, card, Zone::Hand);
        }
    }
    let mut run = RunV1::cube(label_v1("cr-p-memory-jar", actor), actor, state);
    run.take("activate Memory Jar", activate_v1(jar, None));
    run.settle(|_, _| None);
    run.take("pass", is_pass_v1);
    run.visit();
    run
}

#[test]
fn flat_v9_cr_p_memory_jar_owners_look_at_their_own_cards() {
    for actor in SEATS {
        let run = memory_jar_v1(actor);
        assert_cr_admitted_v1(std::slice::from_ref(&run));
        for seat in ["actor", "opponent"] {
            let last = run
                .visits
                .iter()
                .rev()
                .find(|visit| visit.seat == seat)
                .unwrap_or_else(|| panic!("{}", run.text()));
            let grants = grants_v1(last);
            assert_eq!(grants.len(), 9, "{seat}: {grants:?}\n{}", run.text());
            let owner = if (seat == "actor") == (actor == PlayerId::P0) {
                "p0"
            } else {
                "p1"
            };
            assert!(
                grants.iter().all(|grant| grant["object"]["owner"] == owner),
                "{seat}: {grants:?}"
            );
        }
    }
}

/// B42: Headliner Scarlett exiles the actor's top card face down at its
/// upkeep, and the actor may play it that turn. On the opponent's next turn
/// the permission has ended and the actor still looks at the card.
fn scarlett_v1(actor: PlayerId) -> RunV1 {
    let opponent = actor.opponent();
    let state = {
        let mut state = cube_ready_v1(opponent);
        put(&mut state, actor, "Headliner Scarlett", Zone::Battlefield);
        state
    };
    let mut run = RunV1::cube(label_v1("cr-p-scarlett", actor), actor, state);
    let mut turns = 0;
    let mut last = run.state().active_player;
    for _ in 0..160 {
        let active = run.state().active_player;
        if active != last {
            turns += 1;
            last = active;
        }
        if turns == 2 && player_of_v1(decision_v1(&run.session).acting_player) == actor {
            run.visit();
            break;
        }
        let menu = run.menu();
        let index = menu.iter().position(is_pass_v1).unwrap_or(0);
        run.answer(index);
    }
    assert_eq!(turns, 2, "{}", run.text());
    run
}

#[test]
fn flat_v9_cr_p_scarlett_knowledge_outlives_the_permission() {
    for actor in SEATS {
        let run = scarlett_v1(actor);
        assert_cr_admitted_v1(std::slice::from_ref(&run));
        let last = run.visits.last().unwrap();
        assert_eq!(last.seat, "actor", "{}", run.text());
        assert_eq!(grants_v1(last).len(), 1, "{}", run.text());
    }
}

/// Adds two fetchable Islands and reveals the one added second. Returns
/// the expected search order, with the known Island first.
fn fetch_tie_islands_v1(state: &mut GameState, actor: PlayerId) -> [ObjectId; 2] {
    let unknown = put(state, actor, "Island", Zone::Library);
    let known = put(state, actor, "Island", Zone::Library);
    let position = state.players[actor.index()]
        .library
        .iter()
        .position(|&card| card == known)
        .unwrap();
    state.reveal_library_position(actor, actor, position);
    [known, unknown]
}

/// R1 with a decision-local library: after Boseiju destroys the Isle, the
/// actor cracks Polluted Delta with one known and one unknown Island.
pub(super) fn shelldock_fetch_tie_v1(actor: PlayerId) -> (RunV1, [ObjectId; 2]) {
    let mut state = shelldock_v1(actor, IsleEndV1::Destroyed).state().clone();
    let delta = put(&mut state, actor, "Polluted Delta", Zone::Battlefield);
    let islands = fetch_tie_islands_v1(&mut state, actor);
    let mut run = RunV1::cube(label_v1("cr-r1-shelldock-fetch-tie", actor), actor, state);
    run.pass_until("the Delta's activation", |menu| {
        menu.iter().any(activate_v1(delta, None))
    });
    run.take("crack Polluted Delta", activate_v1(delta, None));
    run.pass_until("the Delta's search", |menu| {
        menu.iter().any(object_target_v1(islands[1]))
    });
    run.visit();
    (run, islands)
}

/// The known Island leads the projected library, legal targets and
/// executable menu. B21 detects an arena-id tie break even when both
/// copies have the same card identity.
fn assert_fetch_tie_v1(run: &RunV1, expected_order: [ObjectId; 2]) {
    use crate::flat_policy_v6::rule_h_v1::switches::NO_SEARCH_TIE;
    let visit = run.visits.last().unwrap();
    assert_eq!(visit.seat, "actor", "{}", run.text());
    let observation = &visit.export.as_ref().unwrap()["observation"];
    let library: Vec<u64> = observation["extensions"]["decision_local_library"]["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|card| card["stable"]["arena_id"].as_u64().unwrap())
        .collect();
    let choice = &observation["projection"]["engine_context"]["pending_effect"]["choice"];
    let legal: Vec<u64> = choice["legal_targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|target| target["object"]["arena_id"].as_u64().unwrap())
        .collect();
    let menu: Vec<u64> = run
        .menu()
        .iter()
        .filter_map(|row| match row {
            ActionSemanticV1::ChooseEffectTarget {
                target: TargetRefV1::Object { object },
                ..
            } => Some(u64::from(object.arena_id)),
            _ => None,
        })
        .collect();
    let expected_order = expected_order.map(|id| u64::from(id.0));
    assert_eq!(library, expected_order, "the known Island comes first");
    assert_eq!(legal, expected_order, "{}", run.text());
    assert_eq!(menu, expected_order, "{}", run.text());

    let digest = |seed| {
        let (objects, stack_items) = renumbering_v1(run.state(), seed);
        imported_digest_v1(&relabeled_session_v1(&run.session, &objects, &stack_items))
            .unwrap_or_else(|error| panic!("{} seed {seed}: {error}", run.label))
    };
    let base = visit.digest.as_deref().unwrap();
    for seed in 0..=32 {
        assert_eq!(digest(seed), base, "{} seed {seed}", run.label);
    }
    NO_SEARCH_TIE.with(|switch| {
        let previous = switch.replace(true);
        let disabled = digest(0);
        let detected = (1..=32).any(|seed| digest(seed) != disabled);
        switch.set(previous);
        assert!(
            detected,
            "{}: B21 detects the disabled search tie rule",
            run.label
        );
    });
}

#[test]
fn flat_v9_cr_r1_departed_hideaway_search_tie() {
    for actor in SEATS {
        let (run, expected_order) = shelldock_fetch_tie_v1(actor);
        assert_cr_admitted_v1(std::slice::from_ref(&run));
        let visit = run.visits.last().unwrap();
        assert_eq!(
            visit.predecessor,
            OutcomeV1::Refuses(FlatDecisionErrorV2::InvalidReference),
            "{}",
            run.text()
        );
        assert_eq!(hideaway_links_v1(visit), 1, "{}", run.text());
        assert_fetch_tie_v1(&run, expected_order);
    }
}

/// Test-built control: after the Isle departs, it is shuffled into the
/// library. A waiting hideaway trigger carries the same frozen source as
/// the exile link. Guide of Souls gives the actor a second trigger, so
/// neither has reached the stack yet.
fn shelldock_waiting_trigger_v1(actor: PlayerId) -> RunV1 {
    let mut state = shelldock_v1(actor, IsleEndV1::Destroyed).state().clone();
    let contract = state
        .exile
        .iter()
        .find_map(|&id| state.objects.get(id).v4.face_down_v1?.hidden_by_source)
        .expect("the hideaway link carries its departed source");
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(contract.source, Zone::Library),
    );
    state.shuffle_library(actor).unwrap();
    let guide = put(&mut state, actor, "Guide of Souls", Zone::Battlefield);
    let mystic = put(&mut state, actor, "Elvish Mystic", Zone::Hand);
    state.engine.event_log.clear();
    propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(mystic, Zone::Battlefield),
    );
    let triggers = crate::trigger::collect_and_process(&mut state);
    assert_eq!(triggers.len(), 1);
    assert_eq!(triggers[0].source, guide);
    assert_eq!(triggers[0].controller, actor);
    state
        .engine
        .pending_triggers
        .push(crate::trigger::PendingTrigger {
            controller: actor,
            source: contract.source,
            effect: crate::eternal_cube_c2b_v1::shelldock_hideaway(),
            is_madness_offer: false,
            kicked: false,
            target_spec: crate::card_def::TargetSpec::None,
            targets: Vec::new(),
            target_contracts: Vec::new(),
            placement_ordered: false,
            source_contract: Some(contract),
            granted_by: None,
            optional_additional_cost_paid: None,
            paid_cost_refs: Vec::new(),
        });
    state.engine.pending_triggers.extend(triggers);
    state.engine.event_log.clear();
    let mut run = RunV1::cube(
        label_v1("cr-r1-shelldock-waiting-trigger", actor),
        actor,
        state,
    );
    assert!(run.state().stack.is_empty());
    assert_eq!(run.state().engine.pending_triggers.len(), 2);
    assert!(crate::trigger::pending_trigger_frozen_source_v4(
        run.state(),
        &run.state().engine.pending_triggers[0],
    ));
    run.expect("order the two waiting triggers", |menu| {
        menu.len() == 2
            && menu
                .iter()
                .all(|row| matches!(row, ActionSemanticV1::OrderTriggers { .. }))
    });
    run
}

/// The V7 pending source counts as another reference to the Isle. It
/// supplies its own trigger row but cannot resolve the exile relation.
#[test]
fn flat_v9_cr_r1_waiting_trigger_keeps_departed_link() {
    let runs: Vec<_> = SEATS
        .into_iter()
        .map(shelldock_waiting_trigger_v1)
        .collect();
    assert_base_matrix_v1(&runs, None);
    for run in &runs {
        let [visit] = run.visits.as_slice() else {
            panic!("one trigger-order decision\n{}", run.text());
        };
        // Step 2: the session's first two steps are the London keeps.
        assert_eq!(
            (visit.seat, visit.step, visit.outcome),
            (
                "actor",
                2,
                OutcomeV1::Refuses(FlatDecisionErrorV2::InvalidReference)
            ),
            "{}",
            run.text()
        );
        assert_eq!(hideaway_links_v1(visit), 0, "{}", run.text());
        let observation = &visit.export.as_ref().unwrap()["observation"];
        let relation = observation["projection"]["object_relations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|relation| relation["relation_kind"] == "exiled_by")
            .unwrap();
        let history = observation["extensions"]["historical_public_sources"]
            .as_array()
            .unwrap();
        assert!(history.iter().any(|row| {
            row["context"]["kind"] == "pending_trigger" && row["source"] == relation["exiled_by"]
        }));
    }
}

// ---- The Python export ------------------------------------------------------------

/// Every C/R run for the Python export (`flat_v9_coverage_cases_for_python`).
pub(super) fn cr_runs_v1(actor: PlayerId) -> Vec<RunV1> {
    let mut runs = c_runs_v1(actor);
    runs.extend([
        shelldock_v1(actor, IsleEndV1::Destroyed),
        shelldock_v1(actor, IsleEndV1::Stays),
        shelldock_v1(actor, IsleEndV1::DestroyedWithAbility),
        shelldock_fetch_tie_v1(actor).0,
        shelldock_waiting_trigger_v1(actor),
        sculler_countered_v1(actor),
        firebolt_manifest_v1(actor, "Forest"),
        manifest_attacker_v1(actor, "Forest"),
        face_down_record_v1(actor),
        swift_crew_manifest_v1(actor, "Lightning Bolt", false),
        swift_crew_manifest_v1(actor, "Lightning Bolt", true),
        cauldron_manifest_v1(actor, "Lightning Bolt"),
        cauldron_manifest_v1(actor, "Mother of Runes"),
        swift_crew_tidebinder_v1(actor, "Lightning Bolt"),
        flash_image_manifest_v1(actor, "Lightning Bolt"),
        flash_metamorph_manifest_v1(actor, "Lightning Bolt"),
        swift_crew_looker_tidebinder_v1(actor, "Lightning Bolt"),
        dack_chain_lightning_v1(actor, "Myr Enforcer", true),
        dack_chain_lightning_v1(actor, "Myr Enforcer", false),
        dack_chain_lightning_v1(actor, "Gingerbrute Token", true),
        dack_chain_lightning_v1(actor, "Gingerbrute Token", false),
        dack_oculus_v1(actor, true),
        dack_oculus_fetch_tie_v1(actor).0,
        chain_lightning_plain_v1(actor),
        outstanding_old_controller_v1(actor),
        shelldock_taken_v1(actor),
        memory_jar_v1(actor),
        scarlett_v1(actor),
    ]);
    for run in &runs {
        assert_eq!(run.session_kind, SESSION_CUBE_RESET_V1, "{}", run.label);
    }
    runs
}
