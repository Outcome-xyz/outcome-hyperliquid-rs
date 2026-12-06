//! Public market data subscriptions over one WebSocket.
use std::{collections::BTreeSet, time::Duration};

use futures_util::{SinkExt, StreamExt};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    net::TcpStream,
    time::{Instant, sleep_until, timeout},
};
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
const IO_TIMEOUT: Duration = Duration::from_secs(10);

/// Errors are surfaced to the caller. After a disconnect, the next read reconnects.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Connection closed or failed, including timeout.
    #[error("market stream disconnected: {0}")]
    Disconnected(String),
    /// Exchange rejected a subscription or sent malformed data.
    #[error("market stream protocol error: {0}")]
    Protocol(String),
    /// A frame did not match the published JSON schema.
    #[error("market stream decoding error: {0}")]
    Decode(#[from] serde_json::Error),
    /// Subscribe to at least one feed before reading.
    #[error("no active subscriptions")]
    Empty,
}

/// Async, pull-driven client. A subscription is unique by feed and coin.
/// Dropping the client closes its connection; no background tasks survive it.
pub struct Session<S> {
    endpoint: String,
    feeds: BTreeSet<S>,
    socket: Option<Socket>,
    retry_at: Instant,
    delay: Duration,
}

impl<S: Ord + Clone + Serialize> Session<S> {
    /// Construct a disconnected client for a public WebSocket URL.
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            feeds: BTreeSet::new(),
            socket: None,
            retry_at: Instant::now(),
            delay: Duration::from_millis(250),
        }
    }

    /// Subscribe idempotently. A disconnected client sends all requested feeds on its next read.
    /// # Errors
    /// If a socket write fails the desired subscription is retained for reconnect.
    pub async fn subscribe(&mut self, feed: S) -> Result<(), Error> {
        if !self.feeds.contains(&feed) {
            self.feeds.insert(feed.clone());
            self.update("subscribe", &feed).await?;
        }
        Ok(())
    }

    /// Stop delivering a feed, including messages already in flight.
    /// # Errors
    /// A failed socket write closes that connection. Reconnect excludes the removed feed.
    pub async fn unsubscribe(&mut self, feed: &S) -> Result<(), Error> {
        if self.feeds.remove(feed) {
            self.update("unsubscribe", feed).await?;
        }
        Ok(())
    }

    async fn update(&mut self, method: &str, feed: &S) -> Result<(), Error> {
        if let Some(mut socket) = self.socket.take() {
            send(&mut socket, json!({"method":method, "subscription":feed})).await?;
            self.socket = Some(socket);
        }
        Ok(())
    }

    async fn connect(&mut self) -> Result<(), Error> {
        sleep_until(self.retry_at).await;
        // Set the retry deadline before I/O, including failed opening handshakes.
        self.retry_at = Instant::now() + self.delay;
        self.delay = (self.delay * 2).min(Duration::from_secs(8));
        let config = WebSocketConfig::default()
            .max_message_size(Some(2 << 20))
            .max_frame_size(Some(2 << 20));
        let (mut socket, _) = timeout(
            IO_TIMEOUT,
            connect_async_tls_with_config(
                &self.endpoint,
                Some(config),
                true,
                Some(Connector::Rustls(std::sync::Arc::new(
                    crate::tls::client_config(),
                ))),
            ),
        )
        .await
        .map_err(disconnected)?
        .map_err(disconnected)?;
        for feed in &self.feeds {
            send(
                &mut socket,
                json!({"method":"subscribe", "subscription":feed}),
            )
            .await?;
        }
        self.socket = Some(socket);
        Ok(())
    }

    /// Read the next session boundary or data event. Continue polling after a disconnect
    /// to reconnect with capped backoff and restore the current subscriptions.
    /// # Errors
    /// Reports transport interruptions, server errors, malformed data or an empty feed set.
    pub async fn next_event(&mut self) -> Result<Frame, Error> {
        if self.feeds.is_empty() {
            return Err(Error::Empty);
        }
        loop {
            let Some(socket) = self.socket.as_mut() else {
                self.connect().await?;
                return Ok(Frame::Connected);
            };
            let result = read_message(socket).await;
            let msg = match result {
                Ok(msg) => msg,
                Err(err) => {
                    self.socket = None;
                    return Err(err);
                }
            };
            let Message::Text(text) = msg else { continue };
            let MessageBody { channel, data } = serde_json::from_str(&text)?;
            if channel == "error" {
                return Err(Error::Protocol(data.to_string()));
            }
            self.delay = Duration::from_millis(250);
            return Ok(Frame::Data { channel, data });
        }
    }
}
fn disconnected(e: impl std::fmt::Display) -> Error {
    Error::Disconnected(e.to_string())
}

async fn send(socket: &mut Socket, msg: Value) -> Result<(), Error> {
    timeout(IO_TIMEOUT, socket.send(Message::text(msg.to_string())))
        .await
        .map_err(disconnected)?
        .map_err(disconnected)
}

async fn read_message(socket: &mut Socket) -> Result<Message, Error> {
    let next = if let Ok(next) = timeout(Duration::from_secs(30), socket.next()).await {
        next
    } else {
        send(socket, json!({"method":"ping"})).await?;
        timeout(IO_TIMEOUT, socket.next())
            .await
            .map_err(disconnected)?
    };
    match next {
        None | Some(Ok(Message::Close(_))) => Err(disconnected("peer closed connection")),
        Some(result) => result.map_err(disconnected),
    }
}
#[derive(Deserialize)]
struct MessageBody {
    channel: String,
    #[serde(default)]
    data: Value,
}

/// Session boundary or a message tagged with the exchange channel.
pub enum Frame {
    /// Subscriptions have been replayed on a new connection.
    Connected,
    /// Published message.
    Data {
        /// Exchange channel.
        channel: String,
        /// Channel-specific payload.
        data: Value,
    },
}
