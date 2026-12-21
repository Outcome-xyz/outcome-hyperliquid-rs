# outcome-hip4

Discover HIP-4 markets, read account positions and trade outcome shares. Public reads use blocking HTTP by default. Offline trading action builders are available with `default-features = false`; add `features = ["templates"]` for template parsing and event discovery offline.

Part of the [Outcome Hyperliquid Rust SDK](https://github.com/Outcome-xyz/outcome-hyperliquid-rs) by [Outcome Labs](https://outcome.xyz). This crate uses [outcome-hip](https://crates.io/crates/outcome-hip) for shared protocol types, signing and transports. For perpetuals market data, use [outcome-hip3](https://crates.io/crates/outcome-hip3).

## Installation

Add this to `Cargo.toml` for market reads and trading with a signing callback:

```toml
[dependencies]
outcome-hip4 = "0.1.2"
```

To sign with a key held by your application, use `outcome-hip4 = { version = "0.1.2", features = ["local-signer"] }`.

The default `http` feature connects over TLS with post-quantum key exchange (`X25519MLKEM768`, rustls over aws-lc-rs), and building it needs a C compiler. With `default-features = false` the crate works offline and links no TLS.

## Reading

Default blocking reads and retail trading work from a regular `fn main()`. Use a Tokio runtime for async HTTP or WebSocket streams.

```rust
use outcome_hip4::read::InfoClient;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let info = InfoClient::new(outcome_hip4::network::MAINNET_INFO_URL)?;
    for market in info.outcome_meta()?.outcomes {
        println!("{} {}", market.outcome, market.name);
    }
    Ok(())
}
```

`priced_event_catalog` adds side midpoints to events. `positions(account)` marks holdings with exact decimal arithmetic and values an absent midpoint at zero. `position_updates` polls every ten seconds as you consume it. Info reads default to a 15-second timeout and an 8 MiB response limit. Enable `rewards` for public payout totals and periods.

Enable `async` for typed reads with `read::AsyncInfoClient`, or `async,deployer` for deployment with `AsyncExchangeClient`. Retail trading and portfolio helpers use the blocking client. Run those on a blocking thread in a Tokio application.

Attach a `read::Observer` with `with_observer` to record HTTP call outcomes and elapsed time. If an async submission future is dropped after transmission, reconcile the action before submitting again.

For several outcome prices, fetch one mids snapshot and reuse it for every ID. Both sides of every quote then come from the same response.

```rust
use outcome_hip4::read::{InfoClient, MarketPrice};

fn prices(info: &InfoClient, ids: &[u64]) -> Result<Vec<MarketPrice>, outcome_hip4::read::Error> {
    let mids = info.all_mids()?;
    Ok(ids.iter().map(|&id| MarketPrice::from_mids(id, &mids)).collect())
}
```

For repeated portfolio reads, pass a `PositionCache` to `positions_with_cache`. It refreshes balances and mids each time there are holdings, and reloads market metadata when a newly held outcome is unknown. Use `cache.refresh(&info)` for updated display names or settlement changes. `position_updates` reuses a cache internally.

## Before you trade

For your first signed testnet order, follow the [testnet account setup guide](https://github.com/Outcome-xyz/outcome-hyperliquid-rs/blob/main/TESTNET_ACCOUNT.md).

Retail orders require the following:

1. **A funded account.** This is the address that holds balances and positions. Fund it in the Hyperliquid app: the SDK has no deposit or transfer actions. For wallet integrations, `actions::SendToEvmWithData::usdc` builds a USDC withdrawal through Circle CCTP and its EIP-712 digest for the owner wallet to sign.
2. **A key that signs for it.** Use either the account's own key or an API wallet (agent) the account has approved. Approve agents once per network in the Hyperliquid app. For wallet integrations, `actions::ApproveAgent` builds the approval and its EIP-712 digest. Your app handles owner-wallet signing and submission. Use the account wallet for builder-fee approvals.
3. **A signing callback.** For a key held in the process, enable `local-signer` and use `LocalSigner`. For a hardware wallet, HSM or custodian, write a closure that returns `Signature::from_parts(r, s, v)`. Either way, the client recovers the signer before posting.

The [retail example](examples/retail.rs) shows local and external signing on testnet.

Use the right address in each place:

| Where | Address |
| --- | --- |
| Reads: balances, orders, positions, `order_status` | The address that holds the balances and positions. |
| The `signer` argument | The public address of the signing wallet (owner or approved agent) |
| `Context::vault` | The subaccount or vault you trade for, if any |

**Nonces.** Hyperliquid tracks nonces per signer. A nonce must be within two days before and one day after the current time in milliseconds, must be higher than the smallest of that signer's 100 highest nonces, and can never be reused. In practice:

- Keep one `NonceCounter` per signer and share it across threads.
- Use a separate agent for each process and each subaccount. Subaccounts signed by one agent share its nonces.
- Don't reuse an agent's address after it is removed or expires. Its old signed requests could be replayed.
- If you send more than one request per millisecond, save `nonces.last()` and resume with `NonceCounter::after`.

The network is part of the signature. If `Chain` doesn't match the endpoint, the exchange recovers a different signer and rejects the request.

## Trading

`ExchangeClient::new(Chain)` targets the official exchange. `with_endpoint` takes any trusted URL. Retail order calls take a `Context` (nonce, optional vault and expiry), the expected signer and a callback. The client verifies the signature before posting. For an already signed deployer action, use `submit_signed` with the original context and expected signer.

| Need | API |
| --- | --- |
| Limit order (GTC by default, or IOC, post-only) | `LimitOrder::new`, `place_limit` |
| Immediate order with a worst price | `LimitOrder::protected_buy` / `protected_sell` (IOC) |
| Native market order | `place_market`, `place_market_decimal` (`FrontendMarket`, wire price 0.99999 / 0.00001) |
| Decimal sizes with a minimum-notional check | `OrderSizing::limit`, then `place_checked_limits` (rounds price half-up to five places; $1 floor by default) |
| Several orders in one request | `place_limits`, or `place_orders` for mixed limit and market orders |
| Amend | `modify_order`, `modify_orders` (by exchange order ID, with a fresh client ID for each replacement); `modify_order_with`, `modify_orders_with` take `ModifyOptions` |
| Cancel | `cancel_order` (by client ID), `cancel_orders` (by exchange ID) |
| Cancel everything at a deadline | `schedule_cancel(Some(ms))`, refreshed with each new nonce; `None` disarms it. Needs at least five seconds of lead time. |
| Builder fees | `approve_builder_fee` (owner wallet; zero revokes), `BuilderFee::with_splits`, `with_builder_fee`. Rates are tenths of a basis point. |
| Split, merge or negate shares | `convert_shares(ShareConversion::…)`, with `MergeAmount::Exact` or `MergeAmount::All` |
| Deployer actions (`deployer` feature) | `submit`, `submit_signed`, `submit_activation`. See the [deployer guide](DEPLOYER.md). |
| Check an order | `InfoClient::order_status(account, cloid)` |

Batch calls sign one request and return a result per input, in input order. Some entries can succeed while others fail.

An amendment is Hyperliquid's `modify`, a cancel and a new order in one request. By default Hyperliquid turns a good-til-cancelled replacement into post only, so an edit onto the market price is refused; on mainnet, a GTC edit without the flag onto the best ask was refused as post only and the original order was cancelled. `ModifyOptions::default().with_always_place(true)` sends Hyperliquid's `always_place` flag (`a: true`), and the replacement is placed as given: a crossing edit fills. Hyperliquid answers a successful modify, one that fills included, with a bare acknowledgement (`Ok(None)`), so look the replacement up by its client ID to learn whether it rests or filled. Every modify gives the order a new exchange ID; use the one from that lookup for the next edit or cancel. A rejected modify can still have cancelled the original, so check before treating the edit as failed. With the flag on, the replacement is placed even if the cancel failed: modifying an order that is no longer open (filled, cancelled, or already replaced by an earlier modify) still places a new order, which can leave two live orders, and so can a second edit sent before the new ID is fetched, a double tap, or a resend after an error, `Unconfirmed` or `Ok(None)`. Send one modify per order at a time, give every replacement a fresh client ID (never the original's), and after anything but a confirmed result look up the replacement, open orders and fills before sending again. The flag is off by default, and then the request is signed exactly as before. The low-level `actions::ModifyAction::always_place` does the same for actions built offline.

### Builder code

`ExchangeClient` includes the network’s Outcome builder on new limit, market and batch orders with a **0% builder fee** (`f = 0`). Standard exchange fees still apply. The addresses are available as `trading::MAINNET_OUTCOME_BUILDER` and `trading::TESTNET_OUTCOME_BUILDER`, and the rate as `trading::DEFAULT_BUILDER_FEE`.

On both networks, `builder.s` includes the SDK attribution address `0x51FeeBC79641338Fd7250Eb1C7deC610c99A46Df` (`trading::OUTCOME_SUB_BUILDER`). Its share is one unit, or 0.001% of the builder fee, so the default pays zero. Use `BuilderFee::with_splits` to replace or clear the split. Both this method and `actions::Builder::new` reject repeated sub-builder addresses and any sub-builder that matches the primary builder, even at zero fee.

Use `client.with_builder_fee(Some(BuilderFee::new(address, rate)))` to set a custom builder, or `client.with_builder_fee(None)` to omit the builder field. A per-order builder overrides the client setting. All orders in a batch must resolve to the same builder configuration. Offline action builders use the builder argument you supply explicitly.

### When a write is uncertain

`ExchangeError` tells you whether a request was sent:

| Error | Meaning |
| --- | --- |
| `Setup`, `InvalidOrder`, `InvalidBuilder`, `InvalidAction`, `Signing`, `Signer` | Nothing was sent |
| `NotSent { nonce, .. }` | Request construction failed or the connection could not be opened. No signed request was written. |
| `Rejected` | The exchange refused the request. For a modify, the original order can still have been cancelled (observed on mainnet for a crossing edit refused as post only): look it up before acting |
| `Unconfirmed { nonce, .. }` | The request may have landed. Check by client order ID, open orders or metadata before sending another. |

The client never retries a signed request and never follows redirects. A gateway error such as HTTP 502 or 429 leaves the submission unconfirmed even if its body reports a rejection.

## Streaming (`ws` feature)

From the workspace root, stream a book and recent trades until interrupted:

```sh
cargo run -p outcome-hip4 --features ws --example stream -- BTC
```

Subscriptions cover books, trades, candles, all mids, two-sided outcome prices, spot and perp asset contexts, and catalog changes. After a disconnect, the next read reconnects with capped backoff and restores the subscriptions. Each `Event::Connected` starts a new session: trades may have a gap, so refresh books, the account and the event catalog. Dropping the stream closes it. No background tasks are left running.

With both `http` and `ws`, `chart::PriceFeed` loads candle history and then updates live. It reloads history after a reconnect. Outcome bars are built from midpoints, so they carry no volume. Perp bars come from the exchange's candles.

## Offline templates and deployment

Use the [template guide](TEMPLATES.md) to render descriptions and decode deployed outcomes. Offline, that needs `default-features = false, features = ["templates"]`. Enable `deployer` to build registration and settlement actions offline. Keep the default HTTP feature to submit them. See the [workspace feature table](https://github.com/Outcome-xyz/outcome-hyperliquid-rs#crates-and-features) for other combinations.

## Examples and tests

For live public reads and signed testnet checks, follow the [retail testnet runbook](https://github.com/Outcome-xyz/outcome-hyperliquid-rs/blob/main/TESTNET.md).

The runnable examples are listed in the [root README](https://github.com/Outcome-xyz/outcome-hyperliquid-rs#examples). `tests/exchange.rs` runs trading flows against a local mock exchange and replays [HIP-4 regression fixtures](tests/parity). `tests/streams.rs` covers reconnects and subscription payloads.
