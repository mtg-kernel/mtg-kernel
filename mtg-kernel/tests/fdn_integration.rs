//! Consolidated integration tests; CI runs each module in its own process.

mtg_kernel::fast_global_allocator!();

#[path = "common/issue_v1.rs"]
mod issue_v1;

#[cfg(feature = "limited-fdn-fixtures")]
mod fixture_turn_v1 {
    include!("common/fixture_turn_v1.rs");
}

#[path = "fdn/fdn_activated_combat_v1.rs"]
mod fdn_activated_combat_v1;
#[path = "fdn/fdn_aetherize_v1.rs"]
mod fdn_aetherize_v1;
#[path = "fdn/fdn_arbiter_of_woe_v1.rs"]
mod fdn_arbiter_of_woe_v1;
#[path = "fdn/fdn_armasaur_guide_v1.rs"]
mod fdn_armasaur_guide_v1;
#[path = "fdn/fdn_attack_draw_triggers_v1.rs"]
mod fdn_attack_draw_triggers_v1;
#[path = "fdn/fdn_banishing_light_v1.rs"]
mod fdn_banishing_light_v1;
#[path = "fdn/fdn_bloodthirsty_conqueror_v49.rs"]
mod fdn_bloodthirsty_conqueror_v49;
#[path = "fdn/fdn_bloom_tender_v1.rs"]
mod fdn_bloom_tender_v1;
#[path = "fdn/fdn_bounty_v1.rs"]
mod fdn_bounty_v1;
#[path = "fdn/fdn_brineborn_cutthroat_v1.rs"]
mod fdn_brineborn_cutthroat_v1;
#[path = "fdn/fdn_bulk_up_v1.rs"]
mod fdn_bulk_up_v1;
#[path = "fdn/fdn_casting_triggers_v1.rs"]
mod fdn_casting_triggers_v1;
#[path = "fdn/fdn_celestial_armor_v1.rs"]
mod fdn_celestial_armor_v1;
#[path = "fdn/fdn_combat_cards_v1.rs"]
mod fdn_combat_cards_v1;
#[path = "fdn/fdn_condemn_v1.rs"]
mod fdn_condemn_v1;
#[path = "fdn/fdn_controller_flash_v1.rs"]
mod fdn_controller_flash_v1;
#[path = "fdn/fdn_counter_creatures_v1.rs"]
mod fdn_counter_creatures_v1;
#[path = "fdn/fdn_counters_threats_v1.rs"]
mod fdn_counters_threats_v1;
#[path = "fdn/fdn_creature_power_and_elf_v1.rs"]
mod fdn_creature_power_and_elf_v1;
#[path = "fdn/fdn_divine_resilience_v1.rs"]
mod fdn_divine_resilience_v1;
#[path = "fdn/fdn_draw_creatures_v1.rs"]
mod fdn_draw_creatures_v1;
#[path = "fdn/fdn_dreadwing_scavenger_v1.rs"]
mod fdn_dreadwing_scavenger_v1;
#[path = "fdn/fdn_equipment_search_v1.rs"]
mod fdn_equipment_search_v1;
#[path = "fdn/fdn_exsanguinate_v1.rs"]
mod fdn_exsanguinate_v1;
#[path = "fdn/fdn_felidar_savior_v1.rs"]
mod fdn_felidar_savior_v1;
#[path = "fdn/fdn_ferocious_attacks_v1.rs"]
mod fdn_ferocious_attacks_v1;
#[path = "fdn/fdn_fiery_annihilation_v1.rs"]
mod fdn_fiery_annihilation_v1;
#[path = "fdn/fdn_fight_v1.rs"]
mod fdn_fight_v1;
#[path = "fdn/fdn_first_lifegain_v1.rs"]
mod fdn_first_lifegain_v1;
#[path = "fdn/fdn_fixture_batch_a_v1.rs"]
mod fdn_fixture_batch_a_v1;
#[path = "fdn/fdn_fixture_batch_b_v1.rs"]
mod fdn_fixture_batch_b_v1;
#[path = "fdn/fdn_folly_v1.rs"]
mod fdn_folly_v1;
#[path = "fdn/fdn_gainlands_lifegain_v1.rs"]
mod fdn_gainlands_lifegain_v1;
#[path = "fdn/fdn_graveyard_triggers_v1.rs"]
mod fdn_graveyard_triggers_v1;
#[path = "fdn/fdn_hare_apparent_v1.rs"]
mod fdn_hare_apparent_v1;
#[path = "fdn/fdn_heartfire_immolator_v1.rs"]
mod fdn_heartfire_immolator_v1;
#[path = "fdn/fdn_high_society_hunter_v1.rs"]
mod fdn_high_society_hunter_v1;
#[path = "fdn/fdn_homunculus_creature_v1.rs"]
mod fdn_homunculus_creature_v1;
#[path = "fdn/fdn_inspiring_call_v1.rs"]
mod fdn_inspiring_call_v1;
#[path = "fdn/fdn_inspiring_paladin_v1.rs"]
mod fdn_inspiring_paladin_v1;
#[path = "fdn/fdn_instant_sorcery_reducers_v1.rs"]
mod fdn_instant_sorcery_reducers_v1;
#[path = "fdn/fdn_keyword_creatures_v1.rs"]
mod fdn_keyword_creatures_v1;
#[path = "fdn/fdn_kiora_creature_v1.rs"]
mod fdn_kiora_creature_v1;
#[path = "fdn/fdn_koma_creature_v1.rs"]
mod fdn_koma_creature_v1;
#[path = "fdn/fdn_legend_rule_v1.rs"]
mod fdn_legend_rule_v1;
#[path = "fdn/fdn_library_search_v1.rs"]
mod fdn_library_search_v1;
#[path = "fdn/fdn_lifegain_creatures_v1.rs"]
mod fdn_lifegain_creatures_v1;
#[path = "fdn/fdn_luminous_rebuke_v1.rs"]
mod fdn_luminous_rebuke_v1;
#[path = "fdn/fdn_lunar_insight_v1.rs"]
mod fdn_lunar_insight_v1;
#[path = "fdn/fdn_micromancer_v1.rs"]
mod fdn_micromancer_v1;
#[path = "fdn/fdn_mill_modal_v1.rs"]
mod fdn_mill_modal_v1;
#[path = "fdn/fdn_mischievous_pup_v1.rs"]
mod fdn_mischievous_pup_v1;
#[path = "fdn/fdn_morbid_landfall_v1.rs"]
mod fdn_morbid_landfall_v1;
#[path = "fdn/fdn_needletooth_pack_v1.rs"]
mod fdn_needletooth_pack_v1;
#[path = "fdn/fdn_nessian_hornbeetle_v1.rs"]
mod fdn_nessian_hornbeetle_v1;
#[path = "fdn/fdn_offer_v1.rs"]
mod fdn_offer_v1;
#[path = "fdn/fdn_older_untap_saves_v1.rs"]
mod fdn_older_untap_saves_v1;
#[path = "fdn/fdn_other_creature_sacrifice_v1.rs"]
mod fdn_other_creature_sacrifice_v1;
#[path = "fdn/fdn_panda_older_saves_v1.rs"]
mod fdn_panda_older_saves_v1;
#[path = "fdn/fdn_paradise_druid_v1.rs"]
mod fdn_paradise_druid_v1;
#[path = "fdn/fdn_pilfer_v1.rs"]
mod fdn_pilfer_v1;
#[path = "fdn/fdn_prowler_creature_v1.rs"]
mod fdn_prowler_creature_v1;
#[path = "fdn/fdn_raid_entries_v1.rs"]
mod fdn_raid_entries_v1;
#[path = "fdn/fdn_raise_past_v1.rs"]
mod fdn_raise_past_v1;
#[path = "fdn/fdn_removal_tricks_v1.rs"]
mod fdn_removal_tricks_v1;
#[path = "fdn/fdn_rise_dark_realms_v1.rs"]
mod fdn_rise_dark_realms_v1;
#[path = "fdn/fdn_run_away_together_v1.rs"]
mod fdn_run_away_together_v1;
#[path = "fdn/fdn_scavenging_ooze_v1.rs"]
mod fdn_scavenging_ooze_v1;
#[path = "fdn/fdn_searslicer_goblin_v1.rs"]
mod fdn_searslicer_goblin_v1;
#[path = "fdn/fdn_second_rite_v1.rs"]
mod fdn_second_rite_v1;
#[path = "fdn/fdn_self_reflection_v1.rs"]
mod fdn_self_reflection_v1;
#[path = "fdn/fdn_simple_triggers_v1.rs"]
mod fdn_simple_triggers_v1;
#[path = "fdn/fdn_sire_life_ward_v1.rs"]
mod fdn_sire_life_ward_v1;
#[path = "fdn/fdn_skeleton_v1.rs"]
mod fdn_skeleton_v1;
#[path = "fdn/fdn_skyknight_squire_v1.rs"]
mod fdn_skyknight_squire_v1;
#[path = "fdn/fdn_soul_shackled_zombie_v1.rs"]
mod fdn_soul_shackled_zombie_v1;
#[path = "fdn/fdn_soulcaller_v1.rs"]
mod fdn_soulcaller_v1;
#[path = "fdn/fdn_sower_of_chaos_v1.rs"]
mod fdn_sower_of_chaos_v1;
#[path = "fdn/fdn_squad_rallier_v1.rs"]
mod fdn_squad_rallier_v1;
#[path = "fdn/fdn_static_team_boosts_v1.rs"]
mod fdn_static_team_boosts_v1;
#[path = "fdn/fdn_stroke_midnight_v1.rs"]
mod fdn_stroke_midnight_v1;
#[path = "fdn/fdn_subtype_cost_reducers_v1.rs"]
mod fdn_subtype_cost_reducers_v1;
#[path = "fdn/fdn_surveil_many_v1.rs"]
mod fdn_surveil_many_v1;
#[path = "fdn/fdn_sylvan_scavenging_v1.rs"]
mod fdn_sylvan_scavenging_v1;
#[path = "fdn/fdn_targeted_spells_v1.rs"]
mod fdn_targeted_spells_v1;
#[path = "fdn/fdn_tokens_auras_v1.rs"]
mod fdn_tokens_auras_v1;
#[path = "fdn/fdn_triggers_tricks_v1.rs"]
mod fdn_triggers_tricks_v1;
#[path = "fdn/fdn_uncharted_voyage_v1.rs"]
mod fdn_uncharted_voyage_v1;
#[path = "fdn/fdn_vengeful_bloodwitch_v1.rs"]
mod fdn_vengeful_bloodwitch_v1;
#[path = "fdn/fdn_wardens_cycle_v1.rs"]
mod fdn_wardens_cycle_v1;
#[path = "fdn/fdn_witness_protection_v1.rs"]
mod fdn_witness_protection_v1;

#[path = "fdn/fdn_authority_of_the_consuls_v1.rs"]
mod fdn_authority_of_the_consuls_v1;

#[path = "fdn/fdn_involuntary_employment_v1.rs"]
mod fdn_involuntary_employment_v1;

#[path = "fdn/fdn_frenzied_goblin_v1.rs"]
mod fdn_frenzied_goblin_v1;

#[path = "fdn/fdn_slumbering_cerberus_v1.rs"]
mod fdn_slumbering_cerberus_v1;

#[path = "fdn/fdn_gorehorn_raider_v1.rs"]
mod fdn_gorehorn_raider_v1;
#[path = "fdn/fdn_gutless_plunderer_v1.rs"]
mod fdn_gutless_plunderer_v1;
#[path = "fdn/fdn_mild_mannered_librarian_v1.rs"]
mod fdn_mild_mannered_librarian_v1;
#[path = "fdn/fdn_wildwood_scourge_v1.rs"]
mod fdn_wildwood_scourge_v1;

#[path = "fdn/fdn_ashroot_animist_v1.rs"]
mod fdn_ashroot_animist_v1;
#[path = "fdn/fdn_juggernaut_v1.rs"]
mod fdn_juggernaut_v1;

#[path = "fdn/fdn_strongbox_raider_v1.rs"]
mod fdn_strongbox_raider_v1;

#[path = "fdn/fdn_vampire_gourmand_v1.rs"]
mod fdn_vampire_gourmand_v1;

#[path = "fdn/fdn_inspiration_from_beyond_v1.rs"]
mod fdn_inspiration_from_beyond_v1;
#[path = "fdn/fdn_krenko_v1.rs"]
mod fdn_krenko_v1;
#[path = "fdn/fdn_soulstone_kellan_v1.rs"]
mod fdn_soulstone_kellan_v1;

#[path = "fdn/fdn_elenda_v1.rs"]
mod fdn_elenda_v1;
#[path = "fdn/fdn_spinner_of_souls_v1.rs"]
mod fdn_spinner_of_souls_v1;
