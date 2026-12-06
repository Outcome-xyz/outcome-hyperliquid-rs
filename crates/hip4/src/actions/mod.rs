//! Hyperliquid HIP-4 trading actions, ready for a signer.
//!
//! This crate builds and checks the actions an agent key signs for a trader, the wire
//! decimals they carry and the price text that goes into them, the two approvals the
//! trader's wallet signs first, and the USDC withdrawal the wallet signs to move funds out. It holds no key, opens no socket and makes no nonce; the
//! hashes it hands on are computed by `outcome_hip::signing`.
//!
//! # Wire form
//!
//! Field declaration order is wire order: the `MessagePack` the exchange hashes follows the
//! order fields are written in, so reordering a field is a breaking wire change. Prices
//! and sizes are decimal strings in canonical form ([`WirePrice`], [`WireSize`]), never
//! floats: the exchange strips trailing zeros before hashing, so `"0.50"` would sign a
//! different action than the one the exchange checks.
//!
//! # Price text
//!
//! [`format_outcome_price`] turns price text into wire form by the rule of hip4 `1.4.0`'s
//! `formatOutcomePrice`: five decimals below 1, five significant digits at 1 or above,
//! rounded half-up, trailing zeros dropped by [`strip_zeros`]. An [`Order`] only takes a
//! price that is already in that form.
//!
//! # Actions
//!
//! [`OrderAction`] (with an optional [`Builder`] and its [`SubBuilder`]s),
//! [`CancelAction`], [`ModifyAction`], [`SetReferrer`] and [`AgentSetAbstraction`]: the
//! actions an agent key signs. Each has a checked constructor, and serializes to the exact
//! JSON the exchange is posted and the exact `MessagePack` it hashes (through
//! `outcome_hip::signing::encode`). An absent optional field is left out of both, never
//! written as `null` or `nil`.
//!
//! # Reading app JSON
//!
//! [`AgentAction::from_json`] reads any of those actions from the JSON the app holds, and
//! refuses anything that is valid JSON but not exactly the wire form (a duplicate key, an
//! explicit `null`, an empty `s`, a float or string asset id, a checksummed address,
//! `"0.50"`, an unknown type or field, trailing data, a struct written as an array, a
//! string escape the wire would not write) with a named error. It never normalises: what
//! it returns writes back as the same JSON value it read, so the core signs what the app
//! holds.
//!
//! # Approvals
//!
//! [`ApproveAgent`] and [`ApproveBuilderFee`] are the two actions the account's own wallet
//! signs, once, before an agent key can trade with a builder: each writes the JSON the
//! exchange is posted and gives the EIP-712 digest the wallet signs (through
//! `outcome_hip::signing::user_signed_digest`, with `signatureChainId` `0xa4b1` on mainnet
//! and `0x66eee` on testnet). They are not agent actions, so `from_json` does not read them.
//!
//! # Transfers
//!
//! [`SendToEvmWithData`] is the USDC withdrawal the account's own wallet signs: `HyperCore`
//! spot USDC to an EVM chain through Circle CCTP, built as `@outcome.xyz/hip4` `1.4.0`'s
//! `wallet.sendUsdcToEvm` builds it for the Outcome web app. Like the approvals it writes
//! the JSON the exchange is posted and gives the EIP-712 digest the wallet signs, and
//! `from_json` does not read it: an agent key cannot move funds.

/// A literal string on the wire, such as an action's `type`: serializes as the literal
/// and reads back only from that literal, so a stored action cannot be relabelled.
macro_rules! wire_tag {
    ($(#[$doc:meta])* $tag:ident, $literal:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) struct $tag;

        impl serde::Serialize for $tag {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str($literal)
            }
        }

        impl<'de> serde::Deserialize<'de> for $tag {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let raw = String::deserialize(deserializer)?;
                if raw == $literal {
                    Ok(Self)
                } else {
                    Err(serde::de::Error::invalid_value(
                        serde::de::Unexpected::Str(&raw),
                        &$literal,
                    ))
                }
            }
        }
    };
}

mod account;
mod approval;
mod builder;
mod cancel;
mod decimal;
mod error;
mod order;
mod parse;
mod price;
mod transfer;

pub use account::{Abstraction, AgentSetAbstraction, SetReferrer};
pub use approval::{ApproveAgent, ApproveBuilderFee};
pub use builder::{
    Builder, DEFAULT_BUILDER_FEE, MAINNET_OUTCOME_BUILDER, MAX_SUB_BUILDERS, OUTCOME_SUB_BUILDER,
    OUTCOME_SUB_BUILDER_SHARE, SUB_BUILDER_SHARE_TOTAL, SubBuilder, TESTNET_OUTCOME_BUILDER,
    outcome_builder_address,
};
pub use cancel::{Cancel, CancelAction, ModifyAction};
pub use decimal::{WirePrice, WireSize};
pub use error::{Error, MAX_ECHO_CHARS, echo};
pub use order::{AssetId, Cloid, Order, OrderAction, OrderType, Tif, asset_id};
pub use parse::AgentAction;
pub use price::{format_outcome_price, strip_zeros};
pub use transfer::{
    DEFAULT_CCTP_GAS_LIMIT, SendToEvmWithData, USDC_TOKEN_MAINNET, USDC_TOKEN_TESTNET, usdc_token,
};

/// Pins that the public enums may grow without a breaking release: a match outside this
/// crate needs a wildcard arm. Each block below must fail to compile.
///
/// The control block matches each with a wildcard and compiles:
///
/// ```
/// use outcome_hip4::actions::{Abstraction, AgentAction, OrderType, Tif};
/// fn tif(t: Tif) -> u8 {
///     match t {
///         Tif::Gtc => 0,
///         _ => 1,
///     }
/// }
/// fn abstraction(a: Abstraction) -> u8 {
///     match a {
///         Abstraction::Disabled => 0,
///         _ => 1,
///     }
/// }
/// fn order_type(t: OrderType) -> u8 {
///     match t {
///         OrderType::Limit { .. } => 0,
///         _ => 1,
///     }
/// }
/// fn action(a: &AgentAction) -> u8 {
///     match a {
///         AgentAction::Order(_) => 0,
///         _ => 1,
///     }
/// }
/// ```
///
/// ```compile_fail
/// use outcome_hip4::actions::Tif;
/// fn tif(t: Tif) -> u8 {
///     match t {
///         Tif::Gtc => 0,
///         Tif::Alo => 1,
///         Tif::Ioc => 2,
///         Tif::FrontendMarket => 3,
///     }
/// }
/// ```
///
/// ```compile_fail
/// use outcome_hip4::actions::Abstraction;
/// fn abstraction(a: Abstraction) -> u8 {
///     match a {
///         Abstraction::Disabled => 0,
///         Abstraction::UnifiedAccount => 1,
///         Abstraction::PortfolioMargin => 2,
///     }
/// }
/// ```
///
/// ```compile_fail
/// use outcome_hip4::actions::OrderType;
/// fn order_type(t: OrderType) -> u8 {
///     match t {
///         OrderType::Limit { .. } => 0,
///     }
/// }
/// ```
///
/// ```compile_fail
/// use outcome_hip4::actions::AgentAction;
/// fn action(a: &AgentAction) -> u8 {
///     match a {
///         AgentAction::Order(_) => 0,
///         AgentAction::Cancel(_) => 1,
///         AgentAction::Modify(_) => 2,
///         AgentAction::SetReferrer(_) => 3,
///         AgentAction::AgentSetAbstraction(_) => 4,
///     }
/// }
/// ```
#[cfg(doctest)]
pub struct NonExhaustiveEnums;
