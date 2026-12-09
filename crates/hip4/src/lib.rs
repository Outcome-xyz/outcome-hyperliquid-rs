//! Read HIP-4 markets and accounts, trade outcome shares, and administer venues.
//! Blocking HTTP is enabled by default. This public read needs no wallet.
//!
//! ```no_run
//! # #[cfg(feature = "http")]
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use outcome_hip4::read::InfoClient;
//!
//! let info = InfoClient::new(outcome_hip4::network::MAINNET_INFO_URL)?;
//! for market in info.outcome_meta()?.outcomes {
//!     println!("{} {}", market.outcome, market.name);
//! }
//! # Ok(())
//! # }
//! # #[cfg(not(feature = "http"))] fn main() {}
//! ```
//!
//! Use `ExchangeClient` for retail orders and share conversions. Enable `ws` for
//! live market data or `deployer` for registration and settlement. `async` adds
//! async reads and, with `deployer`, async deployer submissions. `rewards` adds
//! the public payout service. With default features disabled, [`actions`] and market
//! decoding remain available offline; add `templates` for `events` discovery, template
//! parsing and keyword or stamp decoding, which read dates through `time`.

#[cfg(feature = "templates")]
pub mod events;
mod markets;
#[cfg(feature = "templates")]
mod templates;

/// Optional public read-only HTTP clients and wire responses.
#[cfg(feature = "http")]
pub mod read;

pub use markets::{
    Classified, DeployerEntry, Outcome, OutcomeMeta, Question, QuestionGroup, RoleCounts, SideSpec,
    classify,
};
#[cfg(feature = "templates")]
pub use templates::*;

#[cfg(feature = "local-signer")]
pub use outcome_hip::signer;
pub use outcome_hip::{network, price, signing};
pub mod actions;
#[cfg(feature = "deployer")]
pub mod deployer;
#[cfg(feature = "http")]
mod exchange;
#[cfg(all(feature = "async", feature = "deployer"))]
pub use exchange::AsyncExchangeClient;
#[cfg(all(feature = "http", feature = "deployer"))]
pub use exchange::{DeployAcceptance, deploy_acceptance, may_send};
#[cfg(feature = "http")]
pub use exchange::{ExchangeClient, ExchangeError, SignerError};
#[cfg(all(feature = "http", feature = "ws"))]
pub mod chart;
pub mod market_data;
#[cfg(feature = "rewards")]
pub mod rewards;
#[cfg(feature = "http")]
pub mod trading;
#[cfg(feature = "ws")]
pub mod ws;
