//! Reproduce the damage frontier that actually created an open operation.
//! A versionless capture must reproduce the entire serialized game under one
//! historical rule set, including earlier answers and packet ordinals.
use super::{
    as_recorded_in_replay, has_pending, GameState, HallowCheckpointV1, ValidationReplayV1,
};
use serde::{Deserialize, Serialize};
use std::cell::Cell;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(super) enum Order {
    HallowOnly,
    CircleGlobal,
    StampedCircleGlobal,
    SphereOjer,
    Expanded,
    SoulScar,
}

thread_local! {
    static ORDER: Cell<(Order, Option<Order>)> = const {
        Cell::new((Order::SoulScar, Some(Order::SoulScar)))
    };
}

pub(crate) fn legacy_damage_order_v1() -> bool {
    ORDER.with(|mode| !matches!(mode.get().0, Order::Expanded | Order::SoulScar))
}

pub(crate) fn soul_scar_damage_order_v1() -> bool {
    cfg!(feature = "eternal-fixtures") && ORDER.with(|mode| mode.get().0 == Order::SoulScar)
}

fn soul_scar_present(state: &GameState) -> bool {
    let Some(id) = crate::card_def::card_id_by_name(crate::eternal_cube_c7b_v1::SOUL_SCAR_MAGE)
    else {
        return false;
    };
    state
        .objects
        .iter()
        .any(|(_, object)| object.card_def == id)
}

pub(super) fn checkpoint_marker(original: &GameState, checkpoint: &GameState) -> Option<Order> {
    if !cfg!(feature = "eternal-fixtures") {
        return None;
    }
    match ORDER.with(|mode| mode.get().1)? {
        Order::SoulScar => (soul_scar_present(original) || soul_scar_present(checkpoint))
            .then_some(Order::SoulScar),
        other => Some(other),
    }
}

pub(crate) fn legacy_hallow_only_v1() -> bool {
    ORDER.with(|mode| mode.get().0 == Order::HallowOnly)
}

pub(crate) fn legacy_sphere_order_v1() -> bool {
    ORDER.with(|mode| mode.get().0 == Order::SphereOjer)
}

pub(super) fn stamp_checkpoint() -> bool {
    !legacy_damage_order_v1()
}

pub(super) fn stamp_circle_global() -> bool {
    ORDER.with(|mode| mode.get().0 == Order::StampedCircleGlobal)
}

impl Order {
    pub(super) fn with<T>(self, marker: Option<Order>, f: impl FnOnce() -> T) -> T {
        struct Restore((Order, Option<Order>));
        impl Drop for Restore {
            fn drop(&mut self) {
                ORDER.with(|mode| mode.set(self.0));
            }
        }
        let _restore = Restore(ORDER.with(|mode| mode.replace((self, marker))));
        f()
    }
}

pub(super) fn recorded_order(
    state: &GameState,
    pending: &HallowCheckpointV1,
    replay: &mut ValidationReplayV1,
) -> Result<Order, String> {
    let marker = state.engine.linked_aura_operation_v1.damage_order;
    let mut check = |order: Order| {
        order.with(marker, || {
            as_recorded_in_replay(replay, |replay| {
                let expected = replay.rebuild(
                    &pending.original,
                    &pending.operation,
                    &pending.answers,
                    pending.used_banner,
                    None,
                    None,
                )?;
                if expected == *state && has_pending(&expected) {
                    Ok(order)
                } else {
                    Err(
                        "Hallow checkpoint changed its original operation or beneficiary menu"
                            .into(),
                    )
                }
            })
        })
    };
    if let Some(order) = marker {
        return check(order);
    }
    if pending.expanded_damage_order {
        return check(Order::Expanded);
    }
    if pending.circle_global_order {
        return check(Order::StampedCircleGlobal);
    }
    legacy_order(check)
}

/// Each digest attempt has already checked its own replay budget in
/// `as_recorded_in_replay`. Only an ordinary mismatch can justify trying
/// another historical order, even when an unmetered replay owned its budget.
fn legacy_order(mut check: impl FnMut(Order) -> Result<Order, String>) -> Result<Order, String> {
    for order in [Order::HallowOnly, Order::CircleGlobal] {
        match check(order) {
            Err(refusal) if !crate::step_bound_v1::is_crossing_refusal_v1(&refusal) => {}
            result => return result,
        }
    }
    check(Order::SphereOjer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::step_bound_v1::{
        INTERVAL_CROSSED_V1, LINKED_REPLAY_CROSSED_V1, RECONSTRUCTION_CROSSED_V1,
    };

    const ORDERS: [Order; 3] = [Order::HallowOnly, Order::CircleGlobal, Order::SphereOjer];

    #[test]
    fn a_crossing_ends_the_legacy_damage_order_search() {
        for crossing in [
            RECONSTRUCTION_CROSSED_V1,
            LINKED_REPLAY_CROSSED_V1,
            INTERVAL_CROSSED_V1,
        ] {
            for (i, stop) in ORDERS.into_iter().enumerate() {
                let mut attempts = Vec::new();
                let result = legacy_order(|order| {
                    attempts.push(order);
                    if order == stop {
                        Err(crossing.into())
                    } else {
                        Err("different damage frontier".into())
                    }
                });
                assert_eq!(attempts, ORDERS[..=i]);
                assert_eq!(result.unwrap_err(), crossing);
            }
        }
    }

    #[test]
    fn an_ordinary_mismatch_still_tries_the_next_legacy_order() {
        for (i, matched) in ORDERS.into_iter().enumerate() {
            let mut attempts = Vec::new();
            let result = legacy_order(|order| {
                attempts.push(order);
                if order == matched {
                    Ok(order)
                } else {
                    Err("different damage frontier".into())
                }
            });
            assert_eq!(attempts, ORDERS[..=i]);
            assert_eq!(result, Ok(matched));
        }
        let result = legacy_order(|order| Err(format!("{order:?}")));
        assert_eq!(result, Err("SphereOjer".into()));
    }
}
