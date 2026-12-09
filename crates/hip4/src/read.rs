//! Public market and account snapshots. Requests require no wallet signature.
//! Amounts remain decimal strings; consumers choose their exact arithmetic policy.

mod market;
pub use crate::market_data::*;
mod portfolio;
pub use portfolio::{Activity, LedgerUpdate, Position, PositionCache};
mod account;
#[cfg(feature = "async")]
mod nonblocking;
mod request;
pub use account::{Balance, Fill, OpenOrder, OrderStatus};
#[cfg(feature = "async")]
pub use nonblocking::AsyncInfoClient;
pub use outcome_hip::info::{Call, CallResult, Endpoint, Error, Observer};
#[doc(hidden)]
pub mod internal {
    pub use outcome_hip::info::{Hook, body::*};
}
#[cfg(feature = "rewards")]
pub use crate::rewards::*;
pub use request::{
    AbstractionMode, AllMidsRequest, AllPerpMetasRequest, BookRequest, DeployerLimits,
    DeployerLimitsRequest, ExchangeStatus, ExchangeStatusRequest, OutcomeContext,
    OutcomeContextsRequest, OutcomeMetaRequest, PerpAsset, PerpDex, PerpDexsRequest, PerpMeta,
    RateBudget, Request, SettledOutcomeRequest, SpotMetaRequest, TemplatesRequest, TradesRequest,
    UnknownMode, UserAbstractionRequest, UserRateLimitRequest, UserRole, UserRoleRequest,
    live_perps,
};

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use crate::{OutcomeMeta, Template};
use alloy_primitives::Address;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
/// Authoritative settlement specification and first-side payout fraction.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettledOutcome {
    /// Final outcome specification.
    pub spec: crate::Outcome,
    /// Decimal first-side payout fraction; no rounding is performed. The exchange echoes a
    /// submitted `"1"` as `"1.0"`, so compare by value, for example through
    /// `deployer::settle_fraction`, never as text.
    pub settle_fraction: String,
    /// Protocol settlement detail, possibly a template marker. Empty when the
    /// response omits it, as a Hydromancer-rendered `settledOutcome` can.
    #[serde(default)]
    pub details: String,
    /// Parent question, when this is a named or fallback outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<SettlementQuestion>,
}

/// Parent identity as reported by `settledOutcome`; active and settled indexes differ.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuestionReference {
    /// Index in the active question registry.
    Active(u64),
    /// Archived settled-question index.
    Settled(u64),
}

/// Authoritative parent contract retained alongside its outcome's settlement.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettlementQuestion {
    /// Registry namespace and index.
    pub question: QuestionReference,
    /// Published parent name.
    pub name: String,
    /// Published parent contract definition.
    pub description: String,
}

/// HIP-4 market and account info client.
#[derive(Debug, Clone)]
pub struct InfoClient(outcome_hip::info::InfoClient);

impl std::ops::Deref for InfoClient {
    type Target = outcome_hip::info::InfoClient;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl InfoClient {
    /// Create a client for an `/info` URL. Only read request variants are exposed.
    /// # Errors
    /// Returns a transport error if TLS/client setup fails.
    pub fn new(endpoint: impl Into<String>) -> Result<Self, Error> {
        Ok(Self(outcome_hip::info::InfoClient::new(endpoint)?))
    }

    /// Set a hard response-body limit. Defaults to 8 MiB; oversized reads fail.
    #[must_use]
    pub fn with_response_limit(self, max_bytes: u64) -> Self {
        Self(self.0.with_response_limit(max_bytes))
    }

    /// Replace the default 15-second timeout. It bounds connecting and the headers, and
    /// reading stops once it has passed, so a call takes at most twice this long.
    /// # Errors
    /// Returns a transport error if the client cannot be rebuilt.
    pub fn with_timeout(self, timeout: Duration) -> Result<Self, Error> {
        Ok(Self(self.0.with_timeout(timeout)?))
    }

    /// Report every call to `observer`, for metrics or tracing.
    #[must_use]
    pub fn with_observer(self, observer: Arc<dyn Observer>) -> Self {
        Self(self.0.with_observer(observer))
    }

    /// Execute a typed info read.
    /// # Errors
    /// Returns transport and request decoding errors.
    pub fn request<R: Request>(&self, request: &R) -> Result<R::Output, Error> {
        self.0.read(&request.payload(), |v| request.decode(v))
    }
    fn post<T: DeserializeOwned>(&self, payload: &serde_json::Value) -> Result<T, Error> {
        self.0.read(payload, |v| Ok(serde_json::from_value(v)?))
    }
    /// Fetch event metadata and the template registry once for local discovery.
    /// # Errors
    /// Returns transport or decoding errors from either read.
    pub fn event_catalog(&self) -> Result<crate::events::EventCatalog, Error> {
        let meta = self.outcome_meta()?;
        let templates = self.templates()?;
        Ok(crate::events::EventCatalog::from_snapshot(
            &meta, &templates,
        ))
    }

    /// Listed perp names across every dex, from `perpDexs` and `allPerpMetas`.
    /// # Errors
    /// Returns HTTP/JSON errors, or a protocol error if the two reads disagree.
    pub fn live_perps(&self) -> Result<BTreeSet<String>, Error> {
        let dexs = self.request(&PerpDexsRequest)?;
        let metas = self.request(&AllPerpMetasRequest)?;
        live_perps(&dexs, &metas)
    }
}

/// Typed convenience reads, generated identically for the blocking and async clients.
macro_rules! typed_reads {
    ($($(#[$doc:meta])* fn $name:ident($($arg:ident: $ty:ty),*) -> $out:ty = $request:expr;)*) => {
        impl InfoClient {
            $($(#[$doc])* pub fn $name(&self, $($arg: $ty),*) -> Result<$out, Error> {
                self.request(&$request)
            })*
        }

        #[cfg(feature = "async")]
        impl AsyncInfoClient {
            $($(#[$doc])* pub async fn $name(&self, $($arg: $ty),*) -> Result<$out, Error> {
                self.request(&$request).await
            })*
        }
    };
}

typed_reads! {
    /// Retrieve all live protocol outcomes and questions, across venues.
    /// # Errors
    /// Returns HTTP/JSON errors, including missing snapshot arrays.
    fn outcome_meta() -> OutcomeMeta = OutcomeMetaRequest;

    /// Read native token metadata for resolving quote-token identities.
    /// # Errors
    /// Returns bounded HTTP/JSON errors; `tokens` must be present.
    fn spot_meta() -> SpotMeta = SpotMetaRequest;

    /// Retrieve an authoritative settled outcome. Null means unknown or unsettled.
    /// # Errors
    /// Returns transport/JSON errors or an identity mismatch.
    fn settled_outcome(outcome: u64) -> Option<SettledOutcome> = SettledOutcomeRequest { outcome };

    /// Retrieve the current template registry.
    /// # Errors
    /// Returns HTTP/JSON errors.
    fn templates() -> Vec<Template> = TemplatesRequest;

    /// Read a per-side book. Null means no snapshot is available.
    /// # Errors
    /// Returns HTTP/JSON errors or an identity mismatch.
    fn book(coin: &str) -> Option<Book> = BookRequest { coin: coin.into() };

    /// Read the exchange's bounded recent-trade sample.
    /// # Errors
    /// Returns HTTP/JSON errors or an identity mismatch.
    fn trades(coin: &str) -> Vec<Trade> = TradesRequest { coin: coin.into() };

    /// Read a venue's remaining deployer allowance; `None` for an unknown venue.
    /// # Errors
    /// Returns HTTP/JSON errors, including a negative allowance.
    fn deployer_limits(venue: &str) -> Option<DeployerLimits> = DeployerLimitsRequest { venue: venue.into() };

    /// Read the exchange status, including the server clock.
    /// # Errors
    /// Returns HTTP/JSON errors.
    fn exchange_status() -> ExchangeStatus = ExchangeStatusRequest;

    /// Read an address's request budget. `None` when it has no record.
    /// # Errors
    /// Returns HTTP/JSON errors.
    fn user_rate_limit(user: Address) -> Option<RateBudget> = UserRateLimitRequest { user };

    /// Read an account's abstraction mode.
    /// # Errors
    /// Returns HTTP/JSON errors.
    fn user_abstraction(user: Address) -> Option<AbstractionMode> = UserAbstractionRequest { user };

    /// Read what kind of account an address is. Weighs 60 against the rate limit.
    /// # Errors
    /// Returns HTTP/JSON errors, or a protocol error for an unknown role.
    fn user_role(user: Address) -> UserRole = UserRoleRequest { user };

    /// Read market contexts for every outcome side coin; empty when none are live.
    /// # Errors
    /// Returns HTTP/JSON errors, or a protocol error if the contexts array is missing.
    fn outcome_contexts() -> BTreeMap<String, OutcomeContext> = OutcomeContextsRequest;

    /// Read mid prices keyed by coin, as published text.
    /// # Errors
    /// Returns HTTP/JSON errors.
    fn all_mids() -> std::collections::HashMap<String, String> = AllMidsRequest;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coin_names_and_exact_wire_values() {
        assert_eq!(side_coin(123, Side::First), "#1230");
        assert_eq!(side_coin(u64::MAX, Side::Second), "#184467440737095516151");
        let b: Book = serde_json::from_str(
            r##"{"coin":"#1230","time":1,"levels":[[{"px":"0.123456789012345678","sz":"1234567890.1","n":2}],[]]}"##,
        )
        .unwrap();
        assert_eq!(b.levels[0][0].px, "0.123456789012345678");
        assert!(serde_json::from_str::<Book>(r#"{"coin":"x","time":1,"levels":[[]]}"#).is_err());
    }
}
