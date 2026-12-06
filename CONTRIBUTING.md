# Contributing to outcome-hyperliquid-rs

Bug reports, documentation fixes and pull requests are welcome. For a bug report, include the crate, SDK revision, enabled Cargo features, and a minimal example showing the expected and observed behavior. Keep private keys, seed phrases and keystore files out of reports and test fixtures.

For suspected vulnerabilities, follow the [private reporting instructions](SECURITY.md#report-a-vulnerability).

## Build and test

From the repository root, use `rustup` for the [pinned toolchain](rust-toolchain.toml) and install `just`, `zsh` and a C compiler (`aws-lc-sys` builds the TLS crypto). Run `just doctor` to check your setup.

- Run `just test` for workspace tests and doctests. These use committed fixtures and local mock servers. No wallet is required.
- Run `just ci` before submitting a code change. It also checks formatting, Clippy, feature combinations, the minimum Rust version, dependencies and mobile bindings. The dependency check uses `cargo-deny`; `just doctor` gives the installation command.
- Both `just ci` and `just security` check dependency policy and version pins. Run `just security` for Cargo Audit and Gitleaks as well. See the [security checks](SECURITY.md#automated-checks) for tool requirements.
- For changes to signing or wire encoding, run `just parity::python-check` against the official Hyperliquid Python SDK. Explain any intentional vector changes in the pull request. See the [parity guide](PARITY.md).
- For changes to Swift or Kotlin bindings, follow the [mobile build and test guide](mobile/README.md). Live exchange checks are opt-in and documented in the [testnet runbook](TESTNET.md).

## Review test coverage

Pull request CI posts a per-crate line coverage table in the workflow run summary. Download the `sdk-line-coverage` artifact and open `index.html` to inspect individual lines. The report measures the three Rust SDK libraries under `crates/*/src` using all features and the unit, integration and example tests. Test helpers outside those directories and mobile bindings are excluded. The README badge shows the combined percentage from the latest successful CI push to `main`, calculated from total covered and measured lines across those three crates. There is no percentage threshold.

To reproduce it locally, install the LLVM tools for the repository toolchain with `rustup component add llvm-tools-preview` and install the reporter with `cargo install cargo-llvm-cov --version 0.9.3 --locked`. Run `just coverage` with Python 3.9 or later available as `python3`. Open `target/coverage/html/index.html` for the report.

## Open a pull request

Target `main` and keep the diff focused on one change. Describe the user-visible effect and list the checks you ran. For a bug fix, include a regression test when practical. For a public API, feature flag or command change, update the relevant crate docs or example so callers can use it.
