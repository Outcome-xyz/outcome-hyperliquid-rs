<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Outcome-xyz/hip4/2b08a86c1c84cedb609056e0a38925f46b2be0f5/assets/outcome-icon-light.svg">
  <img src="https://raw.githubusercontent.com/Outcome-xyz/hip4/2b08a86c1c84cedb609056e0a38925f46b2be0f5/assets/outcome-icon-dark.svg" alt="Outcome" width="32" height="32">
</picture>

# outcome-hyperliquid-rs

[![CI status on main](https://github.com/Outcome-xyz/outcome-hyperliquid-rs/actions/workflows/ci.yml/badge.svg?branch=main&event=push)](https://github.com/Outcome-xyz/outcome-hyperliquid-rs/actions/workflows/ci.yml?query=branch%3Amain+event%3Apush)
[![Rust SDK line coverage](https://github.com/Outcome-xyz/outcome-hyperliquid-rs/blob/coverage-badge/coverage.svg?raw=true)](https://github.com/Outcome-xyz/outcome-hyperliquid-rs/actions/workflows/ci.yml?query=branch%3Amain+event%3Apush)
[![Security scans on main](https://github.com/Outcome-xyz/outcome-hyperliquid-rs/actions/workflows/security.yml/badge.svg?branch=main)](https://github.com/Outcome-xyz/outcome-hyperliquid-rs/actions/workflows/security.yml?query=branch%3Amain)
[![Mobile workflow status on main](https://github.com/Outcome-xyz/outcome-hyperliquid-rs/actions/workflows/mobile.yml/badge.svg?branch=main&event=push)](https://github.com/Outcome-xyz/outcome-hyperliquid-rs/actions/workflows/mobile.yml?query=branch%3Amain+event%3Apush)
[![Minimum Rust version 1.94.1](https://img.shields.io/badge/MSRV-1.94.1-blue)](Cargo.toml)
[![MIT license](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

Rust SDK for [Hyperliquid](https://app.hyperliquid.xyz), developed by [Outcome Labs](https://outcome.xyz).\
Discover, trade, deploy and settle [HIP-4 prediction markets](https://hyperliquid.gitbook.io/hyperliquid-docs/hyperliquid-improvement-proposals-hips/hip-4-outcome-markets).\
Discover [HIP-3 perpetuals](https://hyperliquid.gitbook.io/hyperliquid-docs/hyperliquid-improvement-proposals-hips/hip-3-builder-deployed-perpetuals) and read or stream their market data. HIP-3 support is read-only.

Swift and Kotlin apps can use the [HIP-4 mobile bindings](#mobile-bindings) to sign orders on-device.

## Crates and features

Most apps depend directly on `outcome-hip4` or `outcome-hip3`. Both use `outcome-hip` for shared protocol types and transports.

| Crate | Default build | Optional features |
| --- | --- | --- |
| [`outcome-hip`](crates/hip) | Offline primitives | `http` · public reads<br>`verification` · signer recovery<br>`async` · async HTTP<br>`ws` · market streams<br>`local-signer` · key signing |
| [`outcome-hip4`](crates/hip4) | `http`<br>`templates` | `ws` · market streams<br>`async` · async reads<br>`deployer` · venue admin<br>`rewards` · payouts<br>`local-signer` · key signing |
| [`outcome-hip3`](crates/hip3) | Blocking HTTP<br>Market data | `async` · async reads<br>`ws` · market streams<br>`verification` · signer recovery<br>`local-signer` · key signing |

In `outcome-hip`, enable both `http` and `verification` to submit signed requests.

In `outcome-hip4`, `http` enables blocking reads and trading, including signer verification and templates. For offline market decoding and order construction, set `default-features = false`. Add `templates` for template and event support, `verification` for signer recovery, or `deployer` for registration and settlement actions.

## Add to a Rust project

Use Rust 1.94.1 or later. For HIP-4 market reads, add this to your `Cargo.toml`:

```toml
[dependencies]
outcome-hip4 = "0.1.2"
```

Use `outcome-hip3 = "0.1.2"` for HIP-3 market data. Cargo pulls in `outcome-hip` for either crate. Add `outcome-hip = "0.1.2"` directly if you use the shared protocol or signing APIs on their own.

Both crates enable HTTP by default, which builds TLS with aws-lc-rs: the build compiles C, so it needs a C compiler. With `default-features = false` the crates work offline and link no TLS.

If your project uses Git dependencies, you can select the GitHub release tag:

```toml
[dependencies]
outcome-hip4 = { git = "https://github.com/Outcome-xyz/outcome-hyperliquid-rs", tag = "v0.1.2" }
```

## Mobile bindings

Swift and Kotlin apps can build and sign HIP-4 orders on-device. Use the bindings to format outcome prices, build single or batch orders, modify or cancel orders, and sign the resulting action with an approved agent key. For agent and builder-fee approvals and USDC withdrawals, the SDK prepares the action and digest for the owner’s wallet to sign.

Your app fetches markets and prices, stores the agent key, supplies a fresh nonce, submits the signed action to Hyperliquid, and tracks fills and balances. New orders include Outcome’s builder and the SDK sub-builder with a **0% builder fee** by default. See [builder and sub-builder codes](#builder-and-sub-builder-codes).

| Platform | What to use from the release |
| --- | --- |
| iOS 17+ · Swift | `OutcomeHip4FFI.xcframework.zip` and the matching `OutcomeHip4.swift`. Import `OutcomeHip4`. |
| Android API 28+ · Kotlin | `outcome-hip4.aar` for `arm64-v8a` and `x86_64`. Add JNA and import `xyz.outcome.hip4`. |

Download the [latest mobile release](https://github.com/Outcome-xyz/outcome-hyperliquid-rs/releases/latest). The [mobile integration guide](mobile/README.md) covers installation, custom or untagged orders, key handling, WalletConnect crypto helpers and building from source.

## Quick start

From a checkout, try either public mainnet example without a wallet or API key:

```sh
# List live HIP-4 outcome markets
cargo run -p outcome-hip4 --example browse

# Show a HIP-3 instrument on the xyz DEX, its midpoint and its best bid and ask
cargo run -p outcome-hip3 --example builder_market -- xyz
```

## Live HIP-4 testnet checks

| Command | What it does |
| --- | --- |
| `just testnet::read` | Validates live HTTP and WebSocket order books. No wallet needed. |
| `just testnet::account OWNER_ADDRESS` | Prints the owner's balances, positions, open orders, activity and ledger updates as JSON. Requires only the public address. |
| `just testnet::orders OWNER_ADDRESS` | Selects a market, places a post-only buy, updates its price and cancels it. Submits signed testnet orders. |
| `just testnet::trade OWNER_ADDRESS` | Runs the post-only lifecycle, then attempts one immediate-or-cancel buy at the current best ask and verifies the primary builder, zero builder fee and SDK sub-builder on the filled order. Executed shares remain in the account. |

Replace `OWNER_ADDRESS` with the public address. For automatic trading, with either signed recipe, export just one environment variable: `HL_TESTNET_AGENT_KEY_FILE`, the path to the owner-approved agent’s private key file. The owner needs a spendable spot balance in the selected market’s quote token. See [account setup](TESTNET_ACCOUNT.md) and the [trade runbook](TESTNET.md#place-modify-and-cancel) for order limits and recovery.

## Read outcome prices

To try this in a fresh project, create a binary and add `outcome-hip4` from crates.io:

```sh
cargo new hip4-quickstart
cd hip4-quickstart
cargo add outcome-hip4@0.1.2
```

Save this as `src/main.rs` and run `cargo run`. It reads the first live outcome on mainnet and prints the midpoint for each side. Public reads need no wallet or API key.

```rust
use outcome_hip4::read::InfoClient;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let info = InfoClient::new(outcome_hip4::network::MAINNET_INFO_URL)?;
    let meta = info.outcome_meta()?;
    let Some(outcome) = meta.outcomes.first() else {
        println!("No live outcome markets.");
        return Ok(());
    };

    let [first, second] = info.market_price(outcome.outcome)?.midpoints;
    println!("Outcome {} — {}", outcome.outcome, outcome.name);
    println!("First side:  {}", first.as_deref().unwrap_or("unquoted"));
    println!("Second side: {}", second.as_deref().unwrap_or("unquoted"));
    Ok(())
}
```

Prices, sizes and balances use decimal strings. Enable `async` for nonblocking reads with `read::AsyncInfoClient`.

### Examples

Run these public reads from the repository root. Stop a live stream with Ctrl-C.

| Example | Command |
| --- | --- |
| [List recurring events](crates/hip4/examples/events.rs) | `cargo run -p outcome-hip4 --example events -- list recurring` |
| [Read hourly candles](crates/hip4/examples/chart.rs) | `cargo run -p outcome-hip4 --example chart -- mainnet '' first` |
| [Stream book and trades](crates/hip4/examples/stream.rs) | `cargo run -p outcome-hip4 --features ws --example stream -- BTC` |
| [Follow a live testnet chart](crates/hip4/examples/live_chart.rs) | `cargo run -p outcome-hip4 --features ws --example live_chart -- perp BTC` |
| [Read wallet portfolio](crates/hip4/examples/account.rs) | `cargo run -p outcome-hip4 --example account -- mainnet 0x0000000000000000000000000000000000000001` |

## Place an order

You need a funded account and a key that signs for it: the account's own key, or an API wallet the account approved in the Hyperliquid app. [Before you trade](crates/hip4/README.md#before-you-trade) covers signer selection, account addresses and nonce rules.

For the example below, enable local signing on the dependency in `Cargo.toml`:

```toml
[dependencies]
outcome-hip4 = { version = "0.1.2", features = ["local-signer"] }
```

Supply the agent's `key_file` path, a live testnet `outcome` ID, a fresh 16-byte client order ID (`cloid`) and a positive whole-share count (`shares`, a `NonZeroU64`). The client verifies the signature against the expected signer address before submission. A signing callback can also use a remote signer or hardware wallet.

```rust
use outcome_hip4::{ExchangeClient, read::Side, trading::{Direction, LimitOrder, OrderId}};
use outcome_hip4::signing::{Chain, Context, LocalSigner, NonceCounter};

let signer = LocalSigner::from_hex(&std::fs::read_to_string(&key_file)?)?;
let nonces = NonceCounter::new();
let client = ExchangeClient::new(Chain::Testnet)?;
let id = OrderId::new(outcome, Side::First, cloid)?;          // cloid: a fresh 16-byte client order ID
let order = LimitOrder::new(id, Direction::Buy, "0.51", shares)?;
let receipt = client.place_limit(&order, Context::new(nonces.next()), signer.address(), signer.callback())?;
```

When submitting orders:

- **Signed requests are posted once and never retried.** `ExchangeError::Unconfirmed` means the write may have landed. Check order status by client order ID, or the account, before sending anything else.
- **Save the client order ID before signing.** It is how you find an order after a timeout.
- **One nonce sequence per signer.** Share one `NonceCounter` per signer, and give each process its own agent.

The client also covers IOC, post-only, price-protected and native market orders, decimal sizing with a minimum-notional check, mixed batches, amendments (with an opt-in `always_place` so an edit onto the market price fills), cancellations, scheduled cancel-all, builder fees and share conversions. See the [HIP-4 trading guide](crates/hip4).

For a runnable place–modify–cancel example, use [`just testnet::orders OWNER_ADDRESS`](TESTNET.md#place-modify-and-cancel). The separate [retail example](crates/hip4/examples/retail.rs) also supports external signatures.

### Builder and sub-builder codes

By default, the Rust `ExchangeClient` and mobile `buildOrderAction` tag new HIP-4 orders with Outcome’s builder code and a sub-builder code that identifies orders from this Rust SDK. The **default builder fee is 0%** on both networks. Standard Hyperliquid trading fees still apply.

| Code | Network | Address |
| --- | --- | --- |
| Outcome builder | Mainnet | `0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704` |
| Outcome builder | Testnet | `0x6967d7acd1ec5f210e9590666498e0cc5d13a843` |
| Rust SDK sub-builder | Both | `0x51FeeBC79641338Fd7250Eb1C7deC610c99A46Df` |

The sub-builder receives 0.001% of the builder fee, which amounts to zero at the default rate. To use your own builder configuration, call `with_builder_fee(Some(builder))`. To omit both codes, call `with_builder_fee(None)`. See the [HIP-4 builder configuration guide](crates/hip4/README.md#builder-code).

## Deploy and settle a market

Enable `deployer` to build an action with `outcome_hip4::deployer`. With HTTP enabled, `ExchangeClient::submit` signs through your callback. Use `submit_signed` when you already have the signature. Enable `async,deployer` for `AsyncExchangeClient`. The SDK also provides multisig digests. See the [deployer guide](crates/hip4/DEPLOYER.md) and [testnet deployment example](crates/hip4/examples/deployer.rs).

## What the SDK guarantees

- **Signing is checked against Hyperliquid’s official Python SDK.** Run `just parity::python-check` to regenerate the reference vectors and detect drift. `just test` checks the Rust implementation against the committed vectors.
- **Order inputs are checked before signing.** HIP-4 order builders validate prices and sizes and encode decimal amounts in canonical form. Wire types lowercase addresses where the exchange expects address strings.
- **HIP-4 behavior has regression coverage.** The [testing guide](PARITY.md) lists the protocol vectors, product fixtures and flows exercised on testnet.
- **Connections use post-quantum TLS.** HTTP and WebSocket connections offer the hybrid key exchange `X25519MLKEM768` (rustls over aws-lc-rs), which Hyperliquid negotiates on mainnet and testnet. The crypto provider is named in the SDK, so a host that links another rustls provider cannot make a connection panic. Builds without `http` or `ws` link no TLS.

## Development

For setup, bug reports and pull requests, see the [contributing guide](CONTRIBUTING.md).

```sh
just test                  # workspace tests, parity fixtures and doctests
just coverage              # per-crate line coverage and a local HTML report
just ci                    # fmt, clippy, docs, feature combinations, MSRV, tests
just parity::python-check  # regenerate the Python SDK vectors and check for drift
```

## Security

CI checks Rust dependencies against RustSec advisories and scans commit history for secrets with Gitleaks on pull requests, pushes to `main` and a weekly schedule. Run `just security` locally to run both scans and check dependency policy and version pins. See the [security checks and tool requirements](SECURITY.md#automated-checks).

## Licence

[MIT](LICENSE) © 2026 Outcome Labs.
