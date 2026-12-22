//! Exact provenance for an activated ability borrowed from an exiled card.
use crate::state::AbilitySourceContractV4;
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CauldronGrantV1 {
    pub host: AbilitySourceContractV4,
    pub donor: AbilitySourceContractV4,
    pub local_index: u16,
}

/// An absent grant preserves the hashes of preexisting snapshots.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CauldronGrantRecordV1(pub Option<CauldronGrantV1>);

impl CauldronGrantRecordV1 {
    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }
}

impl Hash for CauldronGrantRecordV1 {
    fn hash<H: Hasher>(&self, state: &mut H) {
        if let Some(grant) = self.0 {
            b"cauldron_grant_v1".hash(state);
            grant.hash(state);
        }
    }
}

#[cfg(all(test, feature = "standard-magezero-fixtures"))]
mod tests {
    /// The creature cards allowed for in each deck, sideboard included.
    const CREATURE_CARDS_PER_DECK: usize = 60;

    /// Eternal builds check two of the bundled metagame lists, not every deck
    /// a player can register: a custom main deck may have up to 10,000 cards.
    #[test]
    fn two_tracked_decks_fit_cauldron_action_indices() {
        use crate::card_def::{CardType, CARD_DEFS};
        let mut all_distinct = 0;
        let mut duplicate_limited = 0;
        for def in CARD_DEFS
            .iter()
            .filter(|def| def.has_type(CardType::Creature))
        {
            // Deliberately count back-face and nonbattlefield abilities too.
            all_distinct += def.activated_abilities.len() + def.mana_ability_choices.len();
            duplicate_limited += 7 * def
                .activated_abilities
                .iter()
                .filter(|a| a.max_activations_per_turn.is_some())
                .count();
            if def.name == "Surge Engine" {
                duplicate_limited += 7;
            }
        }
        let host = CARD_DEFS
            .iter()
            .map(|def| def.activated_abilities.len())
            .max()
            .unwrap_or(0);
        if cfg!(feature = "eternal-fixtures") {
            // The whole Eternal catalog exiled at once has too many abilities
            // for the count above, but two tracked decks never hold it all.
            let most = most_creature_cards_in_a_tracked_list();
            assert!(
                (1..=CREATURE_CARDS_PER_DECK).contains(&most),
                "a tracked list holds {most} creature cards"
            );
            let granted = most_abilities_from_two_decks();
            // The host's own abilities come first. Behind them are at most
            // three kept places: a Stage copy ability and two Equipment ones.
            // Actions 250 to 255 belong to Rain of Filth, Urza's Saga, Swift
            // Reconfiguration, Lurker and turning face up.
            assert!(
                host + 3 + granted <= 250,
                "Cauldron needs wider action indices: {granted} granted + {host} host + 3 kept"
            );
            return;
        }
        assert!(all_distinct + duplicate_limited + host + 1 < 255,
            "Cauldron needs wider action indices: {all_distinct} distinct + {duplicate_limited} duplicate limited + {host} host + Equipment gap");
    }

    /// The most creature cards in one bundled metagame list, main deck and
    /// sideboard together. A card this build lacks can't be in a game, so it
    /// isn't counted.
    fn most_creature_cards_in_a_tracked_list() -> usize {
        use crate::card_def::{card_id_by_name, CardType, CARD_DEFS};
        let mut most: usize = 0;
        for snapshot in [
            include_str!("../../data/eternal_v1/meta_snapshot_mtggoldfish_20261026.json"),
            include_str!("../../data/eternal_v1/meta_snapshot_mtgtop8_pauper_20261121.json"),
            include_str!("../../data/eternal_v1/meta_snapshot_mtgtop8_premodern_20261101.json"),
        ] {
            let snapshot: serde_json::Value = serde_json::from_str(snapshot).unwrap();
            for lists in snapshot["formats"].as_object().unwrap().values() {
                for list in lists.as_array().unwrap() {
                    let mut creatures = 0;
                    for zone in ["mainboard", "sideboard"] {
                        for row in list[zone].as_array().unwrap() {
                            let Some(id) = card_id_by_name(row[1].as_str().unwrap()) else {
                                continue;
                            };
                            if CARD_DEFS[usize::from(id)].has_type(CardType::Creature) {
                                creatures += row[0].as_u64().unwrap() as usize;
                            }
                        }
                    }
                    most = most.max(creatures);
                }
            }
        }
        most
    }

    /// The most abilities one creature can borrow when Cauldrons have exiled
    /// two decks of [`CREATURE_CARDS_PER_DECK`] creature cards each. The first
    /// copy of a card adds every ability a Cauldron lends. Each of its seven
    /// other copies adds only the abilities with an activation limit, because
    /// equal unlimited abilities share one action. Taking the best cards
    /// first gives an upper bound.
    fn most_abilities_from_two_decks() -> usize {
        use crate::card_def::{CardType, CARD_DEFS};
        let mut added: Vec<usize> = Vec::new();
        for (id, def) in CARD_DEFS.iter().enumerate() {
            // Tokens cease to exist in exile, so they never lend abilities.
            if def.is_token || !def.has_type(CardType::Creature) {
                continue;
            }
            let (mut lent, mut limited) = (0, 0);
            for local in 0..def.activated_abilities.len() + def.mana_ability_choices.len() {
                let Some(ability) =
                    crate::standard_cards_v1::cauldron_ability_of(id as u16, local as u16)
                else {
                    continue;
                };
                lent += 1;
                if ability.max_activations_per_turn.is_some()
                    || (def.name == "Surge Engine" && local == 2)
                {
                    limited += 1;
                }
            }
            added.push(lent);
            added.extend([limited; 7]);
        }
        added.sort_unstable_by(|a, b| b.cmp(a));
        added.iter().take(2 * CREATURE_CARDS_PER_DECK).sum()
    }
}
