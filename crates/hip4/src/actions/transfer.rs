//! Transfers the account's own wallet signs: `sendToEvmWithData`, the USDC withdrawal out of
//! `HyperCore` through Circle CCTP.
//!
//! Like the approvals, this is a user-signed action: the wallet signs an EIP-712 digest of a
//! `HyperliquidTransaction:SendToEvmWithData` message under the `HyperliquidSignTransaction`
//! domain, and the request posts the action JSON with that signature. An agent key cannot
//! move funds, so [`crate::actions::AgentAction::from_json`] does not read it.

use std::str::FromStr;

use alloy_primitives::{Address, B256};
use outcome_hip::signing::{Chain, TypedField, TypedValue, user_signed_digest};
use serde::Serialize;

use crate::actions::Error;
use crate::actions::error::echoed;

wire_tag!(
    /// `"sendToEvmWithData"`.
    SendToEvmWithDataTag,
    "sendToEvmWithData"
);

/// The EIP-712 primary type of a `sendToEvmWithData` transfer.
const SEND_TO_EVM_WITH_DATA_TYPE: &str = "HyperliquidTransaction:SendToEvmWithData";

/// USDC's spot token on `HyperCore` mainnet, as `sendToEvmWithData` names it.
pub const USDC_TOKEN_MAINNET: &str = "USDC:0x6d1e7cde53ba9467b783cb7c530ce054";

/// USDC's spot token on `HyperCore` testnet, as `sendToEvmWithData` names it.
pub const USDC_TOKEN_TESTNET: &str = "USDC:0xeb62eee3685fc4c43992febcd9e75443";

/// The `HyperEVM` gas budget the Outcome web app gives a CCTP withdrawal (its
/// `DEFAULT_GAS_LIMIT`): about 289,000 is used on mainnet, and unused gas is not charged.
pub const DEFAULT_CCTP_GAS_LIMIT: u64 = 350_000;

/// The most decimals a USDC amount may carry: USDC has eight on `HyperCore`.
const USDC_DECIMALS: usize = 8;

/// USDC's spot token on `chain`, as `sendToEvmWithData` names it.
#[must_use]
pub const fn usdc_token(chain: Chain) -> &'static str {
    match chain {
        Chain::Mainnet => USDC_TOKEN_MAINNET,
        Chain::Testnet => USDC_TOKEN_TESTNET,
    }
}

/// The `sendToEvmWithData` action: `{type, signatureChainId, hyperliquidChain, token,
/// amount, sourceDex, destinationRecipient, addressEncoding, destinationChainId, gasLimit,
/// data, nonce}`, in that order.
///
/// For USDC, Circle's `CoreDepositWallet` on `HyperEVM` burns the amount and Circle's forwarder
/// mints it on the destination chain. `destinationChainId` is the destination's **CCTP
/// domain** (3 for Arbitrum, 0 for Ethereum), not its EVM chain id. The wallet signs
/// [`SendToEvmWithData::digest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendToEvmWithData {
    #[serde(rename = "type")]
    kind: SendToEvmWithDataTag,
    signature_chain_id: &'static str,
    hyperliquid_chain: &'static str,
    token: &'static str,
    amount: String,
    source_dex: &'static str,
    destination_recipient: String,
    address_encoding: &'static str,
    destination_chain_id: u32,
    gas_limit: u64,
    data: &'static str,
    nonce: u64,
    #[serde(skip)]
    chain: Chain,
}

impl SendToEvmWithData {
    /// Withdraws `amount` USDC from the account's spot balance to `recipient` on the chain
    /// with CCTP domain `destination_domain`, for `chain`, with the request nonce `nonce`
    /// (milliseconds; the caller makes it).
    ///
    /// The action is the one `@outcome.xyz/hip4` `1.4.0`'s `wallet.sendUsdcToEvm` builds for
    /// the Outcome web app: the network's USDC token, `sourceDex` `"spot"`, `addressEncoding`
    /// `"hex"` and `data` `"0x"` (Circle's default forwarder; any other data would switch
    /// the burn to self-attestation). Use [`DEFAULT_CCTP_GAS_LIMIT`] for `gas_limit` to
    /// match the web.
    ///
    /// `amount` and `recipient` are signed exactly as written, so `"10.00"` and a
    /// checksummed address are kept: the web sends both that way.
    ///
    /// # Errors
    ///
    /// - [`Error::Decimal`] (`what` `"amount"`) unless `amount` is a plain unsigned decimal
    ///   above zero with at most eight decimals: digits with no leading zero before another
    ///   digit, optionally a point and one to eight digits (trailing zeros allowed). No sign,
    ///   exponent, bare or leading point, or whitespace.
    /// - [`Error::Address`] unless `recipient` is `0x` and 40 hex digits, either all
    ///   lowercase or in valid EIP-55 checksum case (the rule of viem's `isAddress`, which
    ///   the web's form uses), and not the zero address.
    /// - [`Error::GasLimit`] if `gas_limit` is zero.
    pub fn usdc(
        chain: Chain,
        amount: &str,
        recipient: &str,
        destination_domain: u32,
        gas_limit: u64,
        nonce: u64,
    ) -> Result<Self, Error> {
        if !is_usdc_amount(amount) {
            return Err(Error::Decimal {
                what: "amount",
                value: echoed(amount),
            });
        }
        check_recipient(recipient)?;
        if gas_limit == 0 {
            return Err(Error::GasLimit);
        }
        Ok(Self {
            kind: SendToEvmWithDataTag,
            signature_chain_id: chain.signature_chain_id(),
            hyperliquid_chain: chain.name(),
            token: usdc_token(chain),
            amount: amount.to_owned(),
            source_dex: "spot",
            destination_recipient: recipient.to_owned(),
            address_encoding: "hex",
            destination_chain_id: destination_domain,
            gas_limit,
            data: "0x",
            nonce,
            chain,
        })
    }

    /// The network the transfer is for.
    #[must_use]
    pub fn chain(&self) -> Chain {
        self.chain
    }

    /// The spot token sent, as the action names it.
    #[must_use]
    pub fn token(&self) -> &str {
        self.token
    }

    /// The amount, as given.
    #[must_use]
    pub fn amount(&self) -> &str {
        &self.amount
    }

    /// The recipient on the destination chain, as given.
    #[must_use]
    pub fn destination_recipient(&self) -> &str {
        &self.destination_recipient
    }

    /// The destination's CCTP domain (the action's `destinationChainId`).
    #[must_use]
    pub fn destination_domain(&self) -> u32 {
        self.destination_chain_id
    }

    /// The `HyperEVM` gas budget.
    #[must_use]
    pub fn gas_limit(&self) -> u64 {
        self.gas_limit
    }

    /// The request nonce.
    #[must_use]
    pub fn nonce(&self) -> u64 {
        self.nonce
    }

    /// The EIP-712 digest the wallet signs:
    /// `HyperliquidTransaction:SendToEvmWithData(string hyperliquidChain,string token,string
    /// amount,string sourceDex,string destinationRecipient,string addressEncoding,uint32
    /// destinationChainId,uint64 gasLimit,bytes data,uint64 nonce)` under the
    /// `HyperliquidSignTransaction` domain with this action's `signatureChainId`.
    ///
    /// # Errors
    ///
    /// [`Error::Signing`] if the signing layer refuses the chain id; it does not for the
    /// two ids [`Chain`] gives.
    pub fn digest(&self) -> Result<B256, Error> {
        Ok(user_signed_digest(
            self.signature_chain_id,
            SEND_TO_EVM_WITH_DATA_TYPE,
            &[
                TypedField {
                    name: "hyperliquidChain",
                    value: TypedValue::String(self.hyperliquid_chain),
                },
                TypedField {
                    name: "token",
                    value: TypedValue::String(self.token),
                },
                TypedField {
                    name: "amount",
                    value: TypedValue::String(&self.amount),
                },
                TypedField {
                    name: "sourceDex",
                    value: TypedValue::String(self.source_dex),
                },
                TypedField {
                    name: "destinationRecipient",
                    value: TypedValue::String(&self.destination_recipient),
                },
                TypedField {
                    name: "addressEncoding",
                    value: TypedValue::String(self.address_encoding),
                },
                TypedField {
                    name: "destinationChainId",
                    value: TypedValue::Uint32(self.destination_chain_id),
                },
                TypedField {
                    name: "gasLimit",
                    value: TypedValue::Uint64(self.gas_limit),
                },
                // `data` is always "0x": empty bytes.
                TypedField {
                    name: "data",
                    value: TypedValue::Bytes(&[]),
                },
                TypedField {
                    name: "nonce",
                    value: TypedValue::Uint64(self.nonce),
                },
            ],
        )?)
    }
}

/// `^(0|[1-9][0-9]*)(\.[0-9]{1,8})?$`, ASCII digits only, and not zero.
fn is_usdc_amount(text: &str) -> bool {
    let (int, frac) = match text.split_once('.') {
        Some((int, frac)) => (int, Some(frac)),
        None => (text, None),
    };
    let int_ok = int == "0"
        || (int.bytes().all(|b| b.is_ascii_digit())
            && int.bytes().next().is_some_and(|b| b != b'0'));
    let frac_ok = frac.is_none_or(|frac| {
        !frac.is_empty() && frac.len() <= USDC_DECIMALS && frac.bytes().all(|b| b.is_ascii_digit())
    });
    let nonzero = text.bytes().any(|b| matches!(b, b'1'..=b'9'));
    int_ok && frac_ok && nonzero
}

/// `0x` and 40 hex digits, all lowercase or EIP-55 checksummed, and not the zero address.
fn check_recipient(text: &str) -> Result<(), Error> {
    let refuse = || Err(Error::Address(echoed(text)));
    let Some(digits) = text.strip_prefix("0x") else {
        return refuse();
    };
    if digits.len() != 40 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return refuse();
    }
    let lowercase = !digits.bytes().any(|b| b.is_ascii_uppercase());
    let address = if lowercase {
        Address::from_str(text).ok()
    } else {
        Address::parse_checksummed(text, None).ok()
    };
    match address {
        Some(address) if !address.is_zero() => Ok(()),
        _ => refuse(),
    }
}
