//! Retail outcome orders, amendments and cancellations.
use std::num::NonZeroU64;

mod conversion;
pub use conversion::{MergeAmount, ShareConversion};
mod builder;
pub use crate::actions::{
    DEFAULT_BUILDER_FEE, MAINNET_OUTCOME_BUILDER, OUTCOME_SUB_BUILDER, OUTCOME_SUB_BUILDER_SHARE,
    TESTNET_OUTCOME_BUILDER,
};
pub use builder::BuilderFee;
mod sizing;
use bigdecimal::BigDecimal;
pub use sizing::{NotionalCheck, OrderSizing};

use alloy_primitives::{Address, B128, B256};
use outcome_hip::signing::{Context, Signature};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{ExchangeClient, ExchangeError, read::Side};

/// Side of the trade in the selected outcome token.
#[derive(Clone, Copy, Debug)]
pub enum Direction {
    /// Buy shares.
    Buy,
    /// Sell shares.
    Sell,
}

/// Identifies an order across submission, cancellation and status queries.
#[derive(Clone, Copy, Debug)]
pub struct OrderId {
    asset: u32,
    cloid: B128,
}

impl OrderId {
    /// Combine the outcome and its binary side with a unique, caller-persisted ID.
    /// # Errors
    /// Returns an error if the outcome exceeds the exchange asset index range.
    pub fn new(outcome: u64, side: Side, cloid: B128) -> Result<Self, ExchangeError> {
        let asset = outcome_asset(outcome, side)?;
        Ok(Self { asset, cloid })
    }
}

fn outcome_asset(outcome: u64, side: Side) -> Result<u32, ExchangeError> {
    let offset = 100_000_000 + u32::from(matches!(side, Side::Second));
    u32::try_from(outcome)
        .ok()
        .and_then(|n| n.checked_mul(10))
        .and_then(|n| n.checked_add(offset))
        .ok_or(ExchangeError::InvalidOrder("asset index overflow"))
}

/// Target an exchange order ID on a specific outcome side in a batch cancel.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct CancelTarget {
    #[serde(rename = "a")]
    asset: u32,
    #[serde(rename = "o")]
    oid: u64,
}

impl CancelTarget {
    /// Build a cancellation for an order on this outcome side.
    /// # Errors
    /// Returns an error if the outcome exceeds the exchange asset index range.
    pub fn new(outcome: u64, side: Side, oid: u64) -> Result<Self, ExchangeError> {
        Ok(Self {
            asset: outcome_asset(outcome, side)?,
            oid,
        })
    }
}

/// One result per input, in submission order. A per-entry error leaves other results intact.
pub type BatchResults<T> = Vec<Result<T, ExchangeError>>;

/// How the exchange handles the unexecuted quantity of a limit order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub enum TimeInForce {
    /// Execute at the limit or better and leave any remaining shares on the book.
    #[default]
    #[serde(rename = "Gtc")]
    GoodTilCanceled,
    /// Execute immediately at the limit or better and cancel any remainder.
    #[serde(rename = "Ioc")]
    ImmediateOrCancel,
    /// Rest on the book. Reject the order if it would immediately take liquidity.
    #[serde(rename = "Alo")]
    PostOnly,
}

/// An outcome limit order with a fixed maximum buy or minimum sell price.
pub struct LimitOrder {
    id: OrderId,
    direction: Direction,
    price: String,
    shares: BigDecimal,
    time_in_force: TimeInForce,
    builder: Option<BuilderFee>,
}

impl LimitOrder {
    /// Build a limit order from an exact decimal probability strictly between 0 and 1.
    /// # Errors
    /// Rejects prices that require rounding to fit five fractional places.
    ///
    /// # Examples
    ///
    /// Build a buy order for ten shares of the first outcome side at 0.51 per share.
    /// For live orders, generate and persist a fresh client order ID before signing.
    ///
    /// ```
    /// use outcome_hip4::{read::Side, trading::{Direction, LimitOrder, OrderId}};
    ///
    /// let cloid = "0x00000000000000000000000000000001".parse()?;
    /// let id = OrderId::new(42, Side::First, cloid)?;
    /// let shares = 10_u64.try_into()?;
    /// let order = LimitOrder::new(id, Direction::Buy, "0.51000", shares)?;
    /// assert_eq!(order.price(), "0.51");
    /// assert!(LimitOrder::new(id, Direction::Buy, "0.510001", shares).is_err());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn new(
        id: OrderId,
        direction: Direction,
        price: &str,
        shares: NonZeroU64,
    ) -> Result<Self, ExchangeError> {
        let fraction = price.strip_prefix("0.").unwrap_or("").trim_end_matches('0');
        if fraction.is_empty()
            || fraction.len() > 5
            || !fraction.bytes().all(|c| c.is_ascii_digit())
        {
            return Err(ExchangeError::InvalidOrder(
                "expected a price between 0 and 1 with up to five decimal places",
            ));
        }
        Ok(Self {
            id,
            direction,
            price: format!("0.{fraction}"),
            shares: shares.get().into(),
            time_in_force: TimeInForce::default(),
            builder: None,
        })
    }

    /// Buy available shares immediately, paying at most `max_price` per share before fees.
    /// Any quantity that cannot execute at this price or better expires.
    /// Submit with [`ExchangeClient::place_limit`] or [`ExchangeClient::place_limits`].
    /// # Errors
    /// Uses the exact price validation of [`Self::new`]. Never rounds the cap.
    pub fn protected_buy(
        id: OrderId,
        max_price: &str,
        shares: NonZeroU64,
    ) -> Result<Self, ExchangeError> {
        Ok(Self::new(id, Direction::Buy, max_price, shares)?
            .with_time_in_force(TimeInForce::ImmediateOrCancel))
    }

    /// Sell available shares immediately, receiving at least `min_price` per share before fees.
    /// Any quantity that cannot execute at this price or better expires.
    /// Submit with [`ExchangeClient::place_limit`] or [`ExchangeClient::place_limits`].
    /// # Errors
    /// Uses the exact price validation of [`Self::new`]. Never rounds the floor.
    pub fn protected_sell(
        id: OrderId,
        min_price: &str,
        shares: NonZeroU64,
    ) -> Result<Self, ExchangeError> {
        Ok(Self::new(id, Direction::Sell, min_price, shares)?
            .with_time_in_force(TimeInForce::ImmediateOrCancel))
    }

    /// Override the client builder for placement of this order.
    #[must_use]
    pub fn with_builder_fee(mut self, builder: BuilderFee) -> Self {
        self.builder = Some(builder);
        self
    }

    /// Exact decimal price that will be signed and sent to the exchange.
    #[must_use]
    pub fn price(&self) -> &str {
        &self.price
    }

    /// Set the time in force. New orders default to good-til-canceled.
    #[must_use]
    pub const fn with_time_in_force(mut self, time_in_force: TimeInForce) -> Self {
        self.time_in_force = time_in_force;
        self
    }

    fn wire(&self) -> Value {
        order_wire(
            self.id,
            self.direction,
            &self.price,
            &self.shares,
            self.time_in_force,
        )
    }

    fn receipt(
        &self,
        reply: &Value,
        kind: &str,
        nonce: u64,
    ) -> Result<OrderReceipt, ExchangeError> {
        entry_receipt(&self.shares, status(reply, kind, nonce)?, nonce)
    }
}

fn order_wire(
    id: OrderId,
    direction: Direction,
    price: &str,
    shares: &BigDecimal,
    tif: impl Serialize,
) -> Value {
    // Field order is part of the MessagePack signing preimage.
    json!({
        "a": id.asset, "b": matches!(direction, Direction::Buy),
        "p": price, "s": shares.to_plain_string(), "r": false,
        "t": {"limit": {"tif": tif}}, "c": format!("{:#x}", id.cloid)
    })
}

fn entry_receipt(
    shares: &BigDecimal,
    entry: Value,
    nonce: u64,
) -> Result<OrderReceipt, ExchangeError> {
    let unknown = |reason| ExchangeError::Unconfirmed { nonce, reason };
    let receipt =
        serde_json::from_value(check_entry(entry)?).map_err(|e| unknown(e.to_string()))?;
    match receipt {
        WireReceipt::Resting { oid } => Ok(OrderReceipt::Resting { oid }),
        WireReceipt::Filled {
            oid,
            total_sz,
            avg_px,
        } => match fully_executed(&total_sz, shares) {
            Some(true) => Ok(OrderReceipt::Filled {
                oid,
                total_sz,
                avg_px,
            }),
            Some(false) => Ok(OrderReceipt::PartiallyFilled {
                oid,
                total_sz,
                avg_px,
            }),
            None => Err(unknown(format!(
                "invalid executed size {total_sz:?} for {shares} requested shares"
            ))),
        },
    }
}

/// Placement acknowledgement. A partial execution needs a separate status lookup
/// to learn whether the unexecuted quantity is still open.
#[derive(Debug)]
pub enum OrderReceipt {
    /// The exchange acknowledged a resting order.
    Resting {
        /// Exchange order ID.
        oid: u64,
    },
    /// The entire requested size executed at placement.
    Filled {
        /// Exchange order ID.
        oid: u64,
        /// Executed size.
        total_sz: String,
        /// Average execution price.
        avg_px: String,
    },
    /// Some of the requested size executed at placement.
    PartiallyFilled {
        /// Exchange order ID.
        oid: u64,
        /// Executed size.
        total_sz: String,
        /// Average execution price.
        avg_px: String,
    },
}

// Hyperliquid uses the same "filled" tag for partial and complete executions.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum WireReceipt {
    Resting {
        oid: u64,
    },
    #[serde(rename_all = "camelCase")]
    Filled {
        oid: u64,
        total_sz: String,
        avg_px: String,
    },
}

fn fully_executed(size: &str, requested: &BigDecimal) -> Option<bool> {
    let filled = sizing::decimal(size).ok()?;
    if filled == 0 || &filled > requested {
        return None;
    }
    Some(&filled == requested)
}

fn status(reply: &Value, kind: &str, nonce: u64) -> Result<Value, ExchangeError> {
    if reply["type"] == kind
        && let Some([one]) = reply
            .pointer("/data/statuses")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
    {
        return Ok(one.clone());
    }
    Err(ExchangeError::Unconfirmed {
        nonce,
        reason: format!("unexpected {kind} acknowledgement"),
    })
}

fn check_entry(entry: Value) -> Result<Value, ExchangeError> {
    if let Some(error) = entry.get("error").and_then(Value::as_str) {
        return Err(ExchangeError::Rejected(error.to_owned()));
    }
    Ok(entry)
}

fn batch_entries(
    reply: Option<Value>,
    kind: &str,
    count: usize,
    nonce: u64,
) -> Result<Vec<Value>, ExchangeError> {
    if let Some(mut reply) = reply
        && reply["type"] == kind
        && let Some(entries) = reply
            .pointer_mut("/data/statuses")
            .and_then(Value::as_array_mut)
        && entries.len() == count
    {
        return Ok(std::mem::take(entries));
    }
    Err(ExchangeError::Unconfirmed {
        nonce,
        reason: format!("expected {count} {kind} statuses"),
    })
}

/// A validated placement for a mixed batch. Use [`BatchOrder::from`] for limit orders.
pub struct BatchOrder {
    wire: Value,
    id: OrderId,
    shares: BigDecimal,
    builder: Option<BuilderFee>,
}

impl From<&LimitOrder> for BatchOrder {
    fn from(order: &LimitOrder) -> Self {
        Self {
            wire: order.wire(),
            id: order.id,
            shares: order.shares.clone(),
            builder: order.builder.clone(),
        }
    }
}

impl BatchOrder {
    /// Create a native market placement using the exchange's side-specific wire price.
    /// # Errors
    /// Requires a positive plain decimal share amount.
    pub fn market(id: OrderId, direction: Direction, shares: &str) -> Result<Self, ExchangeError> {
        let shares = sizing::decimal(shares)?.normalized();
        if shares == 0 {
            return Err(ExchangeError::InvalidOrder("expected positive shares"));
        }
        Ok(Self::native_market(id, direction, shares))
    }

    fn native_market(id: OrderId, direction: Direction, shares: BigDecimal) -> Self {
        let price = match direction {
            Direction::Buy => "0.99999",
            Direction::Sell => "0.00001",
        };
        Self {
            wire: order_wire(id, direction, price, &shares, "FrontendMarket"),
            id,
            shares,
            builder: None,
        }
    }

    /// Override the client builder for this placement.
    #[must_use]
    pub fn with_builder_fee(mut self, builder: BuilderFee) -> Self {
        self.builder = Some(builder);
        self
    }
}

/// Options for [`ExchangeClient::modify_order_with`] and [`ExchangeClient::modify_orders_with`].
///
/// The default is what [`ExchangeClient::modify_order`] and [`ExchangeClient::modify_orders`]
/// send: every flag off, and the request signs exactly as it did before the flags existed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModifyOptions {
    /// Hyperliquid's `always_place`, the wire key `a: true` written last in the action; off
    /// by default, and then left out of the action.
    ///
    /// Without it Hyperliquid turns a good-til-cancelled replacement into post only, so an
    /// edit that crosses the book is refused; on mainnet, such an edit onto the best ask
    /// was refused as post only and the original order was cancelled. With it the replacement is placed as given: an edit onto the market price
    /// fills, and the new order is placed even if cancelling the original failed (if the
    /// original filled just before, the replacement is still placed).
    ///
    /// So with it on, a modify of an order that is no longer open (filled, cancelled, or
    /// already replaced by an earlier modify; every modify gives the order a new exchange
    /// ID) still places a new order, which can leave two live orders. A second edit sent before the new ID is fetched, a
    /// double tap, or a resend after an error, `Unconfirmed` or `Ok(None)` all do this. Send
    /// one modify per order at a time, give every replacement a fresh client ID, and after
    /// anything but a confirmed result look up the replacement by that client ID
    /// ([`InfoClient::order_status`](crate::read::InfoClient::order_status)), and check open orders and fills, before sending again.
    pub always_place: bool,
}

impl ModifyOptions {
    /// Sets [`Self::always_place`].
    #[must_use]
    pub fn with_always_place(mut self, always_place: bool) -> Self {
        self.always_place = always_place;
        self
    }
}

impl ExchangeClient {
    /// Sign and place one limit order. Reconcile unconfirmed writes using the original ID.
    /// # Errors
    /// Returns signature, rejection and unconfirmed submission errors.
    ///
    /// # Examples
    ///
    /// With the `local-signer` feature, submit a prepared order using an approved testnet
    /// agent. Share one nonce counter across submissions made by the same signer.
    ///
    /// ```no_run
    /// # #[cfg(feature = "local-signer")]
    /// fn submit_testnet_order(
    ///     order: &outcome_hip4::trading::LimitOrder,
    ///     signer: &outcome_hip4::signing::LocalSigner,
    ///     nonces: &outcome_hip4::signing::NonceCounter,
    /// ) -> Result<outcome_hip4::trading::OrderReceipt, outcome_hip4::ExchangeError> {
    ///     use outcome_hip4::{ExchangeClient, signing::{Chain, Context}};
    ///
    ///     let client = ExchangeClient::new(Chain::Testnet)?;
    ///     client.place_limit(order, Context::new(nonces.next()), signer.address(), signer.callback())
    /// }
    /// # fn main() {}
    /// ```
    pub fn place_limit(
        &self,
        order: &LimitOrder,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<OrderReceipt, ExchangeError> {
        self.place_one(
            &builder::placement(
                vec![order.wire()],
                order.builder.as_ref().or(self.builder.as_ref()),
            ),
            &order.shares,
            context,
            signer,
            sign,
        )
    }

    /// Submit a native outcome market order with the exchange's `FrontendMarket` time in force.
    /// The wire price is 0.99999 for buys and 0.00001 for sells. For a caller-selected
    /// bound, use [`LimitOrder::protected_buy`] or [`LimitOrder::protected_sell`].
    /// # Errors
    /// Returns signature, rejection and unconfirmed submission errors. Reconcile
    /// an uncertain response by the original client order ID before retrying.
    pub fn place_market(
        &self,
        id: OrderId,
        direction: Direction,
        shares: NonZeroU64,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<OrderReceipt, ExchangeError> {
        self.market_order(
            BatchOrder::native_market(id, direction, shares.get().into()),
            context,
            signer,
            sign,
        )
    }

    /// Submit a native outcome market order for a positive plain decimal share amount.
    /// The exchange enforces asset-specific size precision and minimums.
    /// # Errors
    /// Invalid sizes fail before signing. Submission errors match [`Self::place_market`].
    pub fn place_market_decimal(
        &self,
        id: OrderId,
        direction: Direction,
        shares: &str,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<OrderReceipt, ExchangeError> {
        self.market_order(
            BatchOrder::market(id, direction, shares)?,
            context,
            signer,
            sign,
        )
    }

    fn market_order(
        &self,
        order: BatchOrder,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<OrderReceipt, ExchangeError> {
        self.place_one(
            &builder::placement(vec![order.wire], self.builder.as_ref()),
            &order.shares,
            context,
            signer,
            sign,
        )
    }

    fn place_one(
        &self,
        action: &Value,
        shares: &BigDecimal,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<OrderReceipt, ExchangeError> {
        self.send_then("order", action, context, signer, sign, |reply| {
            let reply = crate::exchange::typed_reply(reply, context.nonce)?;
            entry_receipt(
                shares,
                status(&reply, "order", context.nonce)?,
                context.nonce,
            )
        })
    }

    /// Place multiple limit orders with one signature. Empty input performs no write.
    /// Persist distinct client IDs for reconciliation before submitting.
    /// # Errors
    /// Request-level failures are returned separately from index-matched per-order outcomes.
    pub fn place_limits(
        &self,
        orders: &[LimitOrder],
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<BatchResults<OrderReceipt>, ExchangeError> {
        self.place_batch(
            orders.iter().map(BatchOrder::from).collect(),
            context,
            signer,
            sign,
        )
    }

    fn place_batch(
        &self,
        mut orders: Vec<BatchOrder>,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<BatchResults<OrderReceipt>, ExchangeError> {
        if orders.is_empty() {
            return Ok(Vec::new());
        }
        let mut ids = std::collections::HashSet::with_capacity(orders.len());
        if !orders.iter().all(|order| ids.insert(order.id.cloid)) {
            return Err(ExchangeError::InvalidOrder(
                "duplicate client order ID in batch",
            ));
        }
        let builder = orders[0].builder.clone().or_else(|| self.builder.clone());
        if orders
            .iter()
            .any(|o| o.builder.as_ref().or(self.builder.as_ref()) != builder.as_ref())
        {
            return Err(ExchangeError::InvalidOrder(
                "batch orders must share one builder, rate and split configuration",
            ));
        }
        let wires: Vec<_> = orders
            .iter_mut()
            .map(|o| std::mem::take(&mut o.wire))
            .collect();
        self.send_then(
            "order",
            &builder::placement(wires, builder.as_ref()),
            context,
            signer,
            sign,
            |reply| {
                let entries = batch_entries(reply, "order", orders.len(), context.nonce)?;
                Ok(orders
                    .iter()
                    .zip(entries)
                    .map(|(order, entry)| entry_receipt(&order.shares, entry, context.nonce))
                    .collect())
            },
        )
    }

    /// Submit the valid entries from a batch of locally prepared limit orders.
    /// Local errors and exchange receipts retain their input positions. If all
    /// entries failed validation the signer is never called.
    /// # Errors
    /// Invalid builder configurations, duplicate valid client IDs and request-level failures fail the submission.
    pub fn place_checked_limits(
        &self,
        orders: impl IntoIterator<Item = Result<LimitOrder, ExchangeError>>,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<BatchResults<OrderReceipt>, ExchangeError> {
        self.place_orders(
            orders.into_iter().map(|r| r.map(|o| BatchOrder::from(&o))),
            context,
            signer,
            sign,
        )
    }

    /// Submit validated limit and native market orders in one signed action.
    /// Local input errors and exchange receipts occupy their original positions.
    /// # Errors
    /// Invalid or conflicting builder configurations, duplicate client IDs and
    /// request-level failures abort the batch. Empty or entirely invalid input skips signing.
    pub fn place_orders(
        &self,
        orders: impl IntoIterator<Item = Result<BatchOrder, ExchangeError>>,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<BatchResults<OrderReceipt>, ExchangeError> {
        let mut valid = Vec::new();
        let mut positions = Vec::new();
        let mut results = Vec::new();
        for (index, order) in orders.into_iter().enumerate() {
            match order {
                Ok(order) => {
                    positions.push(index);
                    valid.push(order);
                }
                Err(error @ ExchangeError::InvalidBuilder(_)) => return Err(error),
                Err(error) => results.push((index, Err(error))),
            }
        }
        let receipts = self.place_batch(valid, context, signer, sign)?;
        results.extend(positions.into_iter().zip(receipts));
        results.sort_unstable_by_key(|(index, _)| *index);
        Ok(results.into_iter().map(|(_, result)| result).collect())
    }

    /// Cancel one or more exchange order IDs with one signature.
    /// # Errors
    /// Rejects empty input. Each item reports success, rejection, or an unconfirmed result.
    pub fn cancel_orders(
        &self,
        targets: &[CancelTarget],
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<BatchResults<()>, ExchangeError> {
        if targets.is_empty() {
            return Err(ExchangeError::InvalidOrder("empty cancel batch"));
        }
        self.send_then(
            "cancel",
            &json!({"type":"cancel","cancels":targets}),
            context,
            signer,
            sign,
            |reply| {
                let entries = batch_entries(reply, "cancel", targets.len(), context.nonce)?;
                Ok(entries
                    .into_iter()
                    .map(|entry| {
                        if check_entry(entry)? == "success" {
                            Ok(())
                        } else {
                            Err(ExchangeError::Unconfirmed {
                                nonce: context.nonce,
                                reason: "unexpected cancel status".into(),
                            })
                        }
                    })
                    .collect())
            },
        )
    }

    /// Schedule cancellation of all open orders at a Unix timestamp in milliseconds.
    /// A later call replaces the deadline; passing `None` clears the schedule.
    /// Allow at least five seconds beyond exchange time when setting the deadline.
    /// # Errors
    /// Returns signing, rejection, or unconfirmed submission errors. An unconfirmed
    /// refresh may leave the previous deadline in effect. The client never retries.
    pub fn schedule_cancel(
        &self,
        deadline_ms: Option<u64>,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<(), ExchangeError> {
        let mut action = json!({"type": "scheduleCancel"});
        if let Some(time) = deadline_ms {
            action["time"] = json!(time);
        }
        self.send_then("scheduleCancel", &action, context, signer, sign, |reply| {
            let reply = crate::exchange::typed_reply(reply, context.nonce)?;
            if reply["type"] == "default" && reply.get("data").is_none() {
                return Ok(());
            }
            Err(ExchangeError::Unconfirmed {
                nonce: context.nonce,
                reason: "unexpected scheduleCancel acknowledgement".into(),
            })
        })
    }

    /// Amend an existing exchange order ID in one signed request. Supply the complete
    /// replacement terms and persist the replacement client ID before submitting. The
    /// replacement needs a client ID never used before on the account, not the original's:
    /// it is how the two are told apart afterwards.
    /// Hyperliquid answers a successful modify, one that fills included, with a bare
    /// acknowledgement, so the normal result is `Ok(None)`; a receipt is parsed only if a
    /// reply carries one. Every modify gives the order a new exchange ID: look the
    /// replacement up by its client ID ([`InfoClient::order_status`](crate::read::InfoClient::order_status)) for that ID and its state, and use it for
    /// the next modify or cancel.
    /// Sends the default [`ModifyOptions`]; see [`Self::modify_order_with`].
    /// # Errors
    /// Returns signer, rejection and unconfirmed submission errors. Never retries. A
    /// [`ExchangeError::Rejected`] modify can still have cancelled the original (observed on
    /// mainnet for a crossing edit refused as post only); check the original and the
    /// replacement before acting.
    pub fn modify_order(
        &self,
        oid: u64,
        replacement: &LimitOrder,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<Option<OrderReceipt>, ExchangeError> {
        self.modify_order_with(
            oid,
            replacement,
            ModifyOptions::default(),
            context,
            signer,
            sign,
        )
    }

    /// [`Self::modify_order`] with [`ModifyOptions`], such as
    /// [`ModifyOptions::always_place`].
    /// Hyperliquid answers a successful modify, one that fills included, with a bare
    /// acknowledgement, so this normally returns `Ok(None)`: look the replacement up by its
    /// client ID to learn whether it rests or filled.
    /// With [`ModifyOptions::always_place`], never resend after an error, `Unconfirmed` or
    /// `Ok(None)` before that lookup, and never modify an exchange ID an earlier modify
    /// already replaced: either can leave two live orders.
    /// # Errors
    /// Returns signer, rejection and unconfirmed submission errors. Never retries. A
    /// [`ExchangeError::Rejected`] modify can still have cancelled the original and, with
    /// `always_place`, placed the replacement; check both before acting.
    pub fn modify_order_with(
        &self,
        oid: u64,
        replacement: &LimitOrder,
        options: ModifyOptions,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<Option<OrderReceipt>, ExchangeError> {
        if replacement.builder.is_some() {
            return Err(ExchangeError::InvalidOrder(
                "builder fees apply only to placement",
            ));
        }
        // Key order is wire order (`serde_json/preserve_order`): `a` goes last.
        let mut action = json!({"type":"modify","oid":oid,"order":replacement.wire()});
        if options.always_place {
            action["a"] = json!(true);
        }
        self.send_then("modify", &action, context, signer, sign, |reply| {
            let Some(reply) = crate::exchange::checked_reply(reply)? else {
                return Ok(None);
            };
            match reply["type"].as_str() {
                Some("default") if reply.get("data").is_none() => Ok(None),
                Some(kind @ ("order" | "modify")) => {
                    replacement.receipt(&reply, kind, context.nonce).map(Some)
                }
                _ => Err(ExchangeError::Unconfirmed {
                    nonce: context.nonce,
                    reason: "unexpected modify acknowledgement".into(),
                }),
            }
        })
    }

    /// Amend multiple resting orders in one signed request. Each pair contains the
    /// original exchange order ID and the complete replacement with its fresh client ID.
    /// Returned entry results follow input order. A bare acknowledgement, Hyperliquid's
    /// usual reply even when entries fill, returns `Ok(None)`: look up each replacement
    /// client ID (each gets a new exchange ID) and inspect the originals.
    /// Empty input performs no write. Sends the default [`ModifyOptions`]; see
    /// [`Self::modify_orders_with`].
    /// # Errors
    /// Rejects duplicate originals or replacement client IDs before signing.
    /// Request-level failures and mismatched status counts are outer errors.
    pub fn modify_orders(
        &self,
        amendments: &[(u64, LimitOrder)],
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<Option<BatchResults<OrderReceipt>>, ExchangeError> {
        self.modify_orders_with(amendments, ModifyOptions::default(), context, signer, sign)
    }

    /// [`Self::modify_orders`] with [`ModifyOptions`], applied to the whole batch: with
    /// [`ModifyOptions::always_place`] the action carries one `a: true`, after `modifies`.
    /// The flag cannot be set per entry; split the batch to mix. The same cautions as
    /// [`Self::modify_order_with`] apply to each entry: with the flag, a stale exchange ID in
    /// the batch places an extra order while the others succeed.
    /// # Errors
    /// Rejects duplicate originals or replacement client IDs before signing.
    /// Request-level failures and mismatched status counts are outer errors. A rejected
    /// entry or request can still have cancelled originals; look them up before acting.
    pub fn modify_orders_with(
        &self,
        amendments: &[(u64, LimitOrder)],
        options: ModifyOptions,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<Option<BatchResults<OrderReceipt>>, ExchangeError> {
        if amendments.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let mut originals = std::collections::HashSet::with_capacity(amendments.len());
        let mut replacements = std::collections::HashSet::with_capacity(amendments.len());
        let mut modifies = Vec::with_capacity(amendments.len());
        for (oid, order) in amendments {
            if order.builder.is_some() {
                return Err(ExchangeError::InvalidOrder(
                    "builder fees apply only to placement",
                ));
            }
            if !originals.insert(*oid) {
                return Err(ExchangeError::InvalidOrder(
                    "duplicate original exchange order ID in batch",
                ));
            }
            if !replacements.insert(order.id.cloid) {
                return Err(ExchangeError::InvalidOrder(
                    "duplicate replacement client order ID in batch",
                ));
            }
            modifies.push(json!({"oid":oid,"order":order.wire()}));
        }
        let mut action = json!({"type":"batchModify","modifies":modifies});
        if options.always_place {
            action["a"] = json!(true);
        }
        self.send_then("batchModify", &action, context, signer, sign, |reply| {
            let Some(reply) = reply else {
                return Ok(None);
            };
            let kind = match reply["type"].as_str() {
                Some("default") if reply.get("data").is_none() => return Ok(None),
                Some("order") => "order",
                Some("batchModify") => "batchModify",
                _ => {
                    return Err(ExchangeError::Unconfirmed {
                        nonce: context.nonce,
                        reason: "unexpected batchModify acknowledgement".into(),
                    });
                }
            };
            let entries = batch_entries(Some(reply), kind, amendments.len(), context.nonce)?;
            Ok(Some(
                amendments
                    .iter()
                    .zip(entries)
                    .map(|((_, order), entry)| entry_receipt(&order.shares, entry, context.nonce))
                    .collect(),
            ))
        })
    }

    /// Cancel one outcome order by its original client ID.
    /// # Errors
    /// Returns signature, rejection and unconfirmed submission errors.
    pub fn cancel_order(
        &self,
        id: OrderId,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<(), ExchangeError> {
        let action = json!({"type":"cancelByCloid","cancels":[{"asset":id.asset,"cloid":format!("{:#x}",id.cloid)}]});
        self.send_then("cancelByCloid", &action, context, signer, sign, |reply| {
            let reply = crate::exchange::typed_reply(reply, context.nonce)?;
            if status(&reply, "cancel", context.nonce)? == "success" {
                return Ok(());
            }
            Err(ExchangeError::Unconfirmed {
                nonce: context.nonce,
                reason: "unexpected cancel status".into(),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compares_executed_size_without_rounding() {
        let requested = &BigDecimal::from(u64::MAX);
        assert_eq!(
            fully_executed("18446744073709551615.000", requested),
            Some(true)
        );
        assert_eq!(
            fully_executed("18446744073709551614.999", requested),
            Some(false)
        );
        assert_eq!(fully_executed("0.001", requested), Some(false));
        for size in [
            "0.0",
            "-1",
            "1e1",
            "1.",
            "1..0",
            "18446744073709551615.001",
            "18446744073709551616",
        ] {
            assert_eq!(fully_executed(size, requested), None);
        }
    }
}
