//! Shared Hyperliquid protocol primitives and optional transports.
//!
//! Use [`signing`] for offline L1 and wallet digests and nonce management. Enable
//! `verification` to recover signers or `local-signer` to sign with an in-process key.
//! `http` adds public info reads, `http` with `verification` adds verified exchange
//! submissions, `async` adds async HTTP, and `ws` adds reconnecting streams. [`price`]
//! formats perp prices the exchange accepts.
#[cfg(all(feature = "http", feature = "verification"))]
pub mod exchange;
#[cfg(feature = "http")]
pub mod info;
pub mod market_data;
pub mod network;
pub mod price;
#[cfg(feature = "local-signer")]
pub mod signer;
pub mod signing;
#[cfg(any(feature = "http", feature = "ws"))]
mod tls;
#[cfg(feature = "ws")]
pub mod ws;
