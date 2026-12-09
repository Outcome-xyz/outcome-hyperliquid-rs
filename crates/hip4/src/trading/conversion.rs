//! Convert outcome shares and quote tokens with an L1-signed userOutcome action.
use super::{Address, B256, Context, ExchangeClient, ExchangeError, Signature, Value, json};
use crate::actions::WireSize;

/// Amount of each share type to redeem in a merge.
#[derive(Clone, Copy, Debug)]
pub enum MergeAmount<'a> {
    /// Redeem a positive quantity written as a canonical decimal, such as `"10"` or `"0.5"`.
    Exact(&'a str),
    /// Redeem the maximum matched quantity available when the exchange processes the action.
    All,
}

impl<'a> MergeAmount<'a> {
    fn wire(self) -> Result<Option<&'a str>, ExchangeError> {
        match self {
            Self::Exact(text) => amount(text).map(Some),
            Self::All => Ok(None),
        }
    }
}

/// Accepts only a positive amount already in canonical wire form, which is what the
/// exchange accepts: `0` or digits without a leading zero, then optionally `.` and digits
/// that do not end in `0`. Non-canonical text is refused, never rewritten.
fn amount(text: &str) -> Result<&str, ExchangeError> {
    if text == "0" {
        return Err(ExchangeError::InvalidOrder(
            "conversion amount must be positive",
        ));
    }
    WireSize::parse(text).map_err(|_| {
        ExchangeError::InvalidOrder(
            "conversion amount must be a canonical decimal: no leading or trailing zeros, sign, exponent or spaces",
        )
    })?;
    Ok(text)
}

/// A share conversion. IDs are the numeric outcome or question IDs from outcome metadata.
#[derive(Clone, Copy, Debug)]
pub enum ShareConversion<'a> {
    /// Exchange quote tokens for the same quantity of both sides of one outcome.
    SplitOutcome {
        /// Metadata outcome ID.
        outcome: u64,
        /// Quote token amount.
        amount: &'a str,
    },
    /// Redeem an equal quantity of both sides for quote tokens.
    MergeOutcome {
        /// Metadata outcome ID.
        outcome: u64,
        /// Paired share amount.
        amount: MergeAmount<'a>,
    },
    /// Redeem an equal quantity of Yes shares from every outcome of a question.
    MergeQuestion {
        /// Metadata question ID.
        question: u64,
        /// Number of Yes shares from each outcome.
        amount: MergeAmount<'a>,
    },
    /// Convert one outcome's No shares to Yes shares of every other outcome in its question.
    NegateOutcome {
        /// Metadata question ID.
        question: u64,
        /// Source outcome within the question.
        outcome: u64,
        /// Number of No shares to convert.
        amount: &'a str,
    },
}

impl ShareConversion<'_> {
    fn wire(self) -> Result<Value, ExchangeError> {
        // Field order is part of the signed MessagePack payload.
        Ok(match self {
            Self::SplitOutcome {
                outcome,
                amount: qty,
            } => {
                json!({"type":"userOutcome","splitOutcome":{"outcome":outcome,"amount":amount(qty)?}})
            }
            Self::MergeOutcome { outcome, amount } => {
                json!({"type":"userOutcome","mergeOutcome":{"outcome":outcome,"amount":amount.wire()?}})
            }
            Self::MergeQuestion { question, amount } => {
                json!({"type":"userOutcome","mergeQuestion":{"question":question,"amount":amount.wire()?}})
            }
            Self::NegateOutcome {
                question,
                outcome,
                amount: qty,
            } => {
                json!({"type":"userOutcome","negateOutcome":{"question":question,"outcome":outcome,"amount":amount(qty)?}})
            }
        })
    }
}

impl ExchangeClient {
    /// Submit one share conversion. Explicit quantities must be positive canonical decimals:
    /// no leading zero (except a single `0` before the point), no trailing zero or `.`, no
    /// sign, exponent or spaces. `"10"` and `"0.5"` pass; `"010"`, `"10.0"` and `".5"` are refused.
    /// After an uncertain response, reconcile balances and activity before retrying.
    /// # Errors
    /// Invalid amounts fail before signing. See [`ExchangeError`] for write failures.
    pub fn convert_shares(
        &self,
        conversion: ShareConversion<'_>,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<(), ExchangeError> {
        self.send_then(
            "userOutcome",
            &conversion.wire()?,
            context,
            signer,
            sign,
            |reply| crate::exchange::checked_reply(reply).map(|_| ()),
        )
    }
}
