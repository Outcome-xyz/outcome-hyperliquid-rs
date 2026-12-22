#!/usr/bin/env node
// Writes the `modify` with `alwaysPlace` reference vectors (vectors/modify-always-place.json)
// to stdout by driving `@outcome.xyz/hip4`'s `trading.modifyOrder` with `alwaysPlace: true`,
// signed by the throwaway agent key of the other vector files.
//
// The orders, order ids and nonces are those of the Python SDK's `alwaysPlace` vectors in
// ../trading-vectors.json, so the two references can be compared one for one.
//
// Generated offline: the SDK's request to /exchange is intercepted and answered locally, so
// nothing leaves the machine and nothing is ever submitted.
//
// Usage: HIP4_NODE_MODULES=<dir> node generate-modify-always-place-vectors.mjs > vectors/modify-always-place.json
// where <dir> is a node_modules folder holding viem 2.48.1 and @outcome.xyz/hip4 1.7.0.

import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const modules = process.env.HIP4_NODE_MODULES;
if (!modules) {
  console.error("set HIP4_NODE_MODULES to a node_modules folder with @outcome.xyz/hip4 and viem");
  process.exit(2);
}
const load = (relative) => import(pathToFileURL(path.join(modules, relative)).href);
const version = (pkg) =>
  JSON.parse(fs.readFileSync(path.join(modules, pkg, "package.json"), "utf8")).version;

const VIEM = "2.48.1";
if (version("viem") !== VIEM) {
  console.error(`viem is ${version("viem")}; the vectors are pinned to ${VIEM}`);
  process.exit(2);
}
const SDK = "1.7.0";
if (version("@outcome.xyz/hip4") !== SDK) {
  console.error(`hip4 is ${version("@outcome.xyz/hip4")}; the vectors are pinned to ${SDK}`);
  process.exit(2);
}

const hip4 = await load("@outcome.xyz/hip4/dist/index.js");
const { privateKeyToAccount } = await load("viem/_esm/accounts/index.js");
const { hashTypedData } = await load("viem/_esm/index.js");

// Throwaway keys, the same as the other vector files. Never fund them.
const USER_KEY = `0x${"11".repeat(32)}`;
const AGENT_KEY = `0x${"22".repeat(32)}`;
const user = privateKeyToAccount(USER_KEY);
const agent = privateKeyToAccount(AGENT_KEY);

// The SDK reads Date.now() once per action, as the nonce; each case sets it.
let clock = 0;
Date.now = () => clock;

// Answer the exchange locally and keep what would have been posted.
let posted = [];
globalThis.fetch = async (url, init) => {
  if (!String(url).endsWith("/exchange")) {
    throw new Error(`unexpected request to ${url}`);
  }
  posted.push(init.body);
  return new Response(JSON.stringify({ status: "ok", response: { type: "default" } }), {
    status: 200,
    headers: { "content-type": "application/json" },
  });
};

// Record the typed data the SDK hands the agent key.
let shown = [];
const signer = {
  address: agent.address,
  signTypedData: async (typedData) => {
    shown.push(typedData);
    return agent.signTypedData(typedData);
  },
};

async function adapter(isMainnet) {
  const a = hip4.createHIP4Adapter({ testnet: !isMainnet });
  await a.auth.initAuth(user.address, signer);
  return a;
}

// [mainnet, name, params, core input, nonce]: the Python SDK's `alwaysPlace` cases.
const GTC_BUY = {
  marketId: "1480",
  outcome: "#14800",
  side: "buy",
  type: "limit",
  price: "0.210000",
  amount: "150",
  timeInForce: "GTC",
  orderId: "123456789",
};
const ALO_SELL = {
  marketId: "1480",
  outcome: "#14801",
  side: "sell",
  type: "limit",
  price: "0.45",
  amount: "8",
  timeInForce: "ALO",
  orderId: "123456789012",
};
const core = (oid, asset, isBuy, price, size, tif) => ({
  kind: "modify",
  oid,
  order: { asset, isBuy, price, size, reduceOnly: false, tif },
  alwaysPlace: true,
});
const BASE = 1_794_400_001_000;
const cases = [
  [true, "modify always_place", GTC_BUY, core(123456789, 100014800, true, "0.210000", "150", "Gtc"), BASE],
  [true, "modify always_place, order id above 2^32", ALO_SELL, core(123456789012, 100014801, false, "0.45", "8", "Alo"), BASE + 1],
  [false, "modify always_place", GTC_BUY, core(123456789, 100014800, true, "0.210000", "150", "Gtc"), BASE + 2],
  [false, "modify always_place, order id above 2^32", ALO_SELL, core(123456789012, 100014801, false, "0.45", "8", "Alo"), BASE + 3],
];

const vectors = [];
for (const [isMainnet, name, base, coreInput, nonce] of cases) {
  posted = [];
  shown = [];
  clock = nonce;
  const params = { ...base, alwaysPlace: true };
  const result = await (await adapter(isMainnet)).trading.modifyOrder(params);
  if (!result.success || posted.length !== 1 || shown.length !== 1) {
    throw new Error(`${name}: ${JSON.stringify(result)}`);
  }
  const request = JSON.parse(posted[0]);
  if (request.nonce !== nonce) {
    throw new Error(`${name}: nonce ${request.nonce}, want ${nonce}`);
  }
  const typedData = shown[0];
  vectors.push({
    name,
    signedBy: "agent",
    isMainnet,
    input: { call: "trading.modifyOrder", params },
    coreInput,
    action: request.action,
    // The posted text, key order included: `a` must be the last key.
    actionJson: JSON.stringify(request.action),
    nonce,
    vaultAddress: request.vaultAddress ?? null,
    actionHash: typedData.message.connectionId,
    agentDigest: hashTypedData(typedData),
    signature: request.signature,
  });
}

const header = {
  generatedBy: "crates/hip4/tests/parity/hip4/generate-modify-always-place-vectors.mjs",
  regenerateWith: "HIP4_NODE_MODULES=<dir> node crates/hip4/tests/parity/hip4/generate-modify-always-place-vectors.mjs",
  sdk: SDK,
  viem: VIEM,
  note: "Generated offline: no request leaves the machine. Keys are throwaway test keys; never fund them. Do not edit by hand.",
  keys: {
    userPrivateKey: USER_KEY,
    userAddress: user.address,
    agentPrivateKey: AGENT_KEY,
    agentAddress: agent.address,
  },
};
const plain = (_, value) => (typeof value === "bigint" ? Number(value) : value);
process.stdout.write(`${JSON.stringify({ ...header, vectors }, plain, 2)}\n`);
