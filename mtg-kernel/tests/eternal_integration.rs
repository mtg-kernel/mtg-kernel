//! Consolidated integration tests; CI runs each module in its own process.

mtg_kernel::fast_global_allocator!();

#[path = "common/issue_v1.rs"]
mod issue_v1;

#[path = "eternal/card_semantics_e1_cube_v1.rs"]
mod card_semantics_e1_cube_v1;
#[path = "eternal/cube_b_census_v1.rs"]
mod cube_b_census_v1;
#[path = "eternal/cube_deck_signal_v1.rs"]
mod cube_deck_signal_v1;
#[path = "eternal/cube_draft_build_v1.rs"]
mod cube_draft_build_v1;
#[path = "eternal/cube_draft_v1.rs"]
mod cube_draft_v1;
#[path = "eternal/cube_foreign_adventure_v1.rs"]
mod cube_foreign_adventure_v1;
#[path = "eternal/cube_pod_runner_v1.rs"]
mod cube_pod_runner_v1;
#[path = "eternal/cube_training_driver_v1.rs"]
mod cube_training_driver_v1;
#[path = "eternal/eternal_bo3_v1.rs"]
mod eternal_bo3_v1;
#[path = "eternal/eternal_catalog_v1.rs"]
mod eternal_catalog_v1;
#[path = "eternal/eternal_cub_sacrifice_mana_v1.rs"]
mod eternal_cub_sacrifice_mana_v1;
#[path = "eternal/eternal_cube_c1a_v1.rs"]
mod eternal_cube_c1a_v1;
#[path = "eternal/eternal_cube_c1b_v1.rs"]
mod eternal_cube_c1b_v1;
#[path = "eternal/eternal_cube_c1c_v1.rs"]
mod eternal_cube_c1c_v1;
#[path = "eternal/eternal_cube_c2a_v1.rs"]
mod eternal_cube_c2a_v1;
#[path = "eternal/eternal_cube_c2b_v1.rs"]
mod eternal_cube_c2b_v1;
#[path = "eternal/eternal_cube_c2c_v1.rs"]
mod eternal_cube_c2c_v1;
#[path = "eternal/eternal_cube_c3a_v1.rs"]
mod eternal_cube_c3a_v1;
#[path = "eternal/eternal_cube_c3b_v1.rs"]
mod eternal_cube_c3b_v1;
#[path = "eternal/eternal_cube_c3c_v1.rs"]
mod eternal_cube_c3c_v1;
#[path = "eternal/eternal_cube_c4a_v1.rs"]
mod eternal_cube_c4a_v1;
#[path = "eternal/eternal_cube_c4b_v1.rs"]
mod eternal_cube_c4b_v1;
#[path = "eternal/eternal_cube_c4c_v1.rs"]
mod eternal_cube_c4c_v1;
#[path = "eternal/eternal_cube_c5a_v1.rs"]
mod eternal_cube_c5a_v1;
#[path = "eternal/eternal_cube_c5b_v1.rs"]
mod eternal_cube_c5b_v1;
#[path = "eternal/eternal_cube_c5c_v1.rs"]
mod eternal_cube_c5c_v1;
#[path = "eternal/eternal_cube_c5d_v1.rs"]
mod eternal_cube_c5d_v1;
#[path = "eternal/eternal_cube_c6a_v1.rs"]
mod eternal_cube_c6a_v1;
#[path = "eternal/eternal_cube_c6b_v1.rs"]
mod eternal_cube_c6b_v1;
#[path = "eternal/eternal_cube_c6c_v1.rs"]
mod eternal_cube_c6c_v1;
#[path = "eternal/eternal_cube_c7a_v1.rs"]
mod eternal_cube_c7a_v1;
#[path = "eternal/eternal_cube_c7b_v1.rs"]
mod eternal_cube_c7b_v1;
#[path = "eternal/eternal_cube_c7c_v1.rs"]
mod eternal_cube_c7c_v1;
#[path = "eternal/eternal_cube_c8a_v1.rs"]
mod eternal_cube_c8a_v1;
#[path = "eternal/eternal_cube_c8b_v1.rs"]
mod eternal_cube_c8b_v1;
#[path = "eternal/eternal_cube_c8c_v1.rs"]
mod eternal_cube_c8c_v1;
#[path = "eternal/eternal_cube_c9a_v1.rs"]
mod eternal_cube_c9a_v1;
#[path = "eternal/eternal_cube_c9b_v1.rs"]
mod eternal_cube_c9b_v1;
#[path = "eternal/eternal_cube_c9c_v1.rs"]
mod eternal_cube_c9c_v1;
#[path = "eternal/eternal_e9b_v1.rs"]
mod eternal_e9b_v1;
#[path = "eternal/eternal_kindred_v1.rs"]
mod eternal_kindred_v1;
#[path = "eternal/eternal_legacy_e2_v1.rs"]
mod eternal_legacy_e2_v1;
#[path = "eternal/eternal_legacy_e3_v1.rs"]
mod eternal_legacy_e3_v1;
#[path = "eternal/eternal_legacy_e5b_v1.rs"]
mod eternal_legacy_e5b_v1;
#[path = "eternal/eternal_legacy_e7a_v1.rs"]
mod eternal_legacy_e7a_v1;
#[path = "eternal/eternal_legacy_e8a_v1.rs"]
mod eternal_legacy_e8a_v1;
#[path = "eternal/eternal_legacy_e9a_v1.rs"]
mod eternal_legacy_e9a_v1;
#[path = "eternal/eternal_lotus_petal_v1.rs"]
mod eternal_lotus_petal_v1;
#[path = "eternal/eternal_moon_payment_v1.rs"]
mod eternal_moon_payment_v1;
#[path = "eternal/eternal_opening_v1.rs"]
mod eternal_opening_v1;
#[path = "eternal/eternal_outside_game_v1.rs"]
mod eternal_outside_game_v1;
#[path = "eternal/eternal_paid_mana_room_v1.rs"]
mod eternal_paid_mana_room_v1;
#[path = "eternal/eternal_pauper_e1_v1.rs"]
mod eternal_pauper_e1_v1;
#[path = "eternal/eternal_pauper_e6a_v1.rs"]
mod eternal_pauper_e6a_v1;
#[path = "eternal/eternal_pauper_e6b_v1.rs"]
mod eternal_pauper_e6b_v1;
#[path = "eternal/eternal_pauper_e8b_v1.rs"]
mod eternal_pauper_e8b_v1;
#[path = "eternal/eternal_pauper_pf1a_v1.rs"]
mod eternal_pauper_pf1a_v1;
#[path = "eternal/eternal_pauper_pf1b_v1.rs"]
mod eternal_pauper_pf1b_v1;
#[path = "eternal/eternal_pauper_pf1c_v1.rs"]
mod eternal_pauper_pf1c_v1;
#[path = "eternal/eternal_pauper_pf2a_v1.rs"]
mod eternal_pauper_pf2a_v1;
#[path = "eternal/eternal_pauper_pf2b_v1.rs"]
mod eternal_pauper_pf2b_v1;
#[path = "eternal/eternal_pauper_pf2c_v1.rs"]
mod eternal_pauper_pf2c_v1;
#[path = "eternal/eternal_phasing_v1.rs"]
mod eternal_phasing_v1;
#[path = "eternal/eternal_premodern_p1a_v1.rs"]
mod eternal_premodern_p1a_v1;
#[path = "eternal/eternal_premodern_p1b_v1.rs"]
mod eternal_premodern_p1b_v1;
#[path = "eternal/eternal_premodern_p2a_v1.rs"]
mod eternal_premodern_p2a_v1;
#[path = "eternal/eternal_premodern_p2b_v1.rs"]
mod eternal_premodern_p2b_v1;
#[path = "eternal/eternal_premodern_p2c_v1.rs"]
mod eternal_premodern_p2c_v1;
#[path = "eternal/eternal_premodern_p2d_v1.rs"]
mod eternal_premodern_p2d_v1;
#[path = "eternal/eternal_premodern_p3a_v1.rs"]
mod eternal_premodern_p3a_v1;
#[path = "eternal/eternal_premodern_p3b_v1.rs"]
mod eternal_premodern_p3b_v1;
#[path = "eternal/eternal_premodern_p3c_v1.rs"]
mod eternal_premodern_p3c_v1;
#[path = "eternal/eternal_premodern_p3d_v1.rs"]
mod eternal_premodern_p3d_v1;
#[path = "eternal/eternal_premodern_p3e_v1.rs"]
mod eternal_premodern_p3e_v1;
#[path = "eternal/eternal_premodern_p3f_v1.rs"]
mod eternal_premodern_p3f_v1;
#[path = "eternal/eternal_premodern_p3g_v1.rs"]
mod eternal_premodern_p3g_v1;
#[path = "eternal/eternal_premodern_p3h_v1.rs"]
mod eternal_premodern_p3h_v1;
#[path = "eternal/eternal_premodern_p3i_v1.rs"]
mod eternal_premodern_p3i_v1;
#[path = "eternal/eternal_public_extra_turns_v1.rs"]
mod eternal_public_extra_turns_v1;
#[path = "eternal/eternal_public_shroud_v1.rs"]
mod eternal_public_shroud_v1;
#[path = "eternal/eternal_scion_mana_v1.rs"]
mod eternal_scion_mana_v1;
#[path = "eternal/eternal_sideboard_s1a_v1.rs"]
mod eternal_sideboard_s1a_v1;
#[path = "eternal/eternal_sideboard_s1b_v1.rs"]
mod eternal_sideboard_s1b_v1;
#[path = "eternal/eternal_sideboard_s1c_v1.rs"]
mod eternal_sideboard_s1c_v1;
#[path = "eternal/eternal_sideboard_s1d_v1.rs"]
mod eternal_sideboard_s1d_v1;
#[path = "eternal/eternal_sideboard_s1e_v1.rs"]
mod eternal_sideboard_s1e_v1;
#[path = "eternal/eternal_sideboard_s1f_v1.rs"]
mod eternal_sideboard_s1f_v1;
#[path = "eternal/eternal_sideboard_s1g_v1.rs"]
mod eternal_sideboard_s1g_v1;
#[path = "eternal/eternal_sideboard_s1j_v1.rs"]
mod eternal_sideboard_s1j_v1;
#[path = "eternal/eternal_sideboard_s1l_v1.rs"]
mod eternal_sideboard_s1l_v1;
#[path = "eternal/eternal_sideboard_s1m_v1.rs"]
mod eternal_sideboard_s1m_v1;
#[path = "eternal/eternal_sideboard_s1n_v1.rs"]
mod eternal_sideboard_s1n_v1;
#[path = "eternal/eternal_sideboard_s1o_flagbearers_v1.rs"]
mod eternal_sideboard_s1o_flagbearers_v1;
#[path = "eternal/eternal_sideboard_s1o_v1.rs"]
mod eternal_sideboard_s1o_v1;
#[path = "eternal/eternal_sideboard_s1q_v1.rs"]
mod eternal_sideboard_s1q_v1;
#[path = "eternal/eternal_vintage_e4_v1.rs"]
mod eternal_vintage_e4_v1;
#[path = "eternal/eternal_vintage_e4b_v1.rs"]
mod eternal_vintage_e4b_v1;
#[path = "eternal/eternal_vintage_e5a_v1.rs"]
mod eternal_vintage_e5a_v1;
#[path = "eternal/eternal_vintage_e7b_v1.rs"]
mod eternal_vintage_e7b_v1;
#[path = "eternal/eternal_ward_public_v1.rs"]
mod eternal_ward_public_v1;
#[path = "eternal/hallow_overlap_v1.rs"]
mod hallow_overlap_v1;
#[path = "eternal/premodern_feb_jsonl_v1.rs"]
mod premodern_feb_jsonl_v1;

#[path = "eternal/bonder_owned_draws_v1.rs"]
mod bonder_owned_draws_v1;

#[path = "eternal/portent_owned_draws_v1.rs"]
mod portent_owned_draws_v1;

#[path = "eternal/standstill_owned_draws_v1.rs"]
mod standstill_owned_draws_v1;

#[path = "eternal/standard_staged_draws_v1.rs"]
mod standard_staged_draws_v1;

#[path = "eternal/knowledge_owned_draws_v1.rs"]
mod knowledge_owned_draws_v1;

#[path = "eternal/denial_owned_draws_v1.rs"]
mod denial_owned_draws_v1;

#[path = "eternal/older_save_replay_v1.rs"]
mod older_save_replay_v1;
#[path = "eternal/text_color_change_v1.rs"]
mod text_color_change_v1;

#[path = "eternal/popular_decks_v1.rs"]
mod popular_decks_v1;
#[path = "eternal/popular_ultima_older_saves_v1.rs"]
mod popular_ultima_older_saves_v1;
#[path = "eternal/popular_w01_v1.rs"]
mod popular_w01_v1;
#[path = "eternal/popular_w02_v1.rs"]
mod popular_w02_v1;
#[path = "eternal/popular_w03_v1.rs"]
mod popular_w03_v1;
#[path = "eternal/popular_w04_v1.rs"]
mod popular_w04_v1;
#[path = "eternal/popular_w05_v1.rs"]
mod popular_w05_v1;
#[path = "eternal/popular_w06_v1.rs"]
mod popular_w06_v1;
#[path = "eternal/popular_w07_v1.rs"]
mod popular_w07_v1;
#[path = "eternal/popular_w08_v1.rs"]
mod popular_w08_v1;
#[path = "eternal/popular_w09_v1.rs"]
mod popular_w09_v1;
