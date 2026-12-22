//! Swift and Kotlin bindings for the HIP-4 trading actions and the agent-key signer.
//!
//! This crate is glue: each exported function converts plain records into the types of
//! `outcome_hip4::actions` and `outcome_hip4::signer`, calls them, and converts back. It adds
//! three rules at the boundary and no other: a size cap on the text each call takes
//! ([`MAX_INPUT_BYTES`]); errors that carry codes and public values only, with echoed
//! input escaped and trimmed; and one way to sign, [`sign_agent_action`], which reads the action through
//! the strict reader and signs it under a nonce and nothing else (no vault, no expiry).
//! No function signs an arbitrary digest.
//!
//! [`keccak256`], [`recover_public_key`] and [`recover_address`] are the two primitives
//! `WalletConnect`'s Swift `CryptoProvider` asks for, so an app needs no other crypto library.
//!
//! The generated Swift module is `OutcomeHip4` (C module `OutcomeHip4FFI`) and the Kotlin
//! package is `xyz.outcome.hip4`; see `uniffi.toml`.
//!
//! # The key
//!
//! The agent key crosses the boundary as a borrowed byte slice: Swift passes `Data`, Kotlin
//! a **direct** `java.nio.ByteBuffer`, read from `position()` to `limit()` (a heap buffer is
//! refused with `IllegalArgumentException` before Rust is called). `UniFFI` 0.33.0 hands a
//! synchronous function a view of the caller's memory, so this crate makes no copy of the
//! key and has nothing of its own to wipe. The caller owns the buffer: keep it reachable
//! until the call returns, and wipe it afterwards. A slice that is not exactly 32 bytes
//! holding a value in `1..n` is [`CoreError::InvalidKey`], and no error carries key bytes.

use std::str::FromStr;

use alloy_primitives::{Address, hex};
use outcome_hip4::actions as trading;
use outcome_hip4::signing::Chain;
use trading::{
    Abstraction, AgentAction, AgentSetAbstraction, ApproveAgent, ApproveBuilderFee, AssetId,
    Builder, Cancel, CancelAction, Cloid, ModifyAction, Order, OrderAction, SendToEvmWithData,
    SetReferrer, SubBuilder, Tif, WirePrice, WireSize,
};

uniffi::setup_scaffolding!();

/// The most text one call takes, in bytes (256 KiB), counting every string argument and
/// every string inside its records together. A real action is a few hundred bytes; longer
/// text is refused before anything is read.
pub const MAX_INPUT_BYTES: usize = 256 * 1024;

/// The most characters an error reason carries. The core already cuts each echoed value to
/// [`trading::MAX_ECHO_CHARS`], so this only bounds the message around it.
const MAX_REASON_CHARS: usize = 400;

/// The Hyperliquid network an action is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Network {
    /// Hyperliquid mainnet.
    Mainnet,
    /// Hyperliquid testnet.
    Testnet,
}

impl From<Network> for Chain {
    fn from(network: Network) -> Self {
        match network {
            Network::Mainnet => Chain::Mainnet,
            Network::Testnet => Chain::Testnet,
        }
    }
}

/// How long a limit order stays on the book.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TimeInForce {
    /// Good till cancelled.
    Gtc,
    /// Add liquidity only (post only).
    Alo,
    /// Immediate or cancel.
    Ioc,
    /// A market order as the Hyperliquid front end sends it: immediate or cancel at a limit
    /// price of 0.99999 for a buy or 0.00001 for a sell.
    FrontendMarket,
}

impl From<TimeInForce> for Tif {
    fn from(tif: TimeInForce) -> Self {
        match tif {
            TimeInForce::Gtc => Tif::Gtc,
            TimeInForce::Alo => Tif::Alo,
            TimeInForce::Ioc => Tif::Ioc,
            TimeInForce::FrontendMarket => Tif::FrontendMarket,
        }
    }
}

/// The account abstraction mode `agentSetAbstraction` sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AccountAbstraction {
    /// No abstraction (`"i"`).
    Disabled,
    /// One unified account (`"u"`).
    UnifiedAccount,
    /// Portfolio margin (`"p"`).
    PortfolioMargin,
}

impl From<AccountAbstraction> for Abstraction {
    fn from(abstraction: AccountAbstraction) -> Self {
        match abstraction {
            AccountAbstraction::Disabled => Abstraction::Disabled,
            AccountAbstraction::UnifiedAccount => Abstraction::UnifiedAccount,
            AccountAbstraction::PortfolioMargin => Abstraction::PortfolioMargin,
        }
    }
}

/// One limit order, its price and size already in wire form.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OrderInput {
    /// Asset id of the outcome side: 100,000,000 + 10 × outcome id + side index.
    pub asset: u64,
    /// `true` to buy, `false` to sell.
    pub is_buy: bool,
    /// Limit price in outcome price form, as `format_outcome_price` returns it.
    pub price: String,
    /// Size in shares, a canonical decimal (no trailing zeros).
    pub size: String,
    /// Reduce only.
    pub reduce_only: bool,
    /// Time in force.
    pub tif: TimeInForce,
    /// Client order id, `0x` and 32 lowercase hex digits; none to leave it out.
    pub cloid: Option<String>,
}

/// One sub-builder and its share of the builder fee.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SubBuilderInput {
    /// The sub-builder's address, `0x` and 40 hex digits in any case.
    pub address: String,
    /// Its share of the builder fee in units of 0.001% (100,000 is all of it); not zero.
    pub share: u32,
}

/// The builder an order action pays, and the sub-builders it shares the fee with.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BuilderInput {
    /// The builder's address, `0x` and 40 hex digits in any case.
    pub address: String,
    /// The builder fee in tenths of a basis point.
    pub fee: u32,
    /// Up to five sub-builders whose shares sum to at most 100,000; empty for none.
    pub sub_builders: Vec<SubBuilderInput>,
}

/// One cancel by exchange order id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CancelInput {
    /// Asset id of the outcome side the order is on.
    pub asset: u64,
    /// Exchange order id.
    pub oid: u64,
}

/// A signature in the form the exchange is posted.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WireSignature {
    /// `r`: `0x` and 64 lowercase hex digits.
    pub r: String,
    /// `s`: `0x` and 64 lowercase hex digits, in the lower half of the group order.
    pub s: String,
    /// `v`: 27 or 28.
    pub v: u8,
}

/// An agent action's hash and the agent's signature over it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SignedAgentAction {
    /// The action hash (connection id): `0x` and 64 lowercase hex digits.
    pub action_hash: String,
    /// The signature to post with the action.
    pub signature: WireSignature,
}

/// An action the account's own wallet signs (an approval or a withdrawal): the action to
/// post and the digest to sign.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UserSignedAction {
    /// The action JSON to post with the wallet's signature.
    pub action_json: String,
    /// The EIP-712 digest the wallet signs: `0x` and 64 lowercase hex digits.
    pub digest: String,
}

/// Everything the binding API can refuse. No variant carries key bytes, and caller input
/// echoed in a reason is cut to a few hundred characters.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
#[non_exhaustive]
pub enum CoreError {
    /// An input the core refuses: a price, size, address, client order id, fee rate, list,
    /// or action JSON that is not in wire form.
    #[error("invalid input: {reason}")]
    InvalidInput {
        /// What was refused, and why.
        reason: String,
    },
    /// The key is not 32 bytes holding a secp256k1 private key.
    #[error("the key is not a 32-byte secp256k1 private key")]
    InvalidKey,
    /// An action type the core does not sign.
    #[error("unsupported action: {kind}")]
    UnsupportedAction {
        /// The action's `type`.
        kind: String,
    },
    /// Input text or encoded action exceeds the 256 KiB budget.
    #[error("input is {len} bytes; the limit is {max}")]
    InputTooLarge {
        /// Input bytes or the first known lower bound on encoded action size.
        len: u64,
        /// The limit, in bytes.
        max: u64,
    },
    /// A failure inside the core that valid input does not cause.
    #[error("internal error: {reason}")]
    Internal {
        /// What failed.
        reason: String,
    },
}

/// Every reason goes through here: control characters escaped (so a newline or NUL in
/// caller input cannot reach a log line), then cut to [`MAX_REASON_CHARS`] characters.
fn trim(text: &str) -> String {
    trading::echo(text, MAX_REASON_CHARS)
}

/// Refuses a call whose text is longer than [`MAX_INPUT_BYTES`] in all.
fn cap<'a>(texts: impl IntoIterator<Item = &'a str>) -> Result<(), CoreError> {
    let len = texts
        .into_iter()
        .map(str::len)
        .fold(0usize, usize::saturating_add);
    check_size(len)
}

fn order_texts(input: &OrderInput) -> impl Iterator<Item = &str> {
    [input.price.as_str(), input.size.as_str()]
        .into_iter()
        .chain(input.cloid.as_deref())
}

fn builder_texts(input: &BuilderInput) -> impl Iterator<Item = &str> {
    std::iter::once(input.address.as_str())
        .chain(input.sub_builders.iter().map(|sub| sub.address.as_str()))
}

impl From<trading::Error> for CoreError {
    fn from(error: trading::Error) -> Self {
        match error {
            // `trim` escapes control characters, so a newline or NUL in the `type` cannot
            // reach a log line.
            trading::Error::UnsupportedAction(kind) => {
                Self::UnsupportedAction { kind: trim(&kind) }
            }
            trading::Error::Signing(e) => Self::Internal {
                reason: trim(&e.to_string()),
            },
            other => Self::InvalidInput {
                reason: trim(&other.to_string()),
            },
        }
    }
}

impl From<outcome_hip4::signer::Error> for CoreError {
    fn from(error: outcome_hip4::signer::Error) -> Self {
        match error {
            outcome_hip4::signer::Error::InvalidKey => Self::InvalidKey,
            // The other variants hold no key bytes; their text names the failure only.
            other => Self::Internal {
                reason: trim(&other.to_string()),
            },
        }
    }
}

fn invalid(reason: String) -> CoreError {
    CoreError::InvalidInput { reason }
}

/// Reads `0x` and 40 hex digits, in any case (a checksum is not checked; the wire is
/// lowercase).
fn address(text: &str, what: &str) -> Result<Address, CoreError> {
    let well_formed = text.len() == 42
        && text.starts_with("0x")
        && text.bytes().skip(2).all(|b| b.is_ascii_hexdigit());
    if !well_formed {
        return Err(invalid(format!(
            "{what} is not 0x and 40 hex digits: \"{}\"",
            trading::echo(text, trading::MAX_ECHO_CHARS)
        )));
    }
    Address::from_str(text).map_err(|_| invalid(format!("{what} is not an address")))
}

fn order(input: &OrderInput) -> Result<Order, CoreError> {
    let cloid = input.cloid.as_deref().map(Cloid::parse).transpose()?;
    Ok(Order::limit(
        AssetId::try_from(input.asset)?,
        input.is_buy,
        WirePrice::parse(&input.price)?,
        WireSize::parse(&input.size)?,
        input.reduce_only,
        input.tif.into(),
        cloid,
    )?)
}

fn builder(input: &BuilderInput) -> Result<Builder, CoreError> {
    if input.sub_builders.len() > trading::MAX_SUB_BUILDERS {
        return Err(invalid(format!(
            "at most {} sub-builders",
            trading::MAX_SUB_BUILDERS
        )));
    }
    let subs = input
        .sub_builders
        .iter()
        .map(|sub| {
            Ok(SubBuilder::new(
                address(&sub.address, "sub-builder address")?,
                sub.share,
            )?)
        })
        .collect::<Result<Vec<_>, CoreError>>()?;
    Ok(Builder::new(
        address(&input.address, "builder address")?,
        input.fee,
        subs,
    )?)
}

// Reject structural overhead even for batches with little or no input text.
fn check_size(bytes: usize) -> Result<(), CoreError> {
    if bytes > MAX_INPUT_BYTES {
        return Err(CoreError::InputTooLarge {
            len: bytes as u64,
            max: MAX_INPUT_BYTES as u64,
        });
    }
    Ok(())
}

#[derive(Default)]
struct JsonBuffer {
    bytes: Vec<u8>,
    attempted: usize,
}

impl std::io::Write for JsonBuffer {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.attempted = self.bytes.len().saturating_add(data.len());
        if self.attempted > MAX_INPUT_BYTES {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn to_json<T: serde::Serialize>(action: &T) -> Result<String, CoreError> {
    let mut buffer = JsonBuffer::default();
    let encoded = serde_json::to_writer(&mut buffer, action);
    check_size(buffer.attempted)?;
    encoded.map_err(|e| CoreError::Internal {
        reason: trim(&e.to_string()),
    })?;
    String::from_utf8(buffer.bytes).map_err(|e| CoreError::Internal {
        reason: trim(&e.to_string()),
    })
}

/// Builds new orders with Outcome's network-specific builder and SDK sub-builder at zero builder fee.
/// Use the same network when signing. For custom or untagged orders, use
/// `build_order_action_with_builder`.
///
/// # Errors
///
/// Returns an input error for an invalid order or an oversized batch.
#[uniffi::export]
pub fn build_order_action(orders: &[OrderInput], network: Network) -> Result<String, CoreError> {
    let sub = SubBuilder::new(
        trading::OUTCOME_SUB_BUILDER,
        trading::OUTCOME_SUB_BUILDER_SHARE,
    )?;
    let builder = Builder::new(
        trading::outcome_builder_address(network.into()),
        trading::DEFAULT_BUILDER_FEE,
        vec![sub],
    )?;
    cap(orders.iter().flat_map(order_texts))?;
    order_json(orders, Some(builder))
}

/// Builds an `order` action (grouping `"na"`) and returns its wire JSON.
///
/// Prices and sizes must already be in wire form: format price text with
/// `format_outcome_price` first.
///
/// # Errors
///
/// [`CoreError::InputTooLarge`] if the text is longer than 256 KiB in all; [`CoreError::InvalidInput`]
/// if the list is empty, or a price, size, asset id, client order id, builder address or
/// sub-builder list is refused.
#[uniffi::export]
pub fn build_order_action_with_builder(
    orders: &[OrderInput],
    builder: Option<BuilderInput>,
) -> Result<String, CoreError> {
    cap(orders
        .iter()
        .flat_map(order_texts)
        .chain(builder.iter().flat_map(builder_texts)))?;
    order_json(orders, builder.map(|b| self::builder(&b)).transpose()?)
}

fn order_json(orders: &[OrderInput], builder: Option<Builder>) -> Result<String, CoreError> {
    // Even the field names and delimiters alone exceed 32 bytes per order.
    check_size(orders.len().saturating_mul(32))?;
    let orders = orders.iter().map(order).collect::<Result<_, _>>()?;
    to_json(&OrderAction::new(orders, builder)?)
}

/// Builds a `cancel` action and returns its wire JSON.
///
/// # Errors
///
/// [`CoreError::InvalidInput`] if the list is empty or an asset id is refused.
#[uniffi::export]
pub fn build_cancel_action(cancels: &[CancelInput]) -> Result<String, CoreError> {
    check_size(cancels.len().saturating_mul(r#"{"a":0,"o":0}"#.len()))?;
    let cancels = cancels
        .iter()
        .map(|c| {
            Ok(Cancel {
                a: AssetId::try_from(c.asset)?,
                o: c.oid,
            })
        })
        .collect::<Result<Vec<_>, CoreError>>()?;
    to_json(&CancelAction::new(cancels)?)
}

/// Builds a `modify` action that replaces order `oid`, and returns its wire JSON.
///
/// `alwaysPlace` (default `false`; off, the action is the same as before the flag existed)
/// sets Hyperliquid's `always_place` flag, `a: true` as the last key. Without it Hyperliquid
/// turns a `Gtc` replacement into post only, so an edit that crosses the book is refused; on
/// mainnet, such an edit onto the best ask was refused as post only and the original order
/// was cancelled. With it the replacement is placed as given:
/// an edit onto the market price fills.
///
/// Hyperliquid replies to a successful modify, one that fills included, with only
/// `{"status":"ok","response":{"type":"default"}}`: no new order id and no fill. Every modify
/// gives the order a new exchange id. Set a fresh `cloid` on the replacement and look it up by
/// that cloid with Hyperliquid's `orderStatus` info request for its id and state. A refused
/// modify can still have cancelled the original.
///
/// With `alwaysPlace` on, modifying an order that is no longer open (filled, cancelled, or
/// already replaced by an earlier edit) still places a new order. A second edit before the
/// new id is fetched, a double tap, or a resend after an error or timeout can leave two live
/// orders: send one edit per order at a time, and after anything but a confirmed result check
/// the replacement's cloid, open orders and fills before sending again.
///
/// # Errors
///
/// [`CoreError::InputTooLarge`] if the text is longer than 256 KiB in all; [`CoreError::InvalidInput`]
/// if the order is refused, as for `build_order_action`.
#[uniffi::export(default(always_place = false))]
pub fn build_modify_action(
    oid: u64,
    order: &OrderInput,
    always_place: bool,
) -> Result<String, CoreError> {
    cap(order_texts(order))?;
    let action = ModifyAction::new(oid, self::order(order)?)?;
    to_json(&if always_place {
        action.always_place()
    } else {
        action
    })
}

/// Builds a `setReferrer` action and returns its wire JSON.
///
/// # Errors
///
/// [`CoreError::InputTooLarge`] if the text is longer than 256 KiB in all; [`CoreError::InvalidInput`]
/// if `code` is empty.
#[uniffi::export]
pub fn build_set_referrer(code: &str) -> Result<String, CoreError> {
    cap([code])?;
    to_json(&SetReferrer::new(code)?)
}

/// Builds an `agentSetAbstraction` action and returns its wire JSON.
///
/// # Errors
///
/// [`CoreError::Internal`] only if writing the JSON fails, which it does not.
#[uniffi::export]
pub fn build_agent_set_abstraction(abstraction: AccountAbstraction) -> Result<String, CoreError> {
    to_json(&AgentSetAbstraction::new(abstraction.into()))
}

/// Signs an agent action with the agent key, for `network`, under `nonce`.
///
/// `action_json` is read by the strict reader: it must be the wire form of an `order`,
/// `cancel`, `modify`, `setReferrer` or `agentSetAbstraction` action, as the build functions
/// return it. Key order and whitespace between tokens are accepted, since they do not change
/// what is signed; any other departure from the wire form (an escaped string, a number
/// written differently, an unknown or `null` field) is refused, never normalised. The
/// action is signed under the nonce only: no vault and no expiry. The key is borrowed for
/// the call and nothing keeps it.
///
/// # Errors
///
/// [`CoreError::InputTooLarge`] if `action_json` is longer than 256 KiB;
/// [`CoreError::InvalidKey`] if `key` is not a 32-byte private key, checked before the JSON
/// is read; [`CoreError::UnsupportedAction`] for another action type;
/// [`CoreError::InvalidInput`] for JSON that is not the wire form.
#[uniffi::export]
pub fn sign_agent_action(
    action_json: &str,
    nonce: u64,
    network: Network,
    key: &[u8],
) -> Result<SignedAgentAction, CoreError> {
    cap([action_json])?;
    // A bad key is reported as such, whatever the JSON holds. A range check only: the
    // public key is derived once, by the signature.
    outcome_hip4::signer::check_key(key)?;
    let action = AgentAction::from_json(action_json)?;
    let signed = outcome_hip4::signer::sign_l1_action(&action, nonce, network.into(), key)?;
    Ok(SignedAgentAction {
        action_hash: hex::encode_prefixed(signed.action_hash),
        signature: WireSignature {
            r: signed.signature.r,
            s: signed.signature.s,
            v: signed.signature.v,
        },
    })
}

/// The `approveAgent` action, and the digest the account's wallet signs, approving
/// `agent_address` under `agent_name`.
///
/// # Errors
///
/// [`CoreError::InputTooLarge`] if the text is longer than 256 KiB in all; [`CoreError::InvalidInput`]
/// if `agent_address` is not `0x` and 40 hex digits.
#[uniffi::export]
pub fn approve_agent_typed_data(
    agent_address: &str,
    agent_name: &str,
    nonce: u64,
    network: Network,
) -> Result<UserSignedAction, CoreError> {
    cap([agent_address, agent_name])?;
    let approval = ApproveAgent::new(
        network.into(),
        address(agent_address, "agent address")?,
        agent_name,
        nonce,
    );
    Ok(UserSignedAction {
        action_json: to_json(&approval)?,
        digest: hex::encode_prefixed(approval.digest()?),
    })
}

/// The `approveBuilderFee` action, and the digest the account's wallet signs, letting
/// `builder_address` charge up to `max_fee_rate` (percent text such as `"0.1%"`).
///
/// # Errors
///
/// [`CoreError::InputTooLarge`] if the text is longer than 256 KiB in all; [`CoreError::InvalidInput`]
/// if the address is not `0x` and 40 hex digits, or the rate is not a canonical decimal
/// followed by `%`.
#[uniffi::export]
pub fn approve_builder_fee_typed_data(
    builder_address: &str,
    max_fee_rate: &str,
    nonce: u64,
    network: Network,
) -> Result<UserSignedAction, CoreError> {
    cap([builder_address, max_fee_rate])?;
    let approval = ApproveBuilderFee::new(
        network.into(),
        address(builder_address, "builder address")?,
        max_fee_rate,
        nonce,
    )?;
    Ok(UserSignedAction {
        action_json: to_json(&approval)?,
        digest: hex::encode_prefixed(approval.digest()?),
    })
}

/// The `sendToEvmWithData` action, and the digest the account's wallet signs, withdrawing
/// `amount` USDC from the account's spot balance to `destination_recipient` on the chain with
/// CCTP domain `destination_domain` (3 for Arbitrum, 0 for Ethereum: not the EVM chain id),
/// through Circle CCTP.
///
/// This is the action `@outcome.xyz/hip4` `1.4.0`'s `wallet.sendUsdcToEvm` builds for the
/// Outcome web app: the network's USDC token, `sourceDex` `"spot"`, `addressEncoding` `"hex"`
/// and `data` `"0x"`. The web passes 350000 as `gas_limit`. `amount` (the web sends two
/// decimals, such as `"10.00"`) and `destination_recipient` are signed exactly as written.
///
/// # Errors
///
/// [`CoreError::InputTooLarge`] if the text is longer than 256 KiB in all;
/// [`CoreError::InvalidInput`] if `amount` is not a plain unsigned decimal above zero with at
/// most eight decimals, if `destination_recipient` is not `0x` and 40 hex digits in lowercase
/// or valid checksum case, or is the zero address, or if `gas_limit` is zero.
#[uniffi::export]
pub fn send_usdc_to_evm_typed_data(
    amount: &str,
    destination_recipient: &str,
    destination_domain: u32,
    gas_limit: u64,
    nonce: u64,
    network: Network,
) -> Result<UserSignedAction, CoreError> {
    cap([amount, destination_recipient])?;
    let transfer = SendToEvmWithData::usdc(
        network.into(),
        amount,
        destination_recipient,
        destination_domain,
        gas_limit,
        nonce,
    )?;
    Ok(UserSignedAction {
        action_json: to_json(&transfer)?,
        digest: hex::encode_prefixed(transfer.digest()?),
    })
}

/// Turns price text into outcome wire form, as hip4 `1.4.0`'s `formatOutcomePrice` does:
/// five decimals below 1, five significant digits at 1 or above, rounded half-up, trailing
/// zeros dropped. A price that rounds to `"0"` is returned as `"0"`, and refused when an
/// order is built. A price that rounds to `"1"` is returned as `"1"`, and an order at that
/// price is built and signed exactly as hip4 `1.4.0` does.
///
/// # Errors
///
/// [`CoreError::InputTooLarge`] if `price` is longer than 256 KiB;
/// [`CoreError::InvalidInput`] unless it is a plain unsigned decimal.
#[uniffi::export]
pub fn format_outcome_price(price: &str) -> Result<String, CoreError> {
    cap([price])?;
    Ok(trading::format_outcome_price(price)?)
}

/// The agent key's address: `0x` and 40 lowercase hex digits.
///
/// # Errors
///
/// [`CoreError::InvalidKey`] if `key` is not a 32-byte private key.
#[uniffi::export]
pub fn agent_address(key: &[u8]) -> Result<String, CoreError> {
    Ok(hex::encode_prefixed(outcome_hip4::signer::address_of(key)?))
}

/// The Keccak-256 hash of `data`: 32 bytes.
///
/// Infallible, as `WalletConnect`'s `CryptoProvider.keccak256` is: hashing reads nothing, so
/// the text cap of the other functions does not apply.
#[must_use]
#[uniffi::export]
pub fn keccak256(data: Vec<u8>) -> Vec<u8> {
    alloy_primitives::keccak256(data).to_vec()
}

/// Reads a 65-byte `r ‖ s ‖ v` signature and a 32-byte prehash, and recovers the signer's
/// public key. Error reasons are fixed text: no input byte is echoed.
fn recover_key(
    signature: &[u8],
    message_hash: &[u8],
) -> Result<k256::ecdsa::VerifyingKey, CoreError> {
    let reason = |text: &str| invalid(text.to_owned());
    let signature: &[u8; 65] = signature
        .try_into()
        .map_err(|_| reason("the signature is not 65 bytes (r, s, v)"))?;
    if message_hash.len() != 32 {
        return Err(reason("the message hash is not 32 bytes"));
    }
    let odd = match signature[64] {
        0 | 27 => false,
        1 | 28 => true,
        _ => return Err(reason("the signature's v is not 0, 1, 27 or 28")),
    };
    let mut r = [0u8; 32];
    let mut s = [0u8; 32];
    r.copy_from_slice(&signature[..32]);
    s.copy_from_slice(&signature[32..64]);
    // Refuses r or s that is zero or not below the group order.
    let parsed = k256::ecdsa::Signature::from_scalars(r, s)
        .map_err(|_| reason("the signature's r or s is zero or out of range"))?;
    // A high `s` is valid ECDSA, and wallets do return it: recovered through its low twin,
    // whose parity is flipped.
    let low = parsed.normalize_s();
    let parity = odd ^ (low != parsed);
    k256::ecdsa::VerifyingKey::recover_from_prehash(
        message_hash,
        &low,
        k256::ecdsa::RecoveryId::new(parity, false),
    )
    .map_err(|_| reason("no public key recovers from the signature"))
}

/// The public key that signed `message_hash`: 64 bytes, `X ‖ Y`, uncompressed and without
/// the `0x04` prefix, which is what `WalletConnect`'s `CryptoProvider.recoverPubKey` returns
/// (its verifier hashes these 64 bytes into the address).
///
/// `signature` is 65 bytes, `r ‖ s ‖ v`, with `v` 0, 1, 27 or 28; a high `s` is accepted.
/// `message_hash` is the 32-byte digest that was signed, not the message: for a
/// `personal_sign` message, the Keccak-256 of the EIP-191 prefixed message.
///
/// # Errors
///
/// [`CoreError::InvalidInput`] if a length is wrong, `v` is another value, `r` or `s` is zero
/// or not below the group order, or no key recovers. The reason never carries input bytes.
// Owned, not borrowed: a borrowed `&[u8]` would be a direct `ByteBuffer` in Kotlin, which is
// right for the key but awkward for a public signature. `Vec<u8>` is `ByteArray` / `Data`.
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI maps Vec<u8> to ByteArray"
)]
#[uniffi::export]
pub fn recover_public_key(signature: Vec<u8>, message_hash: Vec<u8>) -> Result<Vec<u8>, CoreError> {
    let key = recover_key(&signature, &message_hash)?;
    Ok(key.to_sec1_point(false).as_bytes()[1..].to_vec())
}

/// The address that signed `message_hash`: `0x` and 40 lowercase hex digits. Takes the same
/// input as [`recover_public_key`].
///
/// # Errors
///
/// As [`recover_public_key`].
// Owned, not borrowed: a borrowed `&[u8]` would be a direct `ByteBuffer` in Kotlin, which is
// right for the key but awkward for a public signature. `Vec<u8>` is `ByteArray` / `Data`.
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI maps Vec<u8> to ByteArray"
)]
#[uniffi::export]
pub fn recover_address(signature: Vec<u8>, message_hash: Vec<u8>) -> Result<String, CoreError> {
    let key = recover_key(&signature, &message_hash)?;
    Ok(hex::encode_prefixed(Address::from_raw_public_key(
        &key.to_sec1_point(false).as_bytes()[1..],
    )))
}

/// This library's version, the same as its release tag without the `v`.
#[must_use]
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}
