set shell := ["zsh", "-cu"]

[private]
default:
    @just --list parity

# Check the parity vectors still match the Hyperliquid Python SDK.
python-check:
    #!/usr/bin/env zsh
    # The vectors are the only thing tying this SDK to the protocol rather than to
    # its own opinion of the protocol, so a silent drift from the reference is the
    # one failure worth catching automatically. Nothing else needs Python: the
    # vectors are committed, and `just test` reads them from the repository.
    set -euo pipefail
    # Generator and committed file, in pairs. A generator writes the JSON to stdout
    # and anything else to stderr.
    pairs=(
      crates/hip/tests/parity/generate-deployer-vectors.py  crates/hip/tests/parity/deployer-vectors.json
      crates/hip4/tests/parity/generate-deployer-vectors.py crates/hip4/tests/parity/deployer-vectors.json
      crates/hip4/tests/parity/generate-trading-vectors.py   crates/hip4/tests/parity/trading-vectors.json
    )
    venv=$(mktemp -d)/venv
    trap 'rm -rf "$(dirname "$venv")"' EXIT
    print "installing the reference SDK"
    python3 -m venv "$venv"
    # Pinned, and bumped on purpose: the committed vectors were generated with exactly
    # these, so a red run means the code moved, not the reference.
    "$venv/bin/pip" install --quiet hyperliquid-python-sdk==0.24.1 eth-account==0.13.7
    drifted=0
    for generator file in "${pairs[@]}"; do
      out=$(mktemp)
      "$venv/bin/python" "$generator" > "$out"
      if diff -q "$file" "$out" >/dev/null; then
        print "ok       $file matches the reference"
      else
        print -u2 "drifted  $file differs from the reference:"
        diff "$file" "$out" >&2 || true
        drifted=1
      fi
      rm -f "$out"
    done
    "$venv/bin/python" crates/hip4/tests/parity/generate-trading-vectors.py --check-mobile
    exit "$drifted"

# Rewrite the parity vectors from the reference.
python-update:
    #!/usr/bin/env zsh
    # Review the diff before committing: a change here changes what every
    # signature in the suite is checked against.
    set -euo pipefail
    pairs=(
      crates/hip/tests/parity/generate-deployer-vectors.py  crates/hip/tests/parity/deployer-vectors.json
      crates/hip4/tests/parity/generate-deployer-vectors.py crates/hip4/tests/parity/deployer-vectors.json
      crates/hip4/tests/parity/generate-trading-vectors.py   crates/hip4/tests/parity/trading-vectors.json
    )
    venv=$(mktemp -d)/venv
    trap 'rm -rf "$(dirname "$venv")"' EXIT
    python3 -m venv "$venv"
    "$venv/bin/pip" install --quiet hyperliquid-python-sdk==0.24.1 eth-account==0.13.7
    for generator file in "${pairs[@]}"; do
      "$venv/bin/python" "$generator" > "$file"
      print "updated  $file"
    done
    print "review with: git diff"

# Check the withdrawal and `always_place` vectors still match the Outcome web SDK (`@outcome.xyz/hip4`). Needs Node and npm.
hip4-check:
    #!/usr/bin/env zsh
    # The other hip4 vector files are frozen captures; these have committed generators.
    # Pinned, like the Python reference: a red run means the code moved, not the reference.
    set -euo pipefail
    # Generator, vector file and the hip4 version it was generated with, in threes.
    dir=crates/hip4/tests/parity/hip4
    sets=(
      generate-send-to-evm-vectors.mjs         send-to-evm.json         1.4.0
      generate-modify-always-place-vectors.mjs modify-always-place.json 1.7.0
    )
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    drifted=0
    for generator name version in "${sets[@]}"; do
      file="$dir/vectors/$name"
      print "installing hip4 $version"
      npm install --silent --no-audit --no-fund --prefix "$work/$version" "@outcome.xyz/hip4@$version" viem@2.48.1
      HIP4_NODE_MODULES="$work/$version/node_modules" node "$dir/$generator" > "$work/$name"
      if diff -q "$file" "$work/$name" >/dev/null; then
        print "ok       $file matches the reference"
      else
        print -u2 "drifted  $file differs from the reference:"
        diff "$file" "$work/$name" >&2 || true
        drifted=1
      fi
    done
    exit "$drifted"

# Rewrite the withdrawal and `always_place` vectors from the Outcome web SDK. Needs Node and npm.
hip4-update:
    #!/usr/bin/env zsh
    # Review the diff before committing.
    set -euo pipefail
    dir=crates/hip4/tests/parity/hip4
    sets=(
      generate-send-to-evm-vectors.mjs         send-to-evm.json         1.4.0
      generate-modify-always-place-vectors.mjs modify-always-place.json 1.7.0
    )
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    for generator name version in "${sets[@]}"; do
      npm install --silent --no-audit --no-fund --prefix "$work/$version" "@outcome.xyz/hip4@$version" viem@2.48.1
      HIP4_NODE_MODULES="$work/$version/node_modules" node "$dir/$generator" > "$work/$name"
      # Only after the generator succeeded, so a failed run leaves the file alone.
      cp "$work/$name" "$dir/vectors/$name"
      print "updated  $dir/vectors/$name"
    done
    print "review with: git diff"
