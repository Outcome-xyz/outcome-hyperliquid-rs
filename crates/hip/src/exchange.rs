//! Verified signed exchange envelopes and single-attempt HTTP submission.
use crate::info::body::{BodyFailure, read_capped};
use crate::signing::{self, Chain, Context, LowerAddress, Signature, l1_action_digest};
use alloy_primitives::{Address, B256};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{Duration, Instant};

const LIMIT: u64 = 1024 * 1024;
/// Outcome of an unsuccessful transport attempt.
#[derive(Debug, thiserror::Error)]
pub enum Failure {
    /// The request could not be built or the connection never opened.
    #[error("{0}")]
    NotSent(String),
    /// The exchange explicitly refused the submission.
    #[error("{0}")]
    Rejected(String),
    /// Reconcile before resubmitting.
    #[error("{0}")]
    Unconfirmed(String),
    /// The submission timed out and may have landed.
    #[error("{0}")]
    Timeout(String),
}

fn send_failure(e: &reqwest::Error) -> Failure {
    if e.is_timeout() {
        Failure::Timeout(e.to_string())
    } else if e.is_connect() || e.is_builder() {
        Failure::NotSent(e.to_string())
    } else {
        Failure::Unconfirmed(e.to_string())
    }
}

/// Wire envelope carrying a verified signature. Constructors bind the signature
/// to the action, network and nonce before submission.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedRequest<'a, A> {
    action: &'a A,
    nonce: u64,
    signature: Signature,
    vault_address: Option<LowerAddress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_after: Option<u64>,
}

impl<'a, A: Serialize> SignedRequest<'a, A> {
    /// Verify a presigned L1 action and retain its exchange context.
    /// # Errors
    /// Returns encoding or signer mismatch errors.
    pub fn l1(
        action: &'a A,
        context: Context,
        chain: Chain,
        signer: Address,
        signature: &Signature,
    ) -> signing::Result<Self> {
        let digest = l1_action_digest(action, context, chain)?;
        Ok(Self {
            action,
            nonce: context.nonce,
            signature: verified_signature(digest, signer, signature)?,
            vault_address: context.vault.map(LowerAddress),
            expires_after: context.expires_after,
        })
    }
}

/// A verified master-wallet builder fee approval.
#[derive(Serialize)]
pub struct BuilderApproval {
    action: Value,
    nonce: u64,
    signature: Signature,
}

impl BuilderApproval {
    /// Verify an approval or revocation before transmitting it.
    /// # Errors
    /// Returns an error if the signature fails verification.
    pub fn new(
        chain: Chain,
        builder: Address,
        rate: &str,
        nonce: u64,
        owner: Address,
        signature: &Signature,
    ) -> signing::Result<Self> {
        let digest = signing::builder_fee_digest(chain, builder, rate, nonce);
        let signature = verified_signature(digest, owner, signature)?;
        let action = serde_json::json!({"type":"approveBuilderFee","signatureChainId":chain.signature_chain_id(),
          "hyperliquidChain":chain.name(),"maxFeeRate":rate,"builder":LowerAddress(builder),"nonce":nonce});
        Ok(Self {
            action,
            nonce,
            signature,
        })
    }
}

mod sealed {
    pub trait Envelope {}
}
/// Only verified SDK envelopes can be posted by the shared transport.
pub trait Envelope: sealed::Envelope + Serialize {}
impl<A: Serialize> sealed::Envelope for SignedRequest<'_, A> {}
impl<A: Serialize> Envelope for SignedRequest<'_, A> {}
impl sealed::Envelope for BuilderApproval {}
impl Envelope for BuilderApproval {}

fn verified_signature(
    digest: B256,
    signer: Address,
    signature: &Signature,
) -> signing::Result<Signature> {
    let (r, s, odd) = signature.scalars()?;
    let signature = Signature::from_parts(
        &r.to_be_bytes::<32>(),
        &s.to_be_bytes::<32>(),
        u8::from(odd),
    )?;
    signature.verify(digest, signer)?;
    Ok(signature)
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
enum Reply {
    Ok { response: Option<Value> },
    Err { response: Rejection },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Rejection {
    Message(String),
    Detail { error: String },
}

/// Decode the envelope before each operation interprets its own acknowledgement.
/// # Errors
/// Rejects ambiguous HTTP replies and explicit exchange rejections.
pub fn envelope(status: StatusCode, bytes: &[u8]) -> Result<Option<Value>, Failure> {
    if bytes.len() as u64 > LIMIT {
        return Err(Failure::Unconfirmed("response exceeds 1 MiB".into()));
    }
    match serde_json::from_slice::<Reply>(bytes) {
        Ok(Reply::Ok { response }) if status.is_success() => Ok(response),
        Ok(Reply::Err {
            response: Rejection::Message(message) | Rejection::Detail { error: message },
        }) if status.is_success()
            || (status.is_client_error() && !matches!(status.as_u16(), 408 | 429 | 499)) =>
        {
            Err(Failure::Rejected(message))
        }
        _ => Err(Failure::Unconfirmed(format!(
            "unexpected exchange response (HTTP {status})"
        ))),
    }
}

/// Single-attempt exchange HTTP transport.
#[derive(Debug, Clone)]
pub struct Transport {
    client: reqwest::blocking::Client,
    endpoint: String,
    timeout: Duration,
}
impl Transport {
    /// Connect to a trusted exchange endpoint with the specified timeout.
    /// # Errors
    /// Returns a client setup error.
    pub fn new(endpoint: impl Into<String>, timeout: Duration) -> Result<Self, reqwest::Error> {
        let client = reqwest::blocking::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .use_preconfigured_tls(crate::tls::client_config())
            .build()?;
        Ok(Self {
            endpoint: endpoint.into(),
            client,
            timeout,
        })
    }
    /// Rebuild the transport with a different timeout.
    /// # Errors
    /// Returns a client setup error.
    pub fn with_timeout(self, timeout: Duration) -> Result<Self, reqwest::Error> {
        Self::new(self.endpoint, timeout)
    }
    /// Post one verified request and decode its outer envelope.
    /// # Errors
    /// Returns a transport failure or explicit exchange rejection.
    pub fn post(&self, request: &impl Envelope) -> Result<Option<Value>, Failure> {
        let started = Instant::now();
        let response = self
            .client
            .post(&self.endpoint)
            .json(request)
            .send()
            .map_err(|e| send_failure(&e))?;
        let status = response.status();
        let expected = response.content_length();
        let bytes = read_capped(response, LIMIT, started + self.timeout, expected).map_err(
            |e| match e {
                BodyFailure::TooLarge => Failure::Unconfirmed("response exceeds 1 MiB".into()),
                BodyFailure::Timeout => Failure::Timeout("response body timed out".into()),
                BodyFailure::Transport(err) => Failure::Unconfirmed(err.to_string()),
            },
        )?;
        envelope(status, &bytes)
    }
}
/// Single-attempt exchange HTTP transport.
#[cfg(feature = "async")]
#[derive(Debug, Clone)]
pub struct AsyncTransport {
    client: reqwest::Client,
    endpoint: String,
}
#[cfg(feature = "async")]
impl AsyncTransport {
    /// Connect to a trusted exchange endpoint with the specified timeout.
    /// # Errors
    /// Returns a client setup error.
    pub fn new(endpoint: impl Into<String>, timeout: Duration) -> Result<Self, reqwest::Error> {
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .use_preconfigured_tls(crate::tls::client_config())
            .build()?;
        Ok(Self {
            endpoint: endpoint.into(),
            client,
        })
    }
    /// Rebuild the transport with a different timeout.
    /// # Errors
    /// Returns a client setup error.
    pub fn with_timeout(self, timeout: Duration) -> Result<Self, reqwest::Error> {
        Self::new(self.endpoint, timeout)
    }
    /// Post one verified request and decode its outer envelope.
    /// # Errors
    /// Returns a transport failure or explicit exchange rejection.
    pub async fn post(&self, request: &impl Envelope) -> Result<Option<Value>, Failure> {
        let mut response = self
            .client
            .post(&self.endpoint)
            .json(request)
            .send()
            .await
            .map_err(|e| send_failure(&e))?;
        let status = response.status();
        let bytes = crate::info::body::read_capped_async(&mut response, LIMIT)
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    Failure::Timeout(e.to_string())
                } else {
                    Failure::Unconfirmed(e.to_string())
                }
            })?
            .ok_or_else(|| Failure::Unconfirmed("response exceeds 1 MiB".into()))?;
        envelope(status, &bytes)
    }
}
