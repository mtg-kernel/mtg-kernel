//! How much work the menu of a cost that taps creatures takes (#1555).
use super::*;
use crate::policy_observation_v6::tests::{put, ready_state_for};

/// Katilda and two Inspectors must make the three mana that Trinisphere asks
/// for, so Battle Screech can only tap the Hawks. The Humans come first on the
/// battlefield, where a plain search would try them with every pair of others.
#[test]
fn issue1555_a_wide_screech_menu_checks_the_mana_once_per_creature() {
    for player in [PlayerId::P0, PlayerId::P1] {
        for creatures in [20_u32, 30] {
            let mut state = ready_state_for(player);
            put(
                &mut state,
                player.opponent(),
                "Trinisphere",
                Zone::Battlefield,
            );
            for name in [
                "Katilda, Dawnhart Prime",
                "Thraben Inspector",
                "Thraben Inspector",
            ] {
                put(&mut state, player, name, Zone::Battlefield);
            }
            let hawks = (3..creatures)
                .map(|_| put(&mut state, player, "Squadron Hawk", Zone::Battlefield))
                .collect::<Vec<_>>();
            let screech = put(&mut state, player, "Battle Screech", Zone::Graveyard);
            issue_and_step_for_test(&mut state, Action::CastSpell(screech)).unwrap();
            for chosen in 0..2_u8 {
                assert_eq!(
                    advance_until_decision(&mut state),
                    Decision::ChooseCostTargets {
                        player,
                        source: screech,
                        cost_kind: CostKind::TapPermanents,
                        remaining: 3 - chosen,
                        candidates: hawks[usize::from(chosen)..].to_vec(),
                    }
                );
                let pending = state.engine.pending_cast.clone().unwrap();
                let def = &card_def::CARD_DEFS[usize::from(pending.source_contract.card_def)];
                let cost = cast_single_object_cost_needed(&pending, def, &state).unwrap();
                let (menu, checks) = spell_costs_v1::count_object_cost_quotes(|| {
                    cast_single_object_cost_candidates(&pending, cost, &state)
                });
                assert_eq!(menu.as_slice(), &hawks[usize::from(chosen)..]);
                // One for each creature that is not chosen yet.
                assert!(checks <= creatures - u32::from(chosen), "{checks}");
                let pick = Action::ChooseCostTarget(hawks[usize::from(chosen)]);
                issue_and_step_for_test(&mut state, pick).unwrap();
            }
        }
    }
}
