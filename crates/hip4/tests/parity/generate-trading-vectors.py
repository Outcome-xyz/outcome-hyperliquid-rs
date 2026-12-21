#!/usr/bin/env python3
"""Reference vectors for the trading actions and their signatures.

Generates `trading-vectors.json`, which `tests/parity_python.rs` asserts against.
Every hash, digest and signature comes from the Hyperliquid Python SDK
(`hyperliquid.utils.signing`) and eth_account, so the trading and signer crates
are pinned to the reference implementation rather than to themselves.

Each vector carries the core's input (`coreInput`), the action the core must
build from it, and what signing that action must give:

- `l1`: agent-signed actions (order, cancel, modify, setReferrer,
  agentSetAbstraction), each with its action hash, the phantom-`Agent` digest
  and the signature by the agent key.
- `alwaysPlace`: `modify` with Hyperliquid's `always_place` flag (`a: true`, last),
  as above, plus the HTTP client's `modify` and `batchModify` requests with the
  flag (`httpRequest` names the request in `orders.json` instead of a core input).
  They have their own nonces, so adding them left every other vector unchanged.
- `userSigned`: the two wallet-signed approvals (approveAgent,
  approveBuilderFee), each with its EIP-712 digest and the signature by the
  user key.

Two choices differ from the SDK's own helpers, both to match what hip4 and the
app post:

- User-signed actions carry the Arbitrum `signatureChainId` per network
  (`0xa4b1` mainnet, `0x66eee` testnet). The SDK's `sign_user_signed_action`
  forces `0x66eee` on both, so the payload is built with `user_signed_payload`
  directly.
- `r` and `s` are written as `0x` and 64 hex digits. The SDK prints minimal
  hex; the number is the same.

The JSON goes to stdout and nothing else does; the vector counts go to stderr.
Generated with hyperliquid-python-sdk 0.24.1 and eth-account 0.13.7 (pinned in
the justfile). Run with the Python SDK installed:

    python3 tests/parity/generate-trading-vectors.py > tests/parity/trading-vectors.json
"""

import json
import sys
from pathlib import Path
from decimal import ROUND_HALF_UP, Decimal

from eth_account import Account
from eth_account.messages import encode_typed_data
from eth_utils import keccak

from hyperliquid.utils.signing import (
    action_hash,
    construct_phantom_agent,
    l1_payload,
    order_request_to_order_wire,
    order_wires_to_order_action,
    sign_l1_action,
    user_signed_payload,
)
from hyperliquid.utils.types import Cloid

# Throwaway keys. Never fund these.
USER_KEY = "0x" + "11" * 32
AGENT_KEY = "0x" + "22" * 32
USER = Account.from_key(USER_KEY)
AGENT = Account.from_key(AGENT_KEY)

BASE_NONCE = 1_794_400_000_000

BUILDER = "0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704"
SUBS = [
    "0x1563915e194d8cfba1943570603f7606a3115508",
    "0x19e7e376e7c213b7e7e7e46cc70a5dd086daff2a",
    "0x00000000000000000000000000000000000000aa",
    "0x7e5f4552091a69125d5dfcb7b8c2659029395bdf",
    "0x2b5ad5c4795c026514f8317c7a215e218dccd6cf",
]

# Outcome 1480, sides 0 and 1: 100_000_000 + outcome * 10 + side.
YES = 100_014_800
NO = 100_014_801
CLOID = "0x0123456789abcdef0123456789abcdef"
# Above 2^32, as real order ids are, so the 64-bit msgpack integer is pinned.
BIG_OID = 123_456_789_012
SMALL_OID = 123_456_789

APPROVE_AGENT_TYPES = [
    {"name": "hyperliquidChain", "type": "string"},
    {"name": "agentAddress", "type": "address"},
    {"name": "agentName", "type": "string"},
    {"name": "nonce", "type": "uint64"},
]
APPROVE_BUILDER_FEE_TYPES = [
    {"name": "hyperliquidChain", "type": "string"},
    {"name": "maxFeeRate", "type": "string"},
    {"name": "builder", "type": "address"},
    {"name": "nonce", "type": "uint64"},
]


def outcome_price(raw):
    """The generator's own rendering of hip4's `formatOutcomePrice` for prices
    below 1: five decimals, half-up, trailing zeros dropped. Every raw price here
    is below 1. This rounding is not the SDK's (the SDK has no outcome-price
    helper), so it is only a second implementation; tie and edge prices are pinned
    by the hip4 vectors in `hip4/vectors/price-format.json`."""
    value = Decimal(raw)
    assert Decimal(0) <= value < Decimal(1), raw
    text = f"{value.quantize(Decimal('0.00001'), rounding=ROUND_HALF_UP):f}"
    return text.rstrip("0").rstrip(".") if "." in text else text


def padded(signature):
    return {
        "r": "0x" + format(int(signature["r"], 16), "064x"),
        "s": "0x" + format(int(signature["s"], 16), "064x"),
        "v": signature["v"],
    }


def typed_digest(payload):
    """The EIP-712 digest a wallet signs, assembled from eth_account's signable
    parts rather than its private hashing helper. Version byte 0x01 is EIP-712."""
    signable = encode_typed_data(full_message=payload)
    return "0x" + keccak(b"\x19" + signable.version + signable.header + signable.body).hex()


def order(asset, is_buy, price, size, tif, reduce_only=False, cloid=None):
    """One order as the core is given it, and its wire form from the SDK."""
    core = {
        "asset": asset,
        "isBuy": is_buy,
        "price": price,
        "size": size,
        "reduceOnly": reduce_only,
        "tif": tif,
    }
    request = {
        "coin": "unused",
        "is_buy": is_buy,
        "sz": float(size),
        "limit_px": float(outcome_price(price)),
        "order_type": {"limit": {"tif": tif}},
        "reduce_only": reduce_only,
    }
    if cloid is not None:
        core["cloid"] = cloid
        request["cloid"] = Cloid.from_str(cloid)
    wire = order_request_to_order_wire(request, asset)
    # The rounding above is ours; the SDK only confirms that its float rendering
    # prints the same text back, so the wire string is the one it would sign.
    assert wire["p"] == outcome_price(price), (wire["p"], price)
    assert wire["s"] == size, (wire["s"], size)
    return core, wire


def order_action(orders, builder=None):
    core = {"kind": "order", "orders": [c for c, _ in orders]}
    wire_builder = None
    if builder is not None:
        address, fee, subs = builder
        core["builder"] = {
            "address": address,
            "fee": fee,
            "subBuilders": [{"address": a, "share": s} for a, s in subs],
        }
        wire_builder = {"b": address, "f": fee}
        if subs:
            wire_builder["s"] = [{"b": a, "s": s} for a, s in subs]
    return core, order_wires_to_order_action([w for _, w in orders], wire_builder)


def cancel_action(cancels):
    core = {"kind": "cancel", "cancels": [{"asset": a, "oid": o} for a, o in cancels]}
    return core, {"type": "cancel", "cancels": [{"a": a, "o": o} for a, o in cancels]}


def modify_action(oid, single):
    # The single `modify` shape is hip4's (`trading.modifyOrder`), not the SDK's:
    # SDK 0.24.1 only builds `batchModify`. The SDK still hashes and signs it, and
    # the hip4 vectors pin the shape itself.
    core_order, wire_order = single
    return {"kind": "modify", "oid": oid, "order": core_order}, {
        "type": "modify",
        "oid": oid,
        "order": wire_order,
    }


def always_place(case):
    """Hyperliquid's `always_place` on a modify: `a: true`, written last. Assembled here,
    like `modify` itself: SDK 0.24.1 never writes `a`, but it hashes and signs it."""
    core, action = case
    core = {**core, "alwaysPlace": True}
    return core, {**action, "a": True}


def http_fixture(kind):
    """The HTTP client's recorded `modify` or `batchModify` request (`orders.json`), with
    `a: true` added last, at that fixture's nonce."""
    fixture = json.loads((Path(__file__).parent / "orders.json").read_text())
    return fixture[kind]["action"] | {"a": True}, fixture["nonce"]


def set_referrer(code):
    # As `Exchange.set_referrer` builds it.
    return {"kind": "setReferrer", "code": code}, {"type": "setReferrer", "code": code}


def agent_set_abstraction(abstraction):
    # As `Exchange.agent_set_abstraction` builds it.
    return {"kind": "agentSetAbstraction", "abstraction": abstraction}, {
        "type": "agentSetAbstraction",
        "abstraction": abstraction,
    }


L1_CASES = [
    ("order buy Ioc, builder fee 0",
     order_action([order(YES, True, "0.2484", "25", "Ioc")], (BUILDER, 0, []))),
    ("order buy, builder fee 10, one sub-builder",
     order_action([order(YES, True, "0.248449", "25", "Ioc")], (BUILDER, 10, [(SUBS[0], 25_000)]))),
    ("order sell Ioc, no builder",
     order_action([order(NO, False, "0.31250", "40", "Ioc")])),
    ("order buy Gtc",
     order_action([order(YES, True, "0.21", "150", "Gtc")])),
    ("order sell Alo",
     order_action([order(NO, False, "0.78", "12.5", "Alo")])),
    ("order buy FrontendMarket at 0.99999",
     order_action([order(YES, True, "0.99999", "10", "FrontendMarket")], (BUILDER, 0, []))),
    ("order sell FrontendMarket at 0.00001",
     order_action([order(YES, False, "0.00001", "10", "FrontendMarket")], (BUILDER, 0, []))),
    ("order with a cloid",
     order_action([order(YES, True, "0.5", "20", "Gtc", cloid=CLOID)])),
    ("order reduce-only sell",
     order_action([order(YES, False, "0.6", "20", "Ioc", reduce_only=True)])),
    ("order two-order batch",
     order_action([order(YES, True, "0.4", "10", "Gtc"), order(NO, True, "0.55", "10", "Gtc")])),
    ("order five sub-builders summing to 100,000",
     order_action([order(YES, True, "0.3", "30", "Ioc")],
                  (BUILDER, 10, list(zip(SUBS, [10_000, 15_000, 20_000, 25_000, 30_000]))))),
    ("cancel one", cancel_action([(YES, SMALL_OID)])),
    ("cancel two", cancel_action([(YES, SMALL_OID), (NO, SMALL_OID + 1)])),
    ("cancel order id above 2^32", cancel_action([(YES, BIG_OID)])),
    ("modify", modify_action(SMALL_OID, order(YES, True, "0.210000", "150", "Gtc"))),
    ("modify order id above 2^32", modify_action(BIG_OID, order(NO, False, "0.45", "8", "Alo"))),
    ("setReferrer", set_referrer("OUTCOME")),
    ("agentSetAbstraction", agent_set_abstraction("u")),
]


# Modify with `always_place`. Their own nonce range, so the vectors above keep theirs.
ALWAYS_PLACE_NONCE = BASE_NONCE + 1_000
ALWAYS_PLACE_CASES = [
    ("modify always_place",
     always_place(modify_action(SMALL_OID, order(YES, True, "0.210000", "150", "Gtc")))),
    ("modify always_place, order id above 2^32",
     always_place(modify_action(BIG_OID, order(NO, False, "0.45", "8", "Alo")))),
]
# The HTTP client's requests with `always_place`, testnet as their fixture is.
ALWAYS_PLACE_REQUESTS = ["modify", "batchModify"]


def l1_vector(index, name, is_mainnet, core, action, nonce=None):
    if nonce is None:
        nonce = BASE_NONCE + index
    hashed = action_hash(action, None, nonce, None)
    signature = sign_l1_action(AGENT, action, None, nonce, None, is_mainnet)
    vector = {"name": name, "isMainnet": is_mainnet}
    vector.update({"coreInput": core} if isinstance(core, dict) else {"httpRequest": core})
    return vector | {
        "action": action,
        "nonce": nonce,
        "actionHash": "0x" + hashed.hex(),
        "agentDigest": typed_digest(l1_payload(construct_phantom_agent(hashed, is_mainnet))),
        "signature": padded(signature),
    }


def user_signed_vector(name, is_mainnet, core, action, primary_type, types):
    payload = user_signed_payload(primary_type, types, action)
    signed = USER.sign_message(encode_typed_data(full_message=payload))
    return {
        "name": name,
        "isMainnet": is_mainnet,
        "coreInput": core,
        "action": action,
        "digest": typed_digest(payload),
        "signature": {
            "r": "0x" + format(signed.r, "064x"),
            "s": "0x" + format(signed.s, "064x"),
            "v": signed.v,
        },
    }


def network(is_mainnet):
    # Our signatureChainId per network; see the module docstring.
    return ("0xa4b1", "Mainnet") if is_mainnet else ("0x66eee", "Testnet")


def approve_agent(nonce, is_mainnet, name="Outcome-1a2b3c4d"):
    chain_id, chain = network(is_mainnet)
    agent = AGENT.address.lower()
    action = {
        "type": "approveAgent",
        "signatureChainId": chain_id,
        "hyperliquidChain": chain,
        "agentAddress": agent,
        "agentName": name,
        "nonce": nonce,
    }
    core = {"kind": "approveAgent", "agentAddress": agent, "agentName": name, "nonce": nonce}
    return user_signed_vector(
        "approveAgent", is_mainnet, core, action,
        "HyperliquidTransaction:ApproveAgent", APPROVE_AGENT_TYPES,
    )


def approve_builder_fee(nonce, is_mainnet, rate="1%"):
    chain_id, chain = network(is_mainnet)
    action = {
        "type": "approveBuilderFee",
        "signatureChainId": chain_id,
        "hyperliquidChain": chain,
        "maxFeeRate": rate,
        "builder": BUILDER,
        "nonce": nonce,
    }
    core = {"kind": "approveBuilderFee", "builderAddress": BUILDER, "maxFeeRate": rate, "nonce": nonce}
    return user_signed_vector(
        "approveBuilderFee", is_mainnet, core, action,
        "HyperliquidTransaction:ApproveBuilderFee", APPROVE_BUILDER_FEE_TYPES,
    )


# The approval inputs hip4's own typed-data helpers were hashed with; the parity test
# checks these digests against hip4's too, so the three implementations agree.
HIP4_APPROVAL_CASES = [
    (approve_agent, 1, {"name": "Outcome-1a2b3c4d"}),
    (approve_agent, 1_733_212_800_000, {"name": "Outcome valid_until 1767225600000"}),
    (approve_builder_fee, 1, {"rate": "1%"}),
    (approve_builder_fee, 1_733_212_800_000, {"rate": "0.1%"}),
]


def main():
    l1 = []
    user_signed = []
    index = 0
    for is_mainnet in (True, False):
        for name, (core, action) in L1_CASES:
            l1.append(l1_vector(index, name, is_mainnet, core, action))
            index += 1
        for build in (approve_agent, approve_builder_fee):
            user_signed.append(build(BASE_NONCE + index, is_mainnet))
            index += 1
    for is_mainnet in (True, False):
        for build, nonce, extra in HIP4_APPROVAL_CASES:
            user_signed.append(build(nonce, is_mainnet, **extra))

    # Kept apart from `l1`, which every binding walks as plain actions: these need the flag.
    always = []
    for is_mainnet in (True, False):
        for name, (core, action) in ALWAYS_PLACE_CASES:
            nonce = ALWAYS_PLACE_NONCE + len(always)
            always.append(l1_vector(None, name, is_mainnet, core, action, nonce))
    for kind in ALWAYS_PLACE_REQUESTS:
        action, nonce = http_fixture(kind)
        always.append(l1_vector(None, f"{kind} always_place, HTTP client request", False,
                                kind, action, nonce))

    out = {
        "generatedBy": "trading/tests/parity/generate-trading-vectors.py (hyperliquid-python-sdk)",
        "regenerateWith": "just parity::python-update",
        "keys": {
            "userPrivateKey": USER_KEY,
            "userAddress": USER.address,
            "agentPrivateKey": AGENT_KEY,
            "agentAddress": AGENT.address,
        },
        "alwaysPlace": always,
        "l1": l1,
        "userSigned": user_signed,
    }
    json.dump(out, sys.stdout, indent=2)
    sys.stdout.write("\n")
    print(f"alwaysPlace {len(always)}", file=sys.stderr)
    print(f"l1          {len(l1)}", file=sys.stderr)
    print(f"userSigned  {len(user_signed)}", file=sys.stderr)


def check_mobile():
    """Verify signing outputs for frozen mobile inputs using the Python reference."""
    directory = Path(__file__).parent / "hip4" / "vectors"
    rows = [
        row
        for name in ("l1-actions.json", "modify-always-place.json")
        for row in json.loads((directory / name).read_text())["vectors"]
    ]
    for row in rows:
        action, nonce, vault, mainnet = (row[k] for k in ("action", "nonce", "vaultAddress", "isMainnet"))
        hashed = action_hash(action, vault, nonce, None)
        digest = typed_digest(l1_payload(construct_phantom_agent(hashed, mainnet)))
        signature = padded(sign_l1_action(AGENT, action, vault, nonce, None, mainnet))
        if ("0x" + hashed.hex(), digest, signature) != (row["actionHash"], row["agentDigest"], row["signature"]):
            raise ValueError(f"mobile L1 signing mismatch: {row['name']}")
    for row in json.loads((directory / "user-signed.json").read_text())["vectors"]:
        action = row["action"]
        primary, fields = {
            "approveAgent": ("ApproveAgent", APPROVE_AGENT_TYPES),
            "approveBuilderFee": ("ApproveBuilderFee", APPROVE_BUILDER_FEE_TYPES),
        }[action["type"]]
        expected = user_signed_vector(row["name"], row["isMainnet"], row["coreInput"], action,
                                      "HyperliquidTransaction:" + primary, fields)
        if any(expected[k] != row[k] for k in ("digest", "signature")):
            raise ValueError(f"mobile approval signing mismatch: {row['name']}")
    print("ok       mobile action hashes, digests and signatures match the Python reference")


if __name__ == "__main__":
    if sys.argv[1:] == ["--check-mobile"]:
        check_mobile()
    else:
        main()
