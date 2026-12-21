# Protocol compatibility and HIP-4 regression tests

The protocol reference is the [official Hyperliquid Python SDK](https://github.com/hyperliquid-dex/hyperliquid-python-sdk). The generators pin `hyperliquid-python-sdk==0.24.1` and `eth-account==0.13.7` for repeatable wire, digest and signature checks. Some HIP-4 actions are assembled locally and passed through the official signing functions. A matching signature checks the encoding and signing of those inputs. Exchange acceptance is tested separately.

## Run the checks

- `just test` runs the Rust tests against committed fixtures.
- `just parity::python-check` regenerates the [shared signing vectors](crates/hip/tests/parity) and [HIP-4 trading and deployer vectors](crates/hip4/tests/parity), then checks the frozen mobile action hashes, digests and signatures with the Python reference.
- `just parity::python-update` rewrites the generated Python vectors after an intentional reference change. Review the diff before committing.
- `just parity::hip4-check` regenerates the [USDC withdrawal vectors](crates/hip4/tests/parity/hip4/vectors/send-to-evm.json) from `@outcome.xyz/hip4` 1.4.0 and viem 2.48.1 and checks them for drift; `just parity::hip4-update` rewrites them. Both need Node and npm.
- The [testnet runbook](TESTNET.md) covers live reads and the signed order lifecycle.

## Fixture provenance

The events, market data, portfolio and order snapshots exercise Rust product behavior. They were originally captured from the Outcome TypeScript SDK. The [mobile regression vectors](crates/hip4/tests/parity/hip4/vectors) were captured with `@outcome.xyz/hip4` 1.4.0 and viem 2.48.1. Their original headers record that provenance, including historical regeneration commands. The withdrawal vectors (`send-to-evm.json`) drive `wallet.sendUsdcToEvm` as the Outcome web app calls it and have a committed generator. The `always_place` vectors (`modify-always-place.json`) drive `trading.modifyOrder` with `alwaysPlace` from a pre-release build of `@outcome.xyz/hip4` 1.7.0 (named in the file's header) and have a committed generator; they use the orders, order ids and nonces of the Python SDK's `alwaysPlace` vectors, and the tests check the two agree. The Rust, Swift and Kotlin tests build these modifies through the bindings with `alwaysPlace` on and off and sign them. **Pending:** regenerate the file from the published `@outcome.xyz/hip4` 1.7.0 (a header-only change is expected), then give it a `just parity::hip4-check` recipe like the withdrawal vectors. Swift and Kotlin use the same files shipped with releases. Expected price strings are product regression cases.

## Workflows

| Area | In Rust | Verified offline | Verified on testnet |
| --- | --- | --- | --- |
| Limit and market orders | GTC, IOC, post-only; whole or decimal shares; protected buy/sell; native market orders; minimum-notional checks; status and cancel by client ID | Regression fixtures for GTC partial fill, IOC, post-only, market buy/sell, unmatched rejection, uncertain writes | GTC partial fill (13 of 20 at 0.51), cancel, fees and balances; IOC (14 of 20, no remainder); post-only rejected when crossing, rested and canceled otherwise |
| Batches and order management | Mixed limit/market batches, batch cancel by exchange ID, single and batch modify (optional `always_place`), scheduled cancel-all | Per-entry statuses, bare acknowledgements, uncertain submissions, mixed-validity batches; modify and batch modify with `always_place` signed by the Python SDK, and single modify by a pre-release `@outcome.xyz/hip4` 1.7.0 build too, with the same hashes and signatures (batch modify through the Rust HTTP client only; the bindings have no batch modify) | Single modify (21 @ 0.49 → 22 @ 0.47); batch place and cancel with mixed results. **Pending:** batch modify, modify with `always_place` onto the best ask, mixed market/limit batch, scheduled cancel |
| Builder fees | Owner-wallet approval and revocation, ceiling and approved-builder reads, per-order overrides, splits | Approval digest, defaults, overrides, split batches | IOC buy filled 2 shares at 0.52. Its accepted transaction carried the testnet Outcome builder, zero builder fee and configured SDK sub-builder share. **Pending:** nonzero builder fee paid on a fill and volume credited to the sub-builder |
| Share conversions | Split, merge outcome, merge question, negate; exact or maximum amounts | Six action and signing vectors | **Pending** |
| Discovery and market data | Metadata, templates, settlements, books, trades; event catalog with search, categories and pagination; two-sided prices; candles; live outcome and perp charts; asset contexts; catalog updates; WebSocket reconnect | Regression fixtures for events, prices, candle requests and subscription channels; reconnect replay; catalog update payloads | Public reads |
| USDC withdrawal | `sendToEvmWithData` through Circle CCTP: action and owner-wallet digest only; the app signs and submits | Eleven vectors from the web SDK on both networks: JSON byte for byte, digest, wallet signature | **Pending:** not submitted; never sent from a test |
| Accounts | Spot balances, open orders across venues, fills, 30-day outcome activity, non-funding ledger, marked positions, ten-second polling | Regression tests on fixed and testnet snapshots | Read-only account example |
| Deployer | Activation, registration, settlement, sub-deployers, multisig digests | Python SDK vectors; loopback submission | **Pending:** live deployment and settlement |
| Rewards | Programme totals and periods | Read fixtures | — |

## Canonical decimals

Hyperliquid accepts a decimal string only in canonical form: `0` or digits without a leading zero, then optionally `.` and digits that do not end in `0`. No sign, exponent or whitespace. This SDK never signs any other form, in one of two ways:

- The low-level `actions` builders, used by the mobile bindings, take `WirePrice` and `WireSize`. These refuse non-canonical text before signing and never rewrite it.
- The `trading` module parses a plain decimal and re-emits it in canonical form for `OrderSizing` and `BatchOrder` sizes, `OrderSizing::limit` prices, and share-conversion amounts (`splitOutcome`, `mergeOutcome`, `mergeQuestion`, `negateOutcome`): `"0011.50"` is signed as `"11.5"`. It refuses signs, exponents, whitespace, a leading or trailing `.`, and other text; conversions also refuse zero. `MergeAmount::All` is sent as `null`. The exact-price constructors (`LimitOrder::new`, `protected_buy`, `protected_sell`) only strip trailing zeros (`"0.51000"` becomes `"0.51"`) and refuse any other non-canonical price, such as `"00.5"`. Either way, the signed text is always canonical.

The TypeScript SDK's canonical-decimal change (Outcome-xyz/hip4#32) also normalises before signing, and gives the same output for every plain decimal. It accepts more spellings: a sign, an exponent, or a leading or trailing `.` (`".5"`, `"+5"`, `"1e21"`, `"1."`). This SDK refuses those. `crates/hip4/tests/exchange.rs` runs every input from the TypeScript canonical-decimal tests through all four conversions: each one TypeScript normalises to a positive plain decimal is signed with the same text, each one TypeScript refuses is refused, and the spellings above are refused, with that difference named in the test.

Out of scope: transfer and withdrawal amounts (`actions/transfer.rs`) keep their own checks, because Hyperliquid's canonical-decimal notice covers order and userOutcome strings only. This SDK has no trigger or spot orders.
