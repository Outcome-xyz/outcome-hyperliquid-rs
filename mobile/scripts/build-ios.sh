#!/usr/bin/env bash
# Builds mobile/swift/OutcomeHip4FFI.xcframework (the static library of
# outcome-hip4-uniffi for iOS devices, the iOS simulator and Apple-silicon Macs, with the C
# header and module map of module OutcomeHip4FFI) and copies the vector files the Swift
# tests read. macOS only; needs Xcode and the three Rust targets.
#
#   mobile/scripts/build-ios.sh                  build the XCFramework
#   mobile/scripts/build-ios.sh --release-zip    also write dist/OutcomeHip4FFI.xcframework.zip
#
# Phone builds are always `-p outcome-hip4-uniffi`: a `--workspace` build would unify the
# binding generator's features into the library (see `just mobile::tree-check`).
set -euo pipefail

release_zip=0
case "${1:-}" in
  "") ;;
  --release-zip) release_zip=1 ;;
  *) echo "usage: mobile/scripts/build-ios.sh [--release-zip]" >&2; exit 2 ;;
esac

if [[ "$(uname -s)" != Darwin ]]; then
  echo "mobile/scripts/build-ios.sh needs macOS and Xcode" >&2
  exit 1
fi

cd "$(dirname "$0")/../.."
root=$(pwd)

name=OutcomeHip4FFI
targets=(aarch64-apple-ios aarch64-apple-ios-sim aarch64-apple-darwin)
xcframework=$root/mobile/swift/$name.xcframework
vectors=$root/mobile/swift/Tests/OutcomeHip4Tests/Vectors

# shellcheck source=mobile/scripts/phone-build-env.sh
source mobile/scripts/phone-build-env.sh
rustflags=$(phone_rustflags)
for target in "${targets[@]}"; do
  CARGO_ENCODED_RUSTFLAGS=$rustflags IPHONEOS_DEPLOYMENT_TARGET=17.0 MACOSX_DEPLOYMENT_TARGET=14.0 \
    cargo build --locked --release -p outcome-hip4-uniffi --target "$target"
done

# Cargo's own answer for the target directory, so CARGO_TARGET_DIR and build.target-dir
# are honoured.
target_dir=$(cargo metadata --locked --format-version 1 --no-deps \
  | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
if [[ -z "$target_dir" ]]; then
  echo "could not read the target directory from cargo metadata" >&2
  exit 1
fi
lib_of() { echo "$target_dir/$1/release/liboutcome_hip4_uniffi.a"; }
ios_lib=$(lib_of aarch64-apple-ios)
libs=()
for target in "${targets[@]}"; do libs+=("$(lib_of "$target")"); done
assert_no_host_paths "${libs[@]}"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# The header and module map, once, from the device library. They sit one directory down
# (Headers/OutcomeHip4FFI/): Xcode copies every library XCFramework's Headers/ into one
# shared include directory, so a module.modulemap at the top would collide with another
# static-library XCFramework's in the same app.
headers=$tmp/Headers
cargo run --quiet --locked -p uniffi-bindgen --bin uniffi-bindgen-swift -- \
  --headers --modulemap \
  --module-name "$name" --modulemap-filename module.modulemap \
  "$ios_lib" "$headers/$name"
# A library XCFramework needs the plain form; `framework module` is for .framework bundles.
if ! head -1 "$headers/$name/module.modulemap" | grep -qx "module $name {"; then
  echo "unexpected module map:" >&2
  cat "$headers/$name/module.modulemap" >&2
  exit 1
fi

args=()
for target in "${targets[@]}"; do
  args+=(-library "$(lib_of "$target")" -headers "$headers")
done
rm -rf "$xcframework"
xcodebuild -create-xcframework "${args[@]}" -output "$xcframework" >/dev/null
# xcodebuild lists the slices in Info.plist in no fixed order; sort them so the same
# libraries always give the same XCFramework (and the same release checksum).
python3 -I -c '
import plistlib, sys
path = sys.argv[1]
with open(path, "rb") as f:
    info = plistlib.load(f)
info["AvailableLibraries"].sort(key=lambda lib: lib["LibraryIdentifier"])
with open(path, "wb") as f:
    plistlib.dump(info, f, sort_keys=True)
' "$xcframework/Info.plist"
cp LICENSE "$xcframework/LICENSE"
echo "built    mobile/swift/$name.xcframework"

# The vector files the Swift tests read, from where the Rust tests read them.
rm -rf "$vectors"
mkdir -p "$vectors"
cp crates/hip4/tests/parity/trading-vectors.json \
  crates/hip4/tests/parity/hip4/vectors/l1-actions.json \
  crates/hip4/tests/parity/hip4/vectors/user-signed.json \
  crates/hip4/tests/parity/hip4/vectors/price-format.json \
  crates/hip4/tests/parity/hip4/vectors/send-to-evm.json \
  crates/hip4/tests/parity/hip4/vectors/modify-always-place.json \
  "$vectors/"
echo "copied   the vector files to mobile/swift/Tests/OutcomeHip4Tests/Vectors"

for target in "${targets[@]}"; do
  kb=$(( ($(stat -f %z "$(lib_of "$target")") + 1023) / 1024 ))
  echo "size     $target liboutcome_hip4_uniffi.a: ${kb} KB"
done

if ((release_zip)); then
  mkdir -p dist
  zip=$root/dist/$name.xcframework.zip
  rm -f "$zip"
  # The XCFramework at the top level of the archive, as SwiftPM's remote binaryTarget expects.
  # Reproducible: fixed mtimes, sorted entries, no extra attributes, so the same libraries
  # always give the same checksum.
  (
    cd mobile/swift
    find "$name.xcframework" -exec env TZ=UTC touch -h -t 200001010000.00 {} +
    find "$name.xcframework" | LC_ALL=C sort | TZ=UTC zip -q -X -y -D "$zip" -@
  )
  echo "wrote    dist/$name.xcframework.zip"
  echo "checksum $(cd mobile/swift && swift package compute-checksum "$zip")"
fi

# The checked-in Swift bindings were generated from the host library; regenerate them from
# the iOS library and require the same bytes.
mobile/scripts/check-bindings.sh --library "$ios_lib"
