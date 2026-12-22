# HIP-4 mobile bindings

Build trading actions and sign them offline from Swift or Kotlin. Your app stores the key, allocates the nonce and posts the signed action. For agent and builder-fee approvals and for USDC withdrawals, the bindings return the action JSON and EIP-712 digest for the owner wallet to sign. They also format outcome prices.

## Swift package

Use Swift 6 with iOS 17 or macOS 14 and later. From a checkout on a Mac, run `just mobile::ios`, add [mobile/swift](swift) as a local Swift package, depend on the `OutcomeHip4` product and `import OutcomeHip4`. The local package expects `OutcomeHip4FFI.xcframework` beside `Package.swift`.

For a release integration, use the XCFramework URL and SwiftPM checksum from the same GitHub Release in your binary target alongside the matching generated Swift source. Handle `CoreError` for SDK errors and other thrown errors for UniFFI internal failures.

## Android library

Use the release AAR, or build `dist/outcome-hip4.aar` with `just mobile::android --release-zip`. Place it in the app’s `libs` directory and configure Gradle:

```kotlin
dependencies {
    implementation(files("libs/outcome-hip4.aar"))
    implementation("net.java.dev.jna:jna:5.19.1@aar")
}
android.defaultConfig.ndk.abiFilters += listOf("arm64-v8a", "x86_64")
```

Import `xyz.outcome.hip4`. The library targets API 28 and later. The ABI filter keeps JNA and the native HIP-4 library on the same supported architectures. Catch `CoreException` for SDK errors and `InternalException` for a Rust panic. Apps using R8 need keep rules for `com.sun.jna` and `xyz.outcome.hip4`. The AAR ships without keep rules, and minified builds are untested.

## Sign an agent action

Pass wire JSON from an action builder, a fresh nonce, the network and an approved agent’s 32-byte secp256k1 key. `signAgentAction` accepts order, cancel, modify, set-referrer and agent-set-abstraction actions up to 256 KiB. It signs with no vault or expiry. Wallet approvals and withdrawals require the account wallet to sign their typed data separately.

`sendUsdcToEvmTypedData` builds a USDC withdrawal from the account's spot balance to an EVM chain through Circle CCTP, as the Outcome web app sends it. Pass the amount text, the recipient address, the destination's CCTP domain (3 for Arbitrum, 0 for Ethereum; not the EVM chain ID), a HyperEVM gas limit (the web uses 350000), a fresh nonce and the network. The amount and recipient are signed exactly as written.

To edit a resting order, `buildModifyAction(oid:order:alwaysPlace:)` in Swift or `buildModifyAction(oid, order, alwaysPlace)` in Kotlin. `alwaysPlace` defaults to `false`, so calls without it are unchanged and sign the same action. Adding the argument changed the function's binding checksum, so take the generated Swift and Kotlin sources from the same release as the XCFramework or AAR; Kotlin code compiled against an earlier AAR must be recompiled. Set it to `true` to send Hyperliquid's `always_place` flag: an edit onto the market price then fills instead of being refused as post only (on mainnet, such a refused edit also cancelled the original).

What to expect after posting a modify:

- A successful modify, one that fills included, replies only `{"status":"ok","response":{"type":"default"}}`: no new order id, no fill. Every modify gives the order a new exchange id.
- Always set a fresh `cloid` on the replacement, never the original's, and look it up by that cloid with Hyperliquid's `orderStatus` info request for its new id and state (resting or filled). Use that id for the next edit or cancel.
- A refused modify can still have cancelled the original. Check before telling the user the edit failed.
- With `alwaysPlace` on, the replacement is placed even if the cancel fails: editing an order that is no longer open (filled, cancelled, or already replaced by an earlier edit) places a new order. A second edit before the new id is fetched, a double tap, or a resend after an error, timeout or bare acknowledgement can leave two live orders. Send one edit per order at a time, and after anything but a confirmed result check the replacement's cloid, open orders and fills before sending again.

Action builders enforce the same 256 KiB encoded JSON limit as the agent signer. An oversized batch returns an input-size error during construction.

For new orders, call `buildOrderAction(orders: orders, network: .testnet)` in Swift or `buildOrderAction(orders, Network.TESTNET)` in Kotlin and sign for the same network. Like the Rust client, this includes Outcome’s builder and the SDK sub-builder at a 0% builder fee. For a custom builder or to omit attribution, use `buildOrderActionWithBuilder` with a builder or `nil` / `null`. This explicit method replaces the earlier builder-argument form. See [builder and sub-builder codes](../README.md#builder-and-sub-builder-codes).

In Swift, pass a mutable `Data` buffer and clear it after the synchronous call. In Kotlin, pass a **direct** `ByteBuffer`. Its bytes between `position()` and `limit()` must contain exactly the key. A heap buffer raises `IllegalArgumentException`; an invalid scalar raises an SDK invalid-key error. Keep the buffer reachable until the call returns and wipe it even on failure. For example, given an `actionJson`, `nonce` and an exclusively owned `key` buffer positioned for reading:

```kotlin
val signed = try {
    signAgentAction(actionJson, nonce, Network.TESTNET, key)
} finally {
    key.clear()
    while (key.hasRemaining()) key.put(0.toByte())
}
```

The bindings borrow the key for the call. Wiping the app buffer does not erase other copies or all temporary values used by the signing library. The [Swift tests](swift/Tests/OutcomeHip4Tests/VectorTests.swift) exercise signing, invalid inputs and key slices.

## CryptoProvider for WalletConnect

WalletConnect’s Swift SDKs (reown-swift: WalletKit, AppKit, Sign) ask the app for a `CryptoProvider` with two methods, `keccak256(_:)` and `recoverPubKey(signature:message:)`. The library implements both, so the app needs no other crypto library. `recoverPubKey` is given the EIP-191 prefixed message, not its hash, and must return the 64-byte public key `X ‖ Y` without the `0x04` prefix: WalletConnect’s verifier hashes those 64 bytes into the address. `recoverPublicKey` returns exactly that from a 65-byte `r ‖ s ‖ v` signature (`v` 0, 1, 27 or 28; high `s` accepted) and the 32-byte hash.

```swift
// Inside the struct, `keccak256` names its own member, so the library's function is
// called as `OutcomeHip4.keccak256(data:)`.
import OutcomeHip4
import WalletConnectSigner

struct OutcomeCryptoProvider: CryptoProvider {
    func recoverPubKey(signature: EthereumSignature, message: Data) throws -> Data {
        try recoverPublicKey(
            signature: Data(signature.r + signature.s + [signature.v]),
            messageHash: OutcomeHip4.keccak256(data: message))
    }

    func keccak256(_ data: Data) -> Data {
        OutcomeHip4.keccak256(data: data)
    }
}
```

Pass it as `crypto:` where the SDK is configured. The Kotlin SDK (reown-kotlin) has no such interface and verifies signatures itself, but the same functions are there for the app’s own checks, such as confirming which wallet signed a message:

```kotlin
val digest = keccak256(prefixedMessage)
val signer = recoverAddress(signature, digest) // "0x" + 40 lowercase hex digits
```

## Maintainers

### Bindings and builds

Build the phone crate with `-p outcome-hip4-uniffi`. A workspace-wide build also selects the [binding generator](uniffi-bindgen) and unifies its tooling dependencies. `just mobile::tree-check` checks the phone targets for network and generator dependencies, and for the template date dependency (`time`) and platform time-zone crates. After changing exported APIs or their doc comments, run `just mobile::bindings`. `just mobile::bindings-check` compares generated files with the checked-in Swift and Kotlin sources.

| Platform | Prerequisites | Build and test from the repository root |
| --- | --- | --- |
| Apple | macOS, Xcode, Rust targets `aarch64-apple-ios`, `aarch64-apple-ios-sim`, `aarch64-apple-darwin` | `just mobile::ios-test` builds the XCFramework and runs Swift tests on the Mac and an iPhone simulator. `just mobile::ios --release-zip` packages the XCFramework and prints its checksum. |
| Android | JDK 17, Android SDK 35, `cargo-ndk` 4.1.2, NDK `29.0.14206865`, Rust targets `aarch64-linux-android` and `x86_64-linux-android`. Set `ANDROID_HOME` and `ANDROID_NDK_HOME` for the SDK and NDK paths. Gradle uses `JAVA_HOME` when set, otherwise it runs `java` from `PATH`. | Start a device or emulator and run `just mobile::android-test` for JVM tests, APK alignment checks and device tests. `just mobile::android --release-zip` packages the AAR and native libraries. |

Both builds remap source paths, reject binaries containing build-machine paths and compare generated bindings. Android packaging checks 16 KiB alignment. The [Gradle wrapper](android/gradle/wrapper/gradle-wrapper.properties) and [dependency verification metadata](android/gradle/verification-metadata.xml) pin checksums. After a dependency update, run `./gradlew --write-verification-metadata sha256 testDebugUnitTest assembleRelease assembleDebugAndroidTest` from `mobile/android` and review the diff. Gradle records the `aapt2` JAR for the host OS. Verify the SHA-256 hashes of the other OS variants against fresh Google Maven downloads before adding them to the metadata.

### Releases

Tag `v<version>` or `v<version>-rc.<n>` using the shared SDK version. It must match all three Rust crates and the `outcome-hip4-uniffi` package. The [release workflow](../.github/workflows/release.yml) builds and tests on clean runners and publishes the XCFramework zip, Android zip, AAR, generated binding files, parity vectors and `SHA256SUMS`. Use the checksums in that release. Local Android builds on macOS can differ from release artifacts built on Linux.

The `ios-ci` pull request label enables the iOS job for the current head and subsequent pushes while the label is present. Pushes to `main` run Rust and Android checks. Release tags also run the iOS build.
