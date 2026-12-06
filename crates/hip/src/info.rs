//! Bounded Hyperliquid info transport, with one observation per decoded response.
pub mod body;
mod observe;
use crate::market_data::{Book, Candle, Trade};
use observe::read_result;
pub use observe::{Call, CallResult, Endpoint, Hook, Observer};
use reqwest::blocking::Client;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
const DEFAULT_RESPONSE_LIMIT: u64 = 8 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);

/// Read transport/protocol failure. HTTP status remains available on the source.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The call ran past its timeout, before or after the headers arrived. Every timeout,
    /// blocking or async, is reported here and never as [`Error::Http`].
    #[error("request timed out")]
    Timeout,
    /// Request, HTTP status, or response decoding failed.
    #[error(transparent)]
    Http(reqwest::Error),
    /// The response does not have the required protocol shape.
    #[error("invalid response: {0}")]
    Protocol(String),
    /// Wire JSON decoding failed.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else {
            Self::Http(error)
        }
    }
}

/// Synchronous read client with a finite timeout and no automatic retries.
/// Calling from async code requires a blocking task, or `AsyncInfoClient` with the
/// `async` feature.
#[derive(Debug, Clone)]
pub struct InfoClient {
    client: Client,
    endpoint: String,
    max_response_bytes: u64,
    timeout: Duration,
    hook: Hook,
}

impl InfoClient {
    /// Create a client for an `/info` URL. Only read request variants are exposed.
    /// # Errors
    /// Returns a transport error if TLS/client setup fails.
    pub fn new(endpoint: impl Into<String>) -> Result<Self, Error> {
        Ok(Self {
            client: client(TIMEOUT)?,
            endpoint: endpoint.into(),
            max_response_bytes: DEFAULT_RESPONSE_LIMIT,
            timeout: TIMEOUT,
            hook: Hook::default(),
        })
    }

    /// Set a hard response-body limit. Defaults to 8 MiB; oversized reads fail.
    #[must_use]
    pub fn with_response_limit(mut self, max_bytes: u64) -> Self {
        self.max_response_bytes = max_bytes;
        self
    }

    /// Replace the default 15-second timeout. It bounds connecting and the headers, and
    /// reading stops once it has passed, so a call takes at most twice this long.
    /// # Errors
    /// Returns a transport error if the client cannot be rebuilt.
    pub fn with_timeout(mut self, timeout: Duration) -> Result<Self, Error> {
        self.client = client(timeout)?;
        self.timeout = timeout;
        Ok(self)
    }

    /// Report every call to `observer`, for metrics or tracing.
    #[must_use]
    pub fn with_observer(mut self, observer: Arc<dyn Observer>) -> Self {
        self.hook = Hook::new(observer);
        self
    }

    /// Post a read request and include product-specific decoding in the observation.
    /// # Errors
    /// Returns transport, size-limit and response decoding errors.
    pub fn read<T>(
        &self,
        payload: &Value,
        decode: impl FnOnce(Value) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let started = Instant::now();
        let kind = payload["type"]
            .as_str()
            .ok_or_else(|| Error::Protocol("missing info request type".into()))?;
        let result = self.send(payload).and_then(decode);
        self.hook.emit(
            Endpoint::Info,
            kind,
            read_result(&result),
            started.elapsed(),
        );
        result
    }

    /// Fetch an L2 book for an exchange coin.
    /// # Errors
    /// Returns transport, decoding or instrument mismatch errors.
    pub fn book(&self, coin: &str) -> Result<Option<Book>, Error> {
        self.read(&json!({"type":"l2Book","coin":coin}), |value| {
            decode_book(value, coin)
        })
    }

    /// Read mids from one perp DEX (use the empty name for the default DEX).
    /// # Errors
    /// Returns transport or decoding errors.
    pub fn dex_mids(&self, dex: &str) -> Result<std::collections::HashMap<String, String>, Error> {
        self.read(&json!({"type":"allMids","dex":dex}), |v| {
            Ok(serde_json::from_value(v)?)
        })
    }

    /// Read recent trades for one instrument.
    /// # Errors
    /// Returns transport or instrument mismatch errors.
    pub fn trades(&self, coin: &str) -> Result<Vec<Trade>, Error> {
        self.read(&json!({"type":"recentTrades","coin":coin}), |v| {
            decode_trades(v, coin)
        })
    }
    /// Read JSON from a public GET endpoint using the configured timeout and size limit.
    /// # Errors
    /// Returns transport and decoding errors.
    pub fn get<T: DeserializeOwned>(&self, url: &str) -> Result<T, Error> {
        let deadline = Instant::now() + self.timeout;
        decode(
            self.client.get(url).send()?.error_for_status()?,
            self.max_response_bytes,
            deadline,
        )
    }
    fn send(&self, payload: &serde_json::Value) -> Result<serde_json::Value, Error> {
        let deadline = Instant::now() + self.timeout;
        let response = self
            .client
            .post(&self.endpoint)
            .json(payload)
            .send()?
            .error_for_status()?;
        decode(response, self.max_response_bytes, deadline)
    }

    /// Fetch exchange candles for an arbitrary instrument, including perpetuals.
    /// # Errors
    /// Returns exchange, bounds, or instrument/interval mismatch errors.
    pub fn candle_snapshot(
        &self,
        coin: &str,
        interval: &str,
        start: u64,
        end: u64,
    ) -> Result<Vec<Candle>, Error> {
        if start > end {
            return Err(Error::Protocol("start time exceeds end time".into()));
        }
        let request = json!({
            "type": "candleSnapshot",
            "req": { "coin": coin, "interval": interval, "startTime": start, "endTime": end }
        });
        let candles: Vec<Candle> = self.read(&request, |v| Ok(serde_json::from_value(v)?))?;
        if candles
            .iter()
            .any(|c| c.coin != coin || c.interval != interval)
        {
            return Err(Error::Protocol(
                "candle response instrument or interval mismatch".into(),
            ));
        }
        Ok(candles)
    }
}
/// Async read client with a finite timeout and no automatic retries.
/// Shares every request type and response contract with [`InfoClient`].
#[cfg(feature = "async")]
#[derive(Debug, Clone)]
pub struct AsyncInfoClient {
    client: reqwest::Client,
    endpoint: String,
    max_response_bytes: u64,
    hook: Hook,
}

#[cfg(feature = "async")]
impl AsyncInfoClient {
    /// Create a client for an `/info` URL.
    /// # Errors
    /// Returns a transport error if TLS/client setup fails.
    pub fn new(endpoint: impl Into<String>) -> Result<Self, Error> {
        Ok(Self {
            client: async_client(TIMEOUT)?,
            endpoint: endpoint.into(),
            max_response_bytes: DEFAULT_RESPONSE_LIMIT,
            hook: Hook::default(),
        })
    }

    /// Set a hard response-body limit. Defaults to 8 MiB; oversized reads fail.
    #[must_use]
    pub fn with_response_limit(mut self, max_bytes: u64) -> Self {
        self.max_response_bytes = max_bytes;
        self
    }

    /// Replace the default 15-second timeout, which covers connecting through reading the
    /// whole response.
    /// # Errors
    /// Returns a transport error if the client cannot be rebuilt.
    pub fn with_timeout(mut self, timeout: Duration) -> Result<Self, Error> {
        self.client = async_client(timeout)?;
        Ok(self)
    }

    /// Report every call to `observer`, for metrics or tracing.
    #[must_use]
    pub fn with_observer(mut self, observer: Arc<dyn Observer>) -> Self {
        self.hook = Hook::new(observer);
        self
    }

    /// Post a read request and include product-specific decoding in the observation.
    /// # Errors
    /// Returns transport, size-limit and response decoding errors.
    pub async fn read<T>(
        &self,
        payload: &Value,
        decode: impl FnOnce(Value) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let started = Instant::now();
        let kind = payload["type"]
            .as_str()
            .ok_or_else(|| Error::Protocol("missing info request type".into()))?;
        let result = self.send(payload).await.and_then(decode);
        self.hook.emit(
            Endpoint::Info,
            kind,
            read_result(&result),
            started.elapsed(),
        );
        result
    }

    /// Fetch an L2 book for an exchange coin.
    /// # Errors
    /// Returns transport, decoding or instrument mismatch errors.
    pub async fn book(&self, coin: &str) -> Result<Option<Book>, Error> {
        self.read(&json!({"type":"l2Book","coin":coin}), |value| {
            decode_book(value, coin)
        })
        .await
    }

    /// Read mids from one perp DEX (use the empty name for the default DEX).
    /// # Errors
    /// Returns transport or decoding errors.
    pub async fn dex_mids(
        &self,
        dex: &str,
    ) -> Result<std::collections::HashMap<String, String>, Error> {
        self.read(&json!({"type":"allMids","dex":dex}), |v| {
            Ok(serde_json::from_value(v)?)
        })
        .await
    }

    /// Read recent trades for one instrument.
    /// # Errors
    /// Returns transport or instrument mismatch errors.
    pub async fn trades(&self, coin: &str) -> Result<Vec<Trade>, Error> {
        self.read(&json!({"type":"recentTrades","coin":coin}), |v| {
            decode_trades(v, coin)
        })
        .await
    }
    async fn send(&self, payload: &Value) -> Result<Value, Error> {
        let mut response = self
            .client
            .post(&self.endpoint)
            .json(payload)
            .send()
            .await?
            .error_for_status()?;
        if response
            .content_length()
            .is_some_and(|n| n > self.max_response_bytes)
        {
            return Err(Error::Protocol("response exceeds byte limit".into()));
        }
        match body::read_capped_async(&mut response, self.max_response_bytes).await? {
            Some(bytes) => parse_limited(&bytes, self.max_response_bytes),
            None => Err(Error::Protocol("response exceeds byte limit".into())),
        }
    }
}
#[cfg(feature = "async")]
fn async_client(timeout: Duration) -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .use_preconfigured_tls(crate::tls::client_config())
        .build()
}
fn client(timeout: Duration) -> Result<Client, reqwest::Error> {
    Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .use_preconfigured_tls(crate::tls::client_config())
        .build()
}

fn decode<T: DeserializeOwned>(
    response: reqwest::blocking::Response,
    max_bytes: u64,
    deadline: Instant,
) -> Result<T, Error> {
    if response.content_length().is_some_and(|n| n > max_bytes) {
        return Err(Error::Protocol("response exceeds byte limit".into()));
    }
    let expected = response.content_length();
    match body::read_capped(response, max_bytes, deadline, expected) {
        Ok(bytes) => parse_limited(&bytes, max_bytes),
        Err(body::BodyFailure::TooLarge) => {
            Err(Error::Protocol("response exceeds byte limit".into()))
        }
        Err(body::BodyFailure::Timeout) => Err(Error::Timeout),
        Err(body::BodyFailure::Transport(error)) => Err(body_error(error)),
    }
}

/// Keeps the transport error behind a failed blocking body read.
fn body_error(error: std::io::Error) -> Error {
    let transport = error
        .into_inner()
        .and_then(|inner| inner.downcast::<reqwest::Error>().ok());
    match transport {
        Some(error) => Error::from(*error),
        None => Error::Protocol("response body read failed".into()),
    }
}

pub(crate) fn parse_limited<T: DeserializeOwned>(bytes: &[u8], max_bytes: u64) -> Result<T, Error> {
    if bytes.len() as u64 > max_bytes {
        return Err(Error::Protocol("response exceeds byte limit".into()));
    }
    Ok(serde_json::from_slice(bytes)?)
}

/// Decode a book and verify the requested coin.
/// # Errors
/// Returns an error for a malformed response or a mismatched coin.
pub fn decode_book(value: Value, coin: &str) -> Result<Option<Book>, Error> {
    let book: Option<Book> = serde_json::from_value(value)?;
    if book.as_ref().is_some_and(|b| b.coin != coin) {
        return Err(Error::Protocol("book coin differs from request".into()));
    }
    Ok(book)
}
/// Decode trade samples and verify the requested coin.
/// # Errors
/// Returns an error for a malformed response or a mismatched coin.
pub fn decode_trades(value: Value, coin: &str) -> Result<Vec<Trade>, Error> {
    let trades: Vec<Trade> = serde_json::from_value(value)?;
    if trades.iter().any(|t| t.coin != coin) {
        return Err(Error::Protocol("trade coin differs from request".into()));
    }
    Ok(trades)
}
