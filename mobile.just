set shell := ["zsh", "-cu"]

[private]
default:
    @just --list mobile

# Check phone dependency trees for binding-generator and networking dependencies.
tree-check:
    #!/usr/bin/env zsh
    set -euo pipefail
    tooling_re='^(cargo_metadata|clap|uniffi_bindgen|uniffi_build|uniffi_udl|askama|basic-toml|target-lexicon) '
    # The phone library works offline: the HTTP client crate and everything under it (the
    # runtime, the HTTP stack, TLS) stay out of it. The bare root build is not searched for
    # these, since the SDK crates enable HTTP by default.
    network_re='^(reqwest|tokio|tokio-rustls|tokio-tungstenite|hyper|hyper-util|hyper-rustls|h2|rustls|rustls-webpki|webpki-roots|ring|aws-lc-rs|aws-lc-sys|mio|socket2) '
    # Nor does it read dates: template parsing and event discovery (outcome-hip4's `templates`
    # feature) stay out, and with them date and time-zone dependencies.
    # Checked for `-p outcome-hip4-uniffi` only, as the phone builds run: a bare root build
    # unifies the SDK's default features, `templates` among them.
    time_re='^(time|chrono|iana-time-zone|iana-time-zone-haiku|core-foundation-sys|android_system_properties|android-tzdata) '
    # Each tree is captured before it is searched, so a failing `cargo tree` stops the
    # recipe (set -e) instead of reading as an empty, clean tree.
    leaks() {
      local re=$1 tree
      shift
      tree=$(cargo tree --locked "$@" -e normal,build --prefix none)
      print -r -- "$tree" | grep -E "$re" | sed 's/ (\*)$//' | sort -u || true
    }
    targets=(aarch64-apple-ios aarch64-apple-ios-sim aarch64-apple-darwin aarch64-linux-android x86_64-linux-android)
    failed=0
    for target in $targets; do
      tooling=$(leaks "$tooling_re" -p outcome-hip4-uniffi --target "$target")
      if [[ -n "$tooling" ]]; then
        print -u2 "leaked   outcome-hip4-uniffi links on ${target}: ${tooling//$'\n'/, }"
        failed=1
      else
        print "ok       outcome-hip4-uniffi on ${target} links no bindgen tooling"
      fi
      network=$(leaks "$network_re" -p outcome-hip4-uniffi --target "$target")
      if [[ -n "$network" ]]; then
        print -u2 "leaked   outcome-hip4-uniffi links on ${target}: ${network//$'\n'/, }"
        failed=1
      else
        print "ok       outcome-hip4-uniffi on ${target} links no HTTP client, runtime or TLS"
      fi
      dates=$(leaks "$time_re" -p outcome-hip4-uniffi --target "$target")
      if [[ -n "$dates" ]]; then
        print -u2 "leaked   outcome-hip4-uniffi links on ${target}: ${dates//$'\n'/, }"
        failed=1
      else
        print "ok       outcome-hip4-uniffi on ${target} links no template date or time-zone crates"
      fi
    done
    # A bare `cargo build --target ...` at the root builds the default members together;
    # if `uniffi-bindgen` were one of them, its features would unify into the library.
    tooling=$(leaks "$tooling_re" --target aarch64-apple-ios)
    if [[ -n "$tooling" ]]; then
      print -u2 "leaked   a bare root build (default members) links: ${tooling//$'\n'/, }"
      failed=1
    else
      print "ok       a bare root build (default members) links no bindgen tooling"
    fi
    exit "$failed"

# Regenerate the checked-in Swift and Kotlin bindings from the library.
bindings:
    mobile/scripts/check-bindings.sh --write

# Fail if the checked-in Swift and Kotlin bindings differ from what the library generates.
bindings-check:
    mobile/scripts/check-bindings.sh

# Build mobile/swift/OutcomeHip4FFI.xcframework (iOS device, iOS simulator, macOS). macOS only.
ios *args:
    mobile/scripts/build-ios.sh {{args}}

# Build the XCFramework, then run the Swift package's tests on the Mac and on an iOS simulator.
ios-test: ios
    cd mobile/swift && swift test
    mobile/scripts/test-ios-sim.sh

# Build the Android libraries (arm64-v8a, x86_64) and the host library. Needs cargo-ndk 4.1.2, ANDROID_NDK_HOME.
android *args:
    mobile/scripts/build-android.sh {{args}}

# Kotlin tests on the JVM, 16 KB page check of the test APK, then tests on a running device or emulator.
android-test: android
    cd mobile/android && ./gradlew testDebugUnitTest assembleDebugAndroidTest
    mobile/scripts/check-16kb.sh mobile/android/build/outputs/apk/androidTest/debug/outcome-hip4-debug-androidTest.apk
    cd mobile/android && ./gradlew connectedDebugAndroidTest
