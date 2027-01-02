//! Whom an ordinary halt is charged to (issue #1342, M3).
//!
//! In runs with `encoder_refusal_voids` and the by-name hand profile, every
//! row of `non-natural.json` names the source card and the physical seat of
//! the last action submitted, read before it was submitted, as the halt
//! census does. An action without a source, such as a pass, and a game
//! without any action have values of their own. A row there without this
//! object is an error, never "no source". Every other run keeps its rows as
//! they were, and its ledgers refuse the object. No ledger takes `null` or an
//! array in its place.

use super::encoder_refusal_voids_v1::card_name_v1;
use super::ensure;
use serde::de::{value::MapAccessDeserializer, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

const SCHEMA: &str = "mtg-kernel-m3-halt-charge/v1";

/// The last action submitted in a game, if any: the registry number of its
/// source card, or `None` without a source, and the physical seat.
pub(super) type SubmittedV1 = Option<(Option<u16>, u8)>;

/// The last action submitted: the card (its registry number and name) that is
/// the action's source, and the physical seat that acted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum LastActionV1 {
    Card { id: u16, name: String, seat: u8 },
    NoSource { seat: u8 },
    NoSubmission,
}

impl LastActionV1 {
    pub(super) fn of(action: SubmittedV1) -> Self {
        match action {
            None => Self::NoSubmission,
            Some((None, seat)) => Self::NoSource { seat },
            Some((Some(id), seat)) => Self::Card {
                id,
                name: card_name_v1(id).unwrap_or_default(),
                seat,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HaltChargeV1 {
    schema: String,
    last_action: LastActionV1,
    /// Completed physical decisions of both seats at the halt.
    physical_decisions: u64,
}

impl HaltChargeV1 {
    pub(super) fn new(last_action: SubmittedV1, physical_decisions: u64) -> Self {
        Self {
            schema: SCHEMA.into(),
            last_action: LastActionV1::of(last_action),
            physical_decisions,
        }
    }
}

/// Reads the `charge` of a row that has one, and takes an object only. By
/// itself, serde would read `null` as a row without one, and the members in an
/// array too.
pub(super) fn present<'de, D: Deserializer<'de>>(
    charge: D,
) -> Result<Option<HaltChargeV1>, D::Error> {
    struct Object;
    impl<'de> Visitor<'de> for Object {
        type Value = HaltChargeV1;

        fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            out.write_str("a `charge` object")
        }

        /// The derived reader refuses a member that is unknown or comes twice.
        fn visit_map<M: MapAccess<'de>>(self, members: M) -> Result<Self::Value, M::Error> {
            HaltChargeV1::deserialize(MapAccessDeserializer::new(members))
        }
    }
    charge.deserialize_map(Object).map(Some)
}

/// `required`: the ledger belongs to a run that charges its halts.
/// `steps`: the policy steps of the halted game, from the same row.
pub(super) fn check(
    charge: Option<&HaltChargeV1>,
    required: bool,
    steps: u64,
) -> Result<(), String> {
    ensure(
        charge.is_some() == required,
        if required {
            "an ordinary halt of this run names no charged action"
        } else {
            "an ordinary halt names a charged action in a run that charges none"
        },
    )?;
    let Some(charge) = charge else { return Ok(()) };
    ensure(
        charge.schema == SCHEMA
            && match &charge.last_action {
                LastActionV1::Card { id, name, seat } => {
                    *seat < 2 && card_name_v1(*id).as_ref() == Some(name)
                }
                LastActionV1::NoSource { seat } => *seat < 2,
                LastActionV1::NoSubmission => true,
            },
        "an ordinary halt names an invalid charged action",
    )?;
    // Every step submits an action, and a physical decision has one or more.
    ensure(
        (charge.last_action == LastActionV1::NoSubmission) == (steps == 0)
            && charge.physical_decisions <= steps,
        "an ordinary halt's charge does not fit its number of steps",
    )
}

#[cfg(test)]
mod tests {
    use super::super::encoder_refusal_voids_v1::tests::halt_at_v1;
    use super::super::NonNaturalLedgerEntryV1;
    use super::*;
    use crate::card_def::card_id_by_name;
    use serde_json::{json, Value};

    #[test]
    fn a_charge_names_the_card_no_source_or_no_action() {
        let forest = card_id_by_name("Forest").unwrap();
        for (action, decisions, steps, shown) in [
            (
                Some((Some(forest), 1)),
                41,
                44,
                json!({"card": {"id": forest, "name": "Forest", "seat": 1}}),
            ),
            (Some((None, 0)), 41, 41, json!({"no_source": {"seat": 0}})),
            // Halted inside its first decision, which takes several steps.
            (Some((None, 0)), 0, 1, json!({"no_source": {"seat": 0}})),
            (None, 0, 0, json!("no_submission")),
        ] {
            let charge = HaltChargeV1::new(action, decisions);
            check(Some(&charge), true, steps).unwrap();
            let document = json!(charge);
            assert_eq!(
                document,
                json!({
                    "schema": "mtg-kernel-m3-halt-charge/v1",
                    "last_action": shown,
                    "physical_decisions": decisions,
                })
            );
            assert_eq!(
                serde_json::from_value::<HaltChargeV1>(document).unwrap(),
                charge
            );
        }
    }

    /// Every ledger is read from text, as here.
    #[test]
    fn a_row_takes_its_charge_only_as_an_object() {
        let mut row = halt_at_v1(1);
        row.charge = Some(HaltChargeV1::new(None, 0));
        let text = serde_json::to_string(&row).unwrap();
        let good = serde_json::to_string(&row.charge).unwrap();
        let read = |charge: &str| {
            let text = text.replace(&good, charge);
            let row = serde_json::from_str::<NonNaturalLedgerEntryV1>(&text);
            row.map(|row| row.charge).map_err(|e| e.to_string())
        };
        assert_eq!(read(&good).unwrap(), row.charge);
        let [twice, unknown] = [r#""physical_decisions":0"#, r#""note":0"#]
            .map(|more| good.replace('}', &format!(",{more}}}")));
        for (wrong, expected) in [
            ("null", "null, expected a `charge` object"),
            (
                r#"["mtg-kernel-m3-halt-charge/v1","no_submission",0]"#,
                "sequence, expected a `charge` object",
            ),
            (&*twice, "duplicate field `physical_decisions`"),
            (&*unknown, "unknown field `note`"),
        ] {
            let error = read(wrong).unwrap_err();
            assert!(error.contains(expected), "{wrong}: {error}");
        }
    }

    #[test]
    fn a_missing_or_invalid_charge_is_never_no_source() {
        let forest = card_id_by_name("Forest").unwrap();
        let good = json!(HaltChargeV1::new(Some((Some(forest), 1)), 41));
        let read = |document: Value| -> Result<(), String> {
            let charge: HaltChargeV1 =
                serde_json::from_value(document).map_err(|e| e.to_string())?;
            check(Some(&charge), true, 41)
        };
        read(good.clone()).unwrap();
        for (path, wrong) in [
            ("/schema", json!("mtg-kernel-m3-halt-charge/v2")),
            ("/last_action", Value::Null),
            ("/last_action", json!("no_source")),
            ("/last_action", json!("no_submission")),
            ("/last_action", json!({"no_source": {"seat": 2}})),
            ("/last_action", json!({"no_source": {}})),
            ("/last_action/card/seat", json!(2)),
            ("/last_action/card/name", json!("Island")),
            ("/last_action/card/id", json!(u16::MAX)),
            ("/last_action/card/id", Value::Null),
            ("/physical_decisions", json!(-1)),
        ] {
            let mut document = good.clone();
            *document.pointer_mut(path).unwrap() = wrong.clone();
            assert!(read(document).is_err(), "{path} {wrong}");
        }
        for member in ["schema", "last_action", "physical_decisions"] {
            let mut document = good.clone();
            document.as_object_mut().unwrap().remove(member);
            assert!(read(document).is_err(), "{member}");
        }
        let mut document = good;
        document["more"] = json!(1);
        assert!(read(document).is_err());

        let charge = HaltChargeV1::new(Some((None, 0)), 1);
        assert!(check(None, true, 1).is_err());
        assert!(check(Some(&charge), false, 1).is_err());
        check(None, false, 1).unwrap();
    }

    /// A row can't claim more decisions than steps, and "no action" only
    /// where the game had none.
    #[test]
    fn a_charge_fits_the_steps_of_its_game() {
        let forest = card_id_by_name("Forest").unwrap();
        let (card, pass) = (Some((Some(forest), 1)), Some((None, 1)));
        for (action, decisions, steps, fits) in [
            (card, 1, 1, true),
            (card, 2, 1, false),
            (pass, 4, 1, false),
            (pass, 0, 1, true),
            (pass, 0, 0, false),
            (card, 0, 0, false),
            (None, 0, 0, true),
            (None, 0, 1, false),
            (None, 1, 0, false),
        ] {
            let charge = HaltChargeV1::new(action, decisions);
            assert_eq!(
                check(Some(&charge), true, steps).is_ok(),
                fits,
                "{action:?}, {decisions} decisions, {steps} steps"
            );
        }
    }
}
