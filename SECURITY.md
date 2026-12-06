# Security

## Automated checks

Run `just security` from the workspace root with Cargo, `just`, `zsh`, `cargo-deny`, `cargo-audit` and `gitleaks` on your path. The README’s **Security scans** badge reports the latest Cargo Audit and Gitleaks workflow result on `main`. See the [security scans](.github/workflows/security.yml) and [dependency policy checks](.github/workflows/ci.yml).

| Check | What it checks | When CI runs it |
| --- | --- | --- |
| Cargo Audit | Checks `Cargo.lock` against RustSec. Known vulnerabilities fail the job. Informational advisories are reported as warnings. | Pull requests, pushes to `main`, weekly, on manual dispatch and before publishing a release tag |
| Gitleaks | Scans Git history reachable from `HEAD` for potential credentials and redacts matches in its output. CI fetches full history. Reviewed exceptions are listed by finding in [.gitleaksignore](.gitleaksignore). | Same as Cargo Audit |
| `just deny` | Checks advisories, yanked crates, licenses, wildcard dependencies and dependency sources against [deny.toml](deny.toml). Exceptions include their rationale. | Pull requests, pushes to `main`, manual dispatch and release tags |
| `just pins` | Checks that the lockfile is tracked and the dependency tree resolves to the reviewed versions of the signing library (`k256`) and bindings generator (`uniffi`). | Same as `just deny` |

Dependabot checks Cargo, Gradle and GitHub Actions weekly and opens update PRs for review. Review changes to build scripts, procedural macros, signing dependencies, and new transitive dependencies before merging. Revisit the two build-time advisory exceptions when upgrading Alloy or UniFFI. Applications consuming the Rust crates resolve dependencies using their own lockfile and should scan it as well.

GitHub requires a pull request and passing Rust, dependency-policy, advisory and secret checks for merges to `main`. Only repository administrators can create `v*` release tags. Existing release tags are protected against updates and deletion. Release publication runs the checks again on the tagged commit and compares the license in each distribution archive with the repository copy.

Android builds verify dependency artifacts against [reviewed Gradle checksums](mobile/README.md). GitHub Actions use full commit SHAs.

For changes you have staged locally, run `gitleaks git --pre-commit --staged --redact` before committing. The history scan in `just security` starts at the current commit.

## Report a vulnerability

If you find a security issue in this SDK, use **Report a vulnerability** on the [repository security page](https://github.com/Outcome-xyz/outcome-hyperliquid-rs/security) when available. If the button is missing, open an issue asking Outcome Labs for a private security contact. Keep vulnerability details out of that public issue.

In the private report, include the affected crate and revision, enabled features, expected behavior, observed behavior and potential impact. Use throwaway accounts or offline fixtures for examples. Redact private keys, seed phrases, keystore files and passwords, and signed requests that could still be submitted.

## Using the SDK safely

- Keep owner keys in your wallet. For automated trading, use a dedicated approved agent. If its private key is exposed, revoke the agent from the owner wallet before creating a replacement. The [testnet account guide](TESTNET_ACCOUNT.md) explains how to store the agent key outside the checkout.
- Treat private keys published in test vectors as public. Anyone can sign with them. Use a fresh wallet for your own funds.
- Persist the client order ID before submitting an order. If a signed write returns `Unconfirmed`, reconcile it against the exchange before attempting another write. See [uncertain writes](crates/hip4/README.md#when-a-write-is-uncertain).
- Connections use rustls over aws-lc-rs with TLS 1.2 or 1.3, and offer the hybrid post-quantum key exchange `X25519MLKEM768` first; Hyperliquid negotiates it. Servers are verified against the bundled Mozilla roots (`webpki-roots`), not the system certificate store, so a TLS-intercepting proxy is rejected. The SDK names its TLS provider, so a provider installed by the host process does not change it.
