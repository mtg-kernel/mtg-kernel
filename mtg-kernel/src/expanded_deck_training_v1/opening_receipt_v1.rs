//! An opt-in preboard opening receipt for a trusted, in-process collector.
//! Never send a receipt to a player, encoder, search key or policy. See
//! docs/native_opening_receipt_v1.md for the hash contract and limitations.

use super::{ensure, err, ExpandedEpisodeV1, FastActorSessionV1, PlayerId};
use serde::Serialize;
use sha2::{Digest, Sha256};

/// Separate from the session, its public observation and any policy snapshot.
/// Seat assignment is the requested assignment. The caller must bind the
/// actual policy identities and the responses they generated separately.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpeningReceiptV1 {
    pub episode_sha256: String,
    pub deal_seed: u64,
    pub starting_player: u8,
    pub learner_seat: u8,
    pub deal_sha256: String,
}

impl ExpandedEpisodeV1 {
    /// Start the session that produced this receipt. Exact 60/15, ordinary
    /// keep-seven, no prefix, no variant rules. No policy is loaded or run.
    pub fn start_with_opening_receipt_v1(
        &self,
    ) -> Result<(FastActorSessionV1, OpeningReceiptV1), String> {
        ensure(
            !self.postboard
                && self.deck_format.is_none()
                && self.opening.is_none()
                && self.reset.is_none()
                && self.priority_windows.is_none()
                && self.runtime_rules.is_none()
                && self.max_stack_objects.is_none()
                && !self.cube_flat_action_contract
                && !self.flat_v9,
            "opening receipt requires an ordinary preboard 60/15 episode",
        )?;
        // Same registration, seat, size, opening and opponent validation
        // as ordinary collection. The configuration sorts both mainboards.
        let configs = self.configurations()?;
        let (session, deal_sha256) = FastActorSessionV1::reset_registered_opening_v1(
            self.seed,
            self.max_physical_decisions,
            self.max_policy_steps,
            self.selected.each_ref().map(|d| d.label.clone()),
            configs.each_ref().map(|d| d.mainboard().to_vec()),
            PlayerId(self.starting_player),
        )
        .map_err(err)?;
        let receipt = OpeningReceiptV1 {
            episode_sha256: format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(self).map_err(err)?)
            ),
            deal_seed: self.seed,
            starting_player: self.starting_player,
            learner_seat: self.learner_seat,
            deal_sha256,
        };
        Ok((session, receipt))
    }
}

#[cfg(all(test, not(feature = "limited-fdn-fixtures")))]
mod tests {
    use super::super::{episode_session_for_test_v1, ExpandedDeckListV1};
    use super::*;
    use crate::priority_action_windows_v1::SeatPriorityWindowsV1;
    use crate::rl_session::FastActorResponseV1;

    fn episode(ids: [&str; 2], seed: u64, starter: u8, seat: u8) -> ExpandedEpisodeV1 {
        let registered = ids.map(|id| {
            let deck = crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(id).unwrap();
            let deck = deck.registered_configuration();
            ExpandedDeckListV1 {
                label: id.into(),
                mainboard: deck.mainboard().to_vec(),
                sideboard: deck.sideboard().to_vec(),
            }
        });
        ExpandedEpisodeV1 {
            id: "opening".into(),
            seed,
            starting_player: starter,
            learner_seat: seat,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            selected: registered.clone(),
            registered,
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 200_000,
            cube_flat_action_contract: false,
            hand_knowledge_by_name_v2: false,
            flat_v9: false,
            max_stack_objects: None,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            priority_windows: None,
            london_keep_offset: None,
            deck_format: None,
        }
    }

    #[test]
    fn opening_receipt_v1_matches_independent_deals_and_ordinary_session() {
        // Burn vs Rally repeats 0 and 1 from the public development schedule.
        // Generated independently with environment_randomization_v2_reference.
        for (seed, first, hashes) in [
            (
                7_095_852_784_692_750,
                0,
                [
                    "df7a114e74c138c5bb868685fea7d64bdfd4b7b8a137f5ad6dd17c67e6638116",
                    "d446de3a544b92c30d0d0c1aaae0e2f5386a4a29fca5e93762a35d9f842ac2cc",
                ],
            ),
            (
                1_590_968_166_637_300,
                1,
                [
                    "9ae8743475035fda5dccc71f29982678ebca2ed54661eb8a6dc679c2cc63ea5f",
                    "6bc464ddb76b7c53bae3d28db22ef0cec0a69220e2ea8c5c25e7a4b7d60b5c87",
                ],
            ),
        ] {
            for (seat, expected) in hashes.into_iter().enumerate() {
                let ids = if seat == 0 {
                    ["Burn", "Rally"]
                } else {
                    ["Rally", "Burn"]
                };
                let e = episode(ids, seed, first, seat as u8);
                let original = episode_session_for_test_v1(&e).unwrap();
                let (live, receipt) = e.start_with_opening_receipt_v1().unwrap();
                assert_eq!(receipt.deal_sha256, expected);
                assert_eq!(receipt.deal_seed, seed);
                assert_eq!(receipt.starting_player, first);
                assert_eq!(receipt.learner_seat as usize, seat);
                assert_eq!(
                    original.diagnostic_state_hash(),
                    live.diagnostic_state_hash()
                );
                assert_eq!(original.current_response(), live.current_response());
                let FastActorResponseV1::Decision(d) = live.current_response() else {
                    panic!("expected a live opening")
                };
                assert_eq!(
                    original.actor_visible_decision_v4(d).unwrap(),
                    live.actor_visible_decision_v4(d).unwrap()
                );
                let again: ExpandedEpisodeV1 =
                    serde_json::from_slice(&serde_json::to_vec(&e).unwrap()).unwrap();
                assert_eq!(again.start_with_opening_receipt_v1().unwrap().1, receipt);
            }
        }
    }

    #[test]
    fn opening_receipt_v1_mirror_keeps_the_deal_and_binds_the_requested_seat() {
        let mut e = episode(["Affinity"; 2], 5_329_499_723_806_235, 0, 0);
        let (_, a) = e.start_with_opening_receipt_v1().unwrap();
        assert_eq!(
            a.deal_sha256,
            "cd42ffbc9009a0ed53351c6383051589155a9a25b3c53f1c768a0b427fa1b35d"
        );
        e.learner_seat = 1;
        let (_, b) = e.start_with_opening_receipt_v1().unwrap();
        assert_eq!(a.deal_sha256, b.deal_sha256);
        assert_ne!(a.episode_sha256, b.episode_sha256);
        e.seed += 1;
        let (_, c) = e.start_with_opening_receipt_v1().unwrap();
        assert_ne!(c.deal_sha256, b.deal_sha256);
    }

    // Offline agreement with paper_paired_ppo_v1.py for the complete public
    // development panel. Never answer the first decision or load a policy.
    #[test]
    fn opening_receipt_v1_all_registered_deals_reach_an_actor_menu() {
        let labels = [
            "Wildfire/c19a76864de9",
            "Rally/1e349fa4fa7a",
            "Affinity/84a9eab1c406",
            "Elves/0643b1494373",
            "Spy/4d47f8a74557",
            "Burn/767fd2c27db3",
            "Terror/9f78b1c320c4",
            "CawGates/e20cd1d12a56",
            "Faeries/a8c6f236b1b4",
        ];
        let names = labels.map(|name| name.split_once('/').unwrap().0);
        let decks: [_; 9] = std::array::from_fn(|i| {
            let (name, label) = (names[i], labels[i]);
            let [mut deck, _] = episode([name; 2], 0, 0, 0).registered;
            deck.label = label.into();
            deck
        });
        let hash = |bytes: Vec<u8>| format!("{:x}", Sha256::digest(bytes));
        assert_eq!(
            hash(serde_json::to_vec(&decks).unwrap()),
            "d404e66d8a3ce3d3d48c8e5a61cc094923be0a5523f0be8206b8c6dca954746c"
        );

        let mut e = episode([names[0]; 2], 0, 0, 0);
        let mut measured = Vec::new();
        let mut distinct = std::collections::BTreeSet::new();
        let mut schedule = Vec::new();
        let mut cleanup = Vec::new();
        let seats = ["p0", "p1"];
        for (ai, &a) in names.iter().enumerate() {
            for (bi, &b) in names.iter().enumerate() {
                for repeat in 0..12 {
                    let key = ("kernel-paper-rl06-draft-v1", "development", a, b, repeat);
                    let bytes = Sha256::digest(serde_json::to_vec(&key).unwrap());
                    e.seed = u64::from_be_bytes(bytes[..8].try_into().unwrap()) >> 11;
                    e.starting_player = ((ai + bi + repeat) % 2) as u8;
                    let mut mirror = None;
                    for (seat, ids) in [[ai, bi], [bi, ai]].into_iter().enumerate() {
                        e.id = format!("rl06-dev-basilisk2-{:04}", measured.len());
                        e.learner_seat = seat as u8;
                        e.registered = ids.map(|id| decks[id].clone());
                        e.selected.clone_from(&e.registered);
                        let (live, receipt) = e.start_with_opening_receipt_v1().unwrap();
                        assert_eq!(receipt.deal_seed, e.seed);
                        assert_eq!(receipt.learner_seat, e.learner_seat);
                        assert_eq!(receipt.starting_player, e.starting_player);
                        let learner = seats[receipt.learner_seat as usize];
                        let first = seats[receipt.starting_player as usize];
                        schedule.push((a, b, receipt.deal_seed, learner, first));
                        let FastActorResponseV1::Decision(d) = live.current_response() else {
                            panic!("no opening menu for {}", e.id);
                        };
                        let graph = live
                            .actor_graph_v1(d)
                            .unwrap_or_else(|error| panic!("first menu for {}: {error:?}", e.id));
                        assert!(!graph.live_rows.is_empty());
                        assert_eq!(graph.live_rows.len(), d.legal_action_count as usize);
                        if graph.record.action_type == 3 {
                            let (v, menu) = live.actor_visible_decision_v4(d).unwrap();
                            assert_eq!(
                                v.projection.surface.phase,
                                crate::rl::ZoneIndependentStepV1::Cleanup
                            );
                            assert_eq!(v.own_hand.len(), 8);
                            assert_eq!(menu.len(), 8);
                            assert!(menu.iter().all(|a| matches!(a,
                                crate::rl::ActionSemanticV1::Discard { actor, cards }
                                if *actor == d.acting_player && cards.len() == 1)));
                            cleanup.push(measured.len());
                        }
                        if ai == bi {
                            // Only the requested learner and entry ID changed.
                            let current = (receipt.deal_sha256.clone(), d.acting_player, graph);
                            if let Some(first) = &mirror {
                                assert_eq!(first, &current);
                            } else {
                                mirror = Some(current);
                            }
                        }
                        distinct.insert(receipt.deal_sha256.clone());
                        let key = (a, b, receipt.deal_seed, learner);
                        measured.push((key, receipt.deal_sha256));
                    }
                }
            }
        }
        // The deal digest cannot detect a swapped starting seat.
        assert_eq!(
            hash(serde_json::to_vec(&("basilisk2", schedule)).unwrap()),
            "798337a2837ea52b1ac421082fd89fd24871559e30c2d2dd1c49492b6e2c5bc9"
        );
        assert_eq!(measured.len(), 1944);
        // Neither the starter's seven nor the other seat's eight offered
        // a land, Lotus Petal or the alternate payment for Land Grant.
        assert_eq!(
            cleanup,
            [533, 547, 589, 745, 761, 803, 807, 949, 950, 980, 981, 988, 1067, 1232, 1588, 1845]
        );
        assert_eq!(distinct.len(), 1836);
        measured.sort_unstable();
        assert_eq!(
            hash(serde_json::to_vec(&measured).unwrap()),
            "462aa796a243c7c4971cd010cfecce737df8ff1becee7c5d388188f3688aa539"
        );
    }

    #[test]
    fn opening_receipt_v1_preserves_preflight_and_refuses_off_profile_episodes() {
        let original = episode(["Burn", "Rally"], 17, 0, 0);
        let reject = |mutate: fn(&mut ExpandedEpisodeV1)| {
            let mut copy = original.clone();
            mutate(&mut copy);
            assert!(copy.start_with_opening_receipt_v1().is_err());
        };
        reject(|e| e.postboard = true);
        reject(|e| e.learner_seat = 2);
        reject(|e| e.starting_player = 2);
        reject(|e| e.selected.swap(0, 1));
        reject(|e| e.max_physical_decisions = 0);
        reject(|e| e.flat_v9 = true);
        reject(|e| e.cube_flat_action_contract = true);
        reject(|e| e.priority_windows = Some([SeatPriorityWindowsV1::HarnessV2; 2]));
        reject(|e| {
            e.opening = Some(crate::rl_session::pauper_london_v1::PauperOpeningV1::LondonV1)
        });
    }
}
