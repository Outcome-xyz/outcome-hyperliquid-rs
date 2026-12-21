//! The `cancel` and `modify` actions.
//!
//! **Field declaration order is wire order**, as for every action in this crate.

use serde::Serialize;

use crate::actions::{AssetId, Error, Order};

/// One cancel by exchange order id. Wire form `{a, o}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Cancel {
    /// Asset id of the outcome side the order is on.
    pub a: AssetId,
    /// Exchange order id. Real ids are above 2^32.
    pub o: u64,
}

wire_tag!(
    /// `"cancel"`.
    CancelTag,
    "cancel"
);
wire_tag!(
    /// `"modify"`.
    ModifyTag,
    "modify"
);

/// The `cancel` action: `{type, cancels}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CancelAction {
    #[serde(rename = "type")]
    kind: CancelTag,
    cancels: Vec<Cancel>,
}

impl CancelAction {
    /// A cancel action.
    ///
    /// # Errors
    ///
    /// [`Error::EmptyList`] if `cancels` is empty.
    pub fn new(cancels: Vec<Cancel>) -> Result<Self, Error> {
        if cancels.is_empty() {
            return Err(Error::EmptyList("cancels"));
        }
        Ok(Self {
            kind: CancelTag,
            cancels,
        })
    }

    /// The cancels, in wire order.
    #[must_use]
    pub fn cancels(&self) -> &[Cancel] {
        &self.cancels
    }
}

/// Hyperliquid's `always_place` flag on a modify: the wire key `a`, written only as `true`.
///
/// Hyperliquid wants the key left out rather than sent as `false`, so there is no value
/// for "off": the field holding it is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AlwaysPlace;

impl Serialize for AlwaysPlace {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(true)
    }
}

/// The `modify` action: `{type, oid, order, a?}`, replacing one resting order.
///
/// `a` (Hyperliquid's `always_place`) is off by default and then left out, so the action
/// signs exactly as it did before the flag existed. See [`Self::always_place`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModifyAction {
    #[serde(rename = "type")]
    kind: ModifyTag,
    oid: u64,
    order: Order,
    #[serde(skip_serializing_if = "Option::is_none")]
    a: Option<AlwaysPlace>,
}

impl ModifyAction {
    /// Replaces the order with exchange id `oid` by `order`.
    ///
    /// # Errors
    ///
    /// [`Error::Price`] if the order's price is not in outcome price form (see
    /// [`Order::limit`]).
    pub fn new(oid: u64, order: Order) -> Result<Self, Error> {
        order.check()?;
        Ok(Self {
            kind: ModifyTag,
            oid,
            order,
            a: None,
        })
    }

    /// Sets Hyperliquid's `always_place` flag: the wire key `a: true`, written last.
    ///
    /// Off by default. Without it Hyperliquid turns a `Gtc` replacement into `Alo`
    /// (post only), so an edit that crosses the book is refused; on mainnet, such an edit
    /// onto the best ask was refused as post only and the original order was cancelled.
    /// With it the replacement is placed as given: an edit onto
    /// the market price fills, and the new order is placed even if cancelling the original
    /// failed (if the original filled just before, the replacement is still placed).
    ///
    /// So with it on, modifying an order that is no longer open (filled, cancelled, or
    /// already replaced: every modify gives a new exchange ID) still places a new order,
    /// which can leave two live orders, and so can a resend after an error or a bare
    /// acknowledgement. Give the replacement a fresh client ID, send one modify per order at
    /// a time, and look the replacement up by that client ID before sending again.
    #[must_use]
    pub fn always_place(mut self) -> Self {
        self.a = Some(AlwaysPlace);
        self
    }

    /// Whether [`Self::always_place`] is set.
    #[must_use]
    pub fn is_always_place(&self) -> bool {
        self.a.is_some()
    }

    /// The exchange id of the order being replaced.
    #[must_use]
    pub fn oid(&self) -> u64 {
        self.oid
    }

    /// The replacement order.
    #[must_use]
    pub fn order(&self) -> &Order {
        &self.order
    }
}
