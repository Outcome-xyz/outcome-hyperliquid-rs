# outcome-hip3

Discover instruments and read market data for Hyperliquid builder-deployed perpetuals. HIP-3 support is read-only.

Part of the [Outcome Hyperliquid Rust SDK](https://github.com/Outcome-xyz/outcome-hyperliquid-rs) by [Outcome Labs](https://outcome.xyz). This crate uses [outcome-hip](https://crates.io/crates/outcome-hip) for shared protocol types and transports. For prediction markets, use [outcome-hip4](https://crates.io/crates/outcome-hip4).

## Installation

Add this to `Cargo.toml` for market discovery and blocking HTTP reads:

```toml
[dependencies]
outcome-hip3 = "0.1.0"
```

HTTP reads and streams connect over TLS with post-quantum key exchange (`X25519MLKEM768`, rustls over aws-lc-rs). Building them needs a C compiler.

## Example

From the workspace root, query the `xyz` DEX on mainnet without a wallet:

```sh
cargo run -p outcome-hip3 --example builder_market -- xyz
```

The [example](examples/builder_market.rs) uses `market_data::instruments` to find live markets. It prints the first instrument’s qualified coin name and asset ID, its midpoint and the available best bid and ask. Pass the qualified coin name to book and trade reads, and the DEX name to `dex_mids`.

For several DEXes, create one `InfoClient`, fetch `market_data::perp_dexs(&info)` once, and pass that snapshot to `market_data::instruments_with_registry(&info, chain, dex, &dexs)` for each DEX. The corresponding async functions have the suffix `_async`. Refresh the registry after a new DEX is listed.

| Task | Feature | Entry point |
| --- | --- | --- |
| Discover instruments and read snapshots | `http` (default) | `market_data::instruments`, `info::InfoClient` |
| Use async HTTP | `async` | `market_data::instruments_async`, `info::AsyncInfoClient` |
| Stream mids, books, trades or candles | `ws` | `ws::MarketStream`, `ws::Subscription` |
| Resolve a saved DEX registry and metadata snapshot offline | `default-features = false` | `registry::instruments` |

Each instrument carries its network, exchange asset ID and size precision. Filtering delisted markets preserves the original exchange indices. The optional `verification` and `local-signer` features expose the shared signing utilities from `outcome-hip`.
