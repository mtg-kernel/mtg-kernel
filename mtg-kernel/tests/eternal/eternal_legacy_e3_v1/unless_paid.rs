//! Commandeer or Misdirection resolves on a spell that a "counter it unless its
//! controller pays" spell targets (#1346). The player who controls the spell as
//! the counterspell resolves is asked to pay (CR 608.2h).
use super::chandra_copy::{checkpoint, compare_replay};
use super::mutual_targets::{lives, menu, row, shown, zone};
use super::*;
use mtg_kernel::state::StackTargetContractV4;

/// `caster` casts Lightning Bolt at the other player, who aims `counter` at it.
/// That player then turns the Bolt to `caster` with `changer`. `answer` is the
/// payer's answer, or `None` if they can't pay and aren't asked.
fn bolt_changes(caster: PlayerId, counter: &str, changer: &str, answer: Option<bool>) {
    let at = format!("{caster:?}, {counter}, {changer}, {answer:?}");
    let other = caster.opponent();
    // Commandeer takes the Bolt, and Misdirection leaves it with its caster.
    let payer = if changer == "Commandeer" {
        other
    } else {
        caster
    };
    let mut game = first_main(caster);
    let bolt = put(&mut game, caster, "Lightning Bolt", Zone::Hand);
    pool(&mut game, caster, &[ManaColor::R], 0);
    cast(&mut game, bolt, &[Target::Player(other)]);
    act(&mut game, Action::Pass);
    let tax = put(&mut game, other, counter, Zone::Hand);
    pool(&mut game, other, &[ManaColor::U], 0);
    cast(&mut game, tax, &[Target::Object(bolt)]);
    // The spell gets its targets once its cost is paid, before anyone has priority.
    priority(&mut game);
    let aimed = [StackTargetContractV4::of_object(&game, bolt)];
    assert_eq!(row(&game, tax).v4.target_contracts, aimed, "{at}");
    compare_replay(game, |state, reload| {
        let (offered, _) = menu(state, other, changer, bolt).expect("a target menu");
        let turned = Target::Player(caster);
        assert!(offered.contains(&turned), "{at}: {offered:?}");
        act(state, Action::ChooseEffectTarget(turned));
        priority(state);
        assert_eq!(row(state, bolt).controller, payer, "{at}");
        assert_eq!(row(state, bolt).targets, [turned], "{at}");
        assert_eq!(row(state, tax).v4.target_contracts, aimed, "{at}");
        // {2} for Spell Pierce, or {1} each for Flusterstorm and its copy. Without
        // an answer only the player who doesn't have to pay has mana.
        let rich = if answer.is_some() {
            payer
        } else {
            payer.opponent()
        };
        pool(state, rich, &[], 2);
        shown(state);
        checkpoint(state, reload);

        let mut asked = 0;
        while let Some(decision) = settle(state) {
            shown(state);
            checkpoint(state, reload);
            let action = match decision {
                // The Storm copy of Flusterstorm keeps the Bolt as its target.
                Decision::ChooseEffectTargets { player, .. } => {
                    assert_eq!((player, counter), (other, "Flusterstorm"), "{at}");
                    Action::FinishEffectSelection
                }
                Decision::ChooseEffectBoolean { player, .. } => {
                    assert_eq!(player, payer, "{at}");
                    asked += 1;
                    Action::ChooseEffectBoolean(answer.expect("they can't pay"))
                }
                other => panic!("{at}: {other:?}"),
            };
            act(state, action);
        }
        let paid = answer == Some(true);
        let questions = match answer {
            Some(true) if counter == "Flusterstorm" => 2,
            Some(_) => 1,
            None => 0,
        };
        assert_eq!(asked, questions, "{at}");
        let left = if answer == Some(false) { 2 } else { 0 };
        assert_eq!(mana(state, payer, ManaColor::C), left, "{at}");
        assert_eq!(zone(state, bolt), Zone::Graveyard, "{at}");
        assert_eq!(zone(state, tax), Zone::Graveyard, "{at}");
        let mut expected = [20, 20];
        if paid {
            expected[caster.index()] = 17;
        }
        assert_eq!(lives(state), expected, "{at}");
    });
}

fn every_answer(changer: &str) {
    for caster in [P0, P1] {
        for counter in ["Spell Pierce", "Flusterstorm"] {
            for answer in [Some(true), Some(false), None] {
                bolt_changes(caster, counter, changer, answer);
            }
        }
    }
}

#[test]
fn issue1346_the_new_controller_of_a_commandeered_spell_is_asked_to_pay() {
    every_answer("Commandeer");
}

/// The spell keeps its controller, so its caster still pays.
#[test]
fn issue1346_the_caster_of_a_misdirected_spell_is_asked_to_pay() {
    every_answer("Misdirection");
}
