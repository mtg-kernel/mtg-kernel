//! A named episode may opt in. Older positional records end at flat_v9.
//! Reuse serde's struct visitor for both forms, including its duplicate-key checks.
use super::{ensure, ExpandedEpisodeV1};
use serde::de::value::{MapAccessDeserializer, SeqAccessDeserializer};
use serde::de::{Error, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub(crate) fn present_true<'de, D: Deserializer<'de>>(input: D) -> Result<bool, D::Error> {
    if bool::deserialize(input)? {
        Ok(true)
    } else {
        Err(D::Error::custom(
            "hand_knowledge_by_name_v2 must be true when present",
        ))
    }
}

impl Serialize for ExpandedEpisodeV1 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for ExpandedEpisodeV1 {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Episode;
        impl<'de> Visitor<'de> for Episode {
            type Value = ExpandedEpisodeV1;

            fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                out.write_str("a named episode or a legacy episode sequence")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                ExpandedEpisodeV1::deserialize(MapAccessDeserializer::new(map))
            }

            fn visit_seq<S: SeqAccess<'de>>(self, seq: S) -> Result<Self::Value, S::Error> {
                let episode = ExpandedEpisodeV1::deserialize(SeqAccessDeserializer::new(seq))?;
                if episode.hand_knowledge_by_name_v2 {
                    return Err(S::Error::custom(
                        "by-name Cube episodes require a named map",
                    ));
                }
                Ok(episode)
            }
        }
        input.deserialize_struct("ExpandedEpisodeV1", &[], Episode)
    }
}

impl ExpandedEpisodeV1 {
    pub(crate) fn check_cube_hand_v2(&self) -> Result<(), String> {
        ensure(
            !self.hand_knowledge_by_name_v2
                || (self.cube_flat_action_contract
                    && self.deck_format == Some(crate::sideboard::DeckFormatV1::Limited40V1)),
            "hand_knowledge_by_name_v2 requires the Cube action contract and limited40-v1",
        )
    }
}

pub(crate) fn check_batch<'a>(
    episodes: impl IntoIterator<Item = &'a ExpandedEpisodeV1>,
) -> Result<(), String> {
    let mut mode = None;
    #[cfg(feature = "eternal-fixtures")]
    let mut vintage = None;
    for episode in episodes {
        episode.check_cube_hand_v2()?;
        #[cfg(feature = "eternal-fixtures")]
        episode.check_unmixed_vintage_v1(&mut vintage)?;
        let expected = mode.get_or_insert(episode.hand_knowledge_by_name_v2);
        ensure(
            *expected == episode.hand_knowledge_by_name_v2,
            "cannot mix Cube hand profiles within one batch",
        )?;
    }
    Ok(())
}
