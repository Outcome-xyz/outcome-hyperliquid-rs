#[cfg(all(feature = "async", feature = "deployer"))]
mod nonblocking;
#[cfg(all(feature = "async", feature = "deployer"))]
pub use nonblocking::AsyncExchangeClient;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(feature = "deployer")]
use crate::DeployerEntry;
#[cfg(feature = "deployer")]
use crate::deployer::{DeployerActivation, Operation, OutcomeDeploy};
use crate::read::{CallResult, Endpoint, Observer, internal::Hook};
use alloy_primitives::{Address, B256};
use outcome_hip::exchange::{BuilderApproval, Envelope, Failure, SignedRequest, Transport};
use outcome_hip::signing::{Chain, Context, Signature, l1_action_digest};
#[cfg(test)]
use reqwest::StatusCode;
use serde::Serialize;
use serde_json::Value;

use crate::network;

pub(crate) const TIMEOUT: Duration = Duration::from_secs(15);

/// A boxed signing callback error.
pub type SignerError = Box<dyn std::error::Error + Send + Sync>;

/// Errors before signing, explicit rejection, or an unconfirmed submission.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ExchangeError {
    /// The connection could not be opened, so nothing was written. Resending the same
    /// signed request is safe.
    #[error("submission with nonce {nonce} was not sent: {reason}")]
    NotSent {
        /// The nonce that was not sent.
        nonce: u64,
        /// Transport diagnostic.
        reason: String,
    },
    /// Retail order inputs failed local validation.
    #[error("invalid order: {0}")]
    InvalidOrder(&'static str),
    /// An invalid builder configuration aborts placement of the entire batch.
    #[error("invalid builder: {0}")]
    InvalidBuilder(&'static str),
    /// HTTP client setup failed before any submission.
    #[error("client setup: {0}")]
    Setup(reqwest::Error),
    /// Action validation failed before the signer was called.
    #[error(transparent)]
    #[cfg(feature = "deployer")]
    InvalidAction(#[from] crate::deployer::Error),
    /// Encoding or checking the signature failed before submission.
    #[error(transparent)]
    Signing(#[from] outcome_hip::signing::Error),
    /// The caller's signer declined or failed.
    #[error("signer: {0}")]
    Signer(#[source] SignerError),
    /// Hyperliquid explicitly rejected the request. For a modify this does not mean nothing
    /// changed: the original order can already be cancelled.
    #[error("exchange rejected the action: {0}")]
    Rejected(String),
    /// Transmission or response failed; reconcile state before sending another action. A
    /// resent modify with `always_place` can place a second order.
    #[error("submission with nonce {nonce} is unconfirmed: {reason}")]
    Unconfirmed {
        /// Submitted nonce.
        nonce: u64,
        /// Transport or protocol diagnostic.
        reason: String,
    },
}

/// How an accepted deploy names the new outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[cfg(feature = "deployer")]
pub enum DeployAcceptance {
    /// The response named the new outcome's index.
    Assigned(u64),
    /// Accepted without naming an outcome (`"type":"default"`). Find it in `outcomeMeta`.
    Unassigned,
}

/// Whether `user` may send `action` under this deployer entry: the action must be for the
/// entry's venue, and `user` must be the deployer itself or hold the grant the operation
/// needs. Only the deployer may send `setSubDeployers`.
#[must_use]
#[cfg(feature = "deployer")]
pub fn may_send(entry: &DeployerEntry, user: Address, action: &OutcomeDeploy) -> bool {
    if action.venue.as_str() != entry.venue {
        return false;
    }
    let user = format!("{user:#x}");
    if entry.deployer.eq_ignore_ascii_case(&user) {
        return true;
    }
    action
        .operation
        .required_grant()
        .is_some_and(|grant| entry.permissions_of(&user).contains(grant.published_name()))
}

/// Reads the identity an accepted deploy response carries, given the action and the payload
/// [`ExchangeClient::submit`] returned for it. `None` for operations that create no
/// outcome (settlement, sub-deployer grants). A question registration, which creates
/// several outcomes, is always `Unassigned`. For a single-outcome registration it reads
/// `data.outcome`
/// when the reply carries one; anything without a valid index (including every reply
/// observed so far, which is `{"type":"default"}`) is [`DeployAcceptance::Unassigned`]:
/// it was accepted, so find it in `outcomeMeta`. Index 0 is treated as no index.
#[must_use]
#[cfg(feature = "deployer")]
pub fn deploy_acceptance(action: &OutcomeDeploy, response: &Value) -> Option<DeployAcceptance> {
    match action.operation {
        Operation::RegisterStandaloneOutcomeFromTemplate(_)
        | Operation::RegisterAndAssociateNamedOutcomeFromTemplate(_) => Some(assignment(response)),
        // One index cannot name the several outcomes a question registration creates.
        Operation::RegisterQuestionFromTemplate(_) => Some(DeployAcceptance::Unassigned),
        _ => None,
    }
}

#[cfg(feature = "deployer")]
fn assignment(response: &Value) -> DeployAcceptance {
    if response.get("type").and_then(Value::as_str) == Some("outcomeDeploy")
        && let Some(outcome) = response
            .pointer("/data/outcome")
            .and_then(Value::as_u64)
            .filter(|outcome| *outcome > 0)
    {
        return DeployAcceptance::Assigned(outcome);
    }
    DeployAcceptance::Unassigned
}

pub(crate) fn transport_error(nonce: u64, error: Failure) -> ExchangeError {
    match error {
        Failure::NotSent(reason) => ExchangeError::NotSent { nonce, reason },
        Failure::Rejected(reason) => ExchangeError::Rejected(reason),
        Failure::Unconfirmed(reason) | Failure::Timeout(reason) => unconfirmed(nonce, reason),
    }
}
pub(crate) fn checked_reply(reply: Option<Value>) -> Result<Option<Value>, ExchangeError> {
    if let Some(error) = reply
        .as_ref()
        .and_then(|v| v.pointer("/data/statuses"))
        .and_then(Value::as_array)
        .and_then(|entries| entries.iter().find_map(|s| s.get("error")))
    {
        return Err(ExchangeError::Rejected(
            error
                .as_str()
                .map_or_else(|| error.to_string(), str::to_owned),
        ));
    }
    Ok(reply)
}

pub(crate) fn typed_reply(reply: Option<Value>, nonce: u64) -> Result<Value, ExchangeError> {
    checked_reply(reply)?
        .filter(|v| v.get("type").is_some_and(Value::is_string))
        .ok_or_else(|| unconfirmed(nonce, "missing exchange response type".into()))
}

#[cfg(test)]
pub(crate) fn classify(
    status: StatusCode,
    bytes: &[u8],
    nonce: u64,
) -> Result<Value, ExchangeError> {
    typed_reply(
        outcome_hip::exchange::envelope(status, bytes).map_err(|e| transport_error(nonce, e))?,
        nonce,
    )
}

pub(crate) fn unconfirmed(nonce: u64, reason: String) -> ExchangeError {
    ExchangeError::Unconfirmed { nonce, reason }
}

/// The metric label for a finished submission.
pub(crate) fn call_result<T>(result: &Result<T, ExchangeError>, timed_out: bool) -> CallResult {
    match result {
        Ok(_) => CallResult::Success,
        Err(ExchangeError::Rejected(_)) => CallResult::Rejected,
        Err(_) if timed_out => CallResult::Timeout,
        Err(_) => CallResult::Failed,
    }
}

/// The observer kind for a deployer action: its operation, so register and settle differ.
#[cfg(feature = "deployer")]
pub(crate) fn deploy_kind(action: &OutcomeDeploy) -> &'static str {
    action.operation.name()
}

/// The observer kind for a venue activation.
#[cfg(feature = "deployer")]
pub(crate) const ACTIVATION_KIND: &str = "activateOutcomeDeployer";

/// Synchronous exchange client. Signed requests are never automatically retried.
/// Cloning is cheap and shares the connection pool.
#[derive(Debug, Clone)]
pub struct ExchangeClient {
    pub(crate) builder: Option<crate::trading::BuilderFee>,
    http: Transport,
    chain: Chain,
    hook: Hook,
}

impl ExchangeClient {
    /// Use the official exchange URL for this network.
    /// # Errors
    /// Returns an error if the HTTP transport cannot be initialized.
    pub fn new(chain: Chain) -> Result<Self, ExchangeError> {
        Self::with_endpoint(chain, network::exchange_url(chain))
    }

    /// Use an explicit trusted exchange URL and signing network.
    /// # Errors
    /// Returns an error if the HTTP transport cannot be initialized.
    pub fn with_endpoint(chain: Chain, endpoint: impl Into<String>) -> Result<Self, ExchangeError> {
        Ok(Self {
            builder: Some(crate::trading::BuilderFee::outcome(chain)),
            http: Transport::new(endpoint, TIMEOUT).map_err(ExchangeError::Setup)?,
            chain,
            hook: Hook::default(),
        })
    }

    /// Replace the default 15-second timeout. It bounds connecting and the headers, and
    /// reading stops once it has passed, so a submission takes at most twice this long.
    /// # Errors
    /// Returns an error if the HTTP transport cannot be rebuilt.
    pub fn with_timeout(mut self, timeout: Duration) -> Result<Self, ExchangeError> {
        self.http = self
            .http
            .with_timeout(timeout)
            .map_err(ExchangeError::Setup)?;
        Ok(self)
    }

    /// The network this client signs for. Use it to compute the digest a custody signer
    /// signs before `submit_signed`.
    #[must_use]
    pub const fn chain(&self) -> Chain {
        self.chain
    }

    /// Report every submission to `observer`, for metrics or tracing.
    #[must_use]
    pub fn with_observer(mut self, observer: Arc<dyn Observer>) -> Self {
        self.hook = Hook::new(observer);
        self
    }

    /// Revalidate a deployer action, sign its digest, verify the expected signer and POST once.
    /// The caller allocates the nonce and can supply a hardware or remote signer.
    /// Returns the exchange's response payload.
    /// # Errors
    /// See [`ExchangeError`]. An unconfirmed write may already have taken effect.
    #[cfg(feature = "deployer")]
    pub fn submit(
        &self,
        action: &OutcomeDeploy,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, SignerError>,
    ) -> Result<Value, ExchangeError> {
        action.revalidate()?;
        self.send_then(
            deploy_kind(action),
            action,
            context,
            signer,
            sign,
            |reply| typed_reply(reply, context.nonce),
        )
    }

    /// Submit a deployer action whose signature was produced earlier, for example by a
    /// custody signer in a separate approval step. The signature must recover to `signer`
    /// over this action, nonce and network, or nothing is sent.
    /// # Errors
    /// See [`ExchangeError`]. An unconfirmed write may already have taken effect.
    #[cfg(feature = "deployer")]
    pub fn submit_signed(
        &self,
        action: &OutcomeDeploy,
        context: Context,
        signer: Address,
        signature: Signature,
    ) -> Result<Value, ExchangeError> {
        self.submit(action, context, signer, move |_| Ok(signature))
    }

    /// Sign and submit a venue activation or deactivation.
    /// # Errors
    /// See [`ExchangeError`].
    #[cfg(feature = "deployer")]
    pub fn submit_activation(
        &self,
        action: &DeployerActivation,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, SignerError>,
    ) -> Result<Value, ExchangeError> {
        self.send_then(ACTIVATION_KIND, action, context, signer, sign, |reply| {
            typed_reply(reply, context.nonce)
        })
    }

    /// Signs, POSTs once, then lets `interpret` check the accepted reply. The observer sees
    /// the final result, so a reply that fails interpretation is not counted as a success.
    pub(crate) fn send_then<A: Serialize, T>(
        &self,
        kind: &str,
        action: &A,
        context: Context,
        signer: Address,
        sign: impl FnOnce(B256) -> Result<Signature, SignerError>,
        interpret: impl FnOnce(Option<Value>) -> Result<T, ExchangeError>,
    ) -> Result<T, ExchangeError> {
        let digest = l1_action_digest(action, context, self.chain)?;
        let signature = sign(digest).map_err(ExchangeError::Signer)?;
        let request = SignedRequest::l1(action, context, self.chain, signer, &signature)?;
        self.post_then(kind, &request, context.nonce, interpret)
    }

    /// Approve a builder fee ceiling in tenths of a basis point using the master wallet.
    /// Zero revokes approval. Reconcile uncertain submissions with `InfoClient::max_builder_fee`.
    /// # Errors
    /// Returns signer, exchange rejection or unconfirmed submission errors.
    pub fn approve_builder_fee(
        &self,
        builder: Address,
        max_fee: u32,
        nonce: u64,
        owner: Address,
        sign: impl FnOnce(B256) -> Result<Signature, Box<dyn std::error::Error + Send + Sync>>,
    ) -> Result<(), ExchangeError> {
        let rate = if max_fee.is_multiple_of(1000) {
            format!("{}%", max_fee / 1000)
        } else {
            let percent = format!("{}.{:03}", max_fee / 1000, max_fee % 1000);
            format!("{}%", percent.trim_end_matches('0'))
        };
        let digest = outcome_hip::signing::builder_fee_digest(self.chain, builder, &rate, nonce);
        let signature = sign(digest).map_err(ExchangeError::Signer)?;
        let request = BuilderApproval::new(self.chain, builder, &rate, nonce, owner, &signature)?;
        self.post_then("approveBuilderFee", &request, nonce, |reply| {
            if reply
                .as_ref()
                .is_none_or(|v| v["type"] == "default" && v.get("data").is_none())
            {
                Ok(())
            } else {
                Err(ExchangeError::Unconfirmed {
                    nonce,
                    reason: "unexpected builder approval acknowledgement".into(),
                })
            }
        })
    }

    fn post_then<T>(
        &self,
        kind: &str,
        request: &impl Envelope,
        nonce: u64,
        interpret: impl FnOnce(Option<Value>) -> Result<T, ExchangeError>,
    ) -> Result<T, ExchangeError> {
        let started = Instant::now();
        let result = self.http.post(request);
        let timed_out = matches!(result, Err(Failure::Timeout(_)));
        let result = result
            .map_err(|e| transport_error(nonce, e))
            .and_then(interpret);
        self.hook.emit(
            Endpoint::Exchange,
            kind,
            call_result(&result, timed_out),
            started.elapsed(),
        );
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "deployer")]
    use serde_json::json;

    #[test]
    #[cfg(feature = "deployer")]
    fn deploy_acceptance_reads_typed_identity_only_when_valid() {
        assert_eq!(
            assignment(&json!({"type":"outcomeDeploy","data":{"outcome":16638}})),
            DeployAcceptance::Assigned(16638)
        );
        assert_eq!(
            assignment(&json!({"type":"default"})),
            DeployAcceptance::Unassigned
        );
        assert_eq!(
            assignment(&json!({"type":"outcomeDeploy","data":{"outcome":"1"}})),
            DeployAcceptance::Unassigned
        );
        assert_eq!(
            assignment(&json!({"type":"outcomeDeploy","data":{"outcome":0}})),
            DeployAcceptance::Unassigned
        );
        assert_eq!(
            assignment(&json!({"type":"outcomeDeploy"})),
            DeployAcceptance::Unassigned
        );
        assert_eq!(
            assignment(&json!({"type":"outcomeDeploy","data":{"outcome":16638.0}})),
            DeployAcceptance::Unassigned
        );
    }

    #[test]
    fn classify_separates_rejection_from_unconfirmed() {
        assert!(
            classify(
                StatusCode::OK,
                br#"{"status":"ok","response":{"type":"default"}}"#,
                1
            )
            .is_ok()
        );
        assert!(matches!(
            classify(StatusCode::OK, br#"{"status":"err","response":"bad"}"#, 1),
            Err(ExchangeError::Rejected(m)) if m == "bad"
        ));
        assert!(matches!(
            classify(StatusCode::BAD_REQUEST, b"not json", 1),
            Err(ExchangeError::Unconfirmed { nonce: 1, .. })
        ));
        assert!(matches!(
            classify(StatusCode::INTERNAL_SERVER_ERROR, b"", 2),
            Err(ExchangeError::Unconfirmed { nonce: 2, .. })
        ));
        for body in [
            &br#"{"status":"ok","response":null}"#[..],
            br#"{"status":"ok","response":{}}"#,
            b"{}",
        ] {
            assert!(
                matches!(
                    classify(StatusCode::OK, body, 5),
                    Err(ExchangeError::Unconfirmed { nonce: 5, .. })
                ),
                "an ok reply without a type is not a success"
            );
        }
        let ok = br#"{"status":"ok","response":{"type":"default"}}"#;
        for status in [StatusCode::BAD_GATEWAY, StatusCode::TOO_MANY_REQUESTS] {
            assert!(matches!(
                classify(status, ok, 6),
                Err(ExchangeError::Unconfirmed { nonce: 6, .. })
            ));
        }
        assert!(matches!(
            classify(
                StatusCode::OK,
                br#"{"status":"ok","response":{"type":"order","data":{"statuses":[{"error":{"code":7}}]}}}"#,
                8
            ),
            Err(ExchangeError::Rejected(m)) if m == r#"{"code":7}"#
        ));
        let err = br#"{"status":"err","response":"x"}"#;
        for status in [StatusCode::from_u16(499).unwrap(), StatusCode::FOUND] {
            assert!(matches!(
                classify(status, err, 7),
                Err(ExchangeError::Unconfirmed { nonce: 7, .. })
            ));
        }
        let err = br#"{"status":"err","response":"bad"}"#;
        assert!(matches!(
            classify(StatusCode::BAD_REQUEST, err, 3),
            Err(ExchangeError::Rejected(_))
        ));
        for status in [
            StatusCode::BAD_GATEWAY,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::REQUEST_TIMEOUT,
        ] {
            assert!(matches!(
                classify(status, err, 4),
                Err(ExchangeError::Unconfirmed { nonce: 4, .. })
            ));
        }
    }
}
