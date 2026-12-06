#!/usr/bin/env node
// Writes the `sendToEvmWithData` reference vectors (vectors/send-to-evm.json) to stdout by
// driving `@outcome.xyz/hip4`'s `wallet.sendUsdcToEvm`, the call the Outcome web app makes to
// withdraw USDC through Circle CCTP, with a throwaway key.
//
// Generated offline: the SDK's request to /exchange is intercepted and answered locally, so
// nothing leaves the machine and nothing is ever submitted.
//
// Usage: HIP4_NODE_MODULES=<dir> node generate-send-to-evm-vectors.mjs > vectors/send-to-evm.json
// where <dir> is a node_modules folder holding @outcome.xyz/hip4 1.4.0 and viem 2.48.1.
// `just parity::hip4-check` installs both into a temporary folder and diffs the output.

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

const SDK = "1.4.0";
const VIEM = "2.48.1";
for (const [pkg, want] of [["@outcome.xyz/hip4", SDK], ["viem", VIEM]]) {
  if (version(pkg) !== want) {
    console.error(`${pkg} is ${version(pkg)}; the vectors are pinned to ${want}`);
    process.exit(2);
  }
}

const hip4 = await load("@outcome.xyz/hip4/dist/index.js");
const { privateKeyToAccount } = await load("viem/_esm/accounts/index.js");
const { hashTypedData } = await load("viem/_esm/index.js");

// Throwaway key, the same user key as vectors/user-signed.json. Never fund it.
const USER_KEY = `0x${"11".repeat(32)}`;
const user = privateKeyToAccount(USER_KEY);

// A fixed clock, so nonces are reproducible. The SDK reads Date.now() once per action.
let clock = 1_794_400_100_000;
Date.now = () => clock++;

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

// Record the typed data the SDK hands the wallet.
let shown = [];
const wallet = {
  address: user.address,
  signTypedData: async (typedData) => {
    shown.push(typedData);
    return user.signTypedData(typedData);
  },
};

function adapter(isMainnet) {
  const a = hip4.createHIP4Adapter({ testnet: !isMainnet });
  a.wallet.setSigner(wallet);
  return a;
}

// The web app's call (apps/web/hooks/withdrawal/use-execute-withdraw-cctp.ts): `amount` is the
// withdrawal plan's two-decimal wire amount, `destinationChainId` the destination's CCTP domain,
// `gasLimit` 350000 (`DEFAULT_GAS_LIMIT`), `data` "0x", `sourceDex` "spot", hex encoding. The
// recipient is passed as the user typed it, so both lowercase and checksummed text occur.
const CHECKSUMMED = "0x19E7E376E7C213B7E7e7e46cc70A5dD086DAff2A"; // the throwaway user
const LOWER = "0x6967d7acd1ec5f210e9590666498e0cc5d13a843";
const cases = [
  [true, "Arbitrum, the $2 minimum", "2.00", LOWER, 3],
  [true, "Ethereum, checksummed recipient", "9.79", CHECKSUMMED, 0],
  [true, "Base", "1234.56", LOWER, 6],
  [true, "OP Mainnet", "15.40", CHECKSUMMED, 2],
  [true, "Unichain", "100.00", LOWER, 10],
  [true, "Linea", "0.01", LOWER, 11],
  [true, "World Chain", "250000.99", CHECKSUMMED, 14],
  [false, "Arbitrum Sepolia, the $2 minimum", "2.00", LOWER, 3],
  [false, "Sepolia, checksummed recipient", "50.25", CHECKSUMMED, 0],
  [false, "Base Sepolia", "7.10", LOWER, 6],
  [false, "OP Sepolia", "3.33", CHECKSUMMED, 2],
];

const GAS_LIMIT = 350_000;
const vectors = [];
for (const [isMainnet, label, amount, recipient, domain] of cases) {
  posted = [];
  shown = [];
  const params = {
    amount,
    destinationRecipient: recipient,
    destinationChainId: domain,
    gasLimit: GAS_LIMIT,
    data: "0x",
    sourceDex: "spot",
    addressEncoding: "hex",
  };
  const result = await adapter(isMainnet).wallet.sendUsdcToEvm(params);
  if (!result.success || posted.length !== 1 || shown.length !== 1) {
    throw new Error(`${label}: ${JSON.stringify(result)}`);
  }
  const actionJson = JSON.stringify(JSON.parse(posted[0]).action);
  const request = JSON.parse(posted[0]);
  const typedData = shown[0];
  const signatureHex = await user.signTypedData(typedData);
  vectors.push({
    name: `sendUsdcToEvm ${amount} to domain ${domain}, ${label} (${isMainnet ? "mainnet" : "testnet"})`,
    signedBy: "user",
    isMainnet,
    input: { call: "wallet.sendUsdcToEvm", params },
    coreInput: {
      kind: "sendUsdcToEvm",
      amount,
      destinationRecipient: recipient,
      destinationDomain: domain,
      gasLimit: GAS_LIMIT,
      nonce: request.nonce,
    },
    typedData,
    digest: hashTypedData(typedData),
    signatureHex,
    request,
    action: request.action,
    actionJson,
    signature: request.signature,
  });
}

const header = {
  generatedBy: "crates/hip4/tests/parity/hip4/generate-send-to-evm-vectors.mjs",
  regenerateWith: "just parity::hip4-update",
  sdk: SDK,
  viem: VIEM,
  note: "Generated offline: no request leaves the machine. The key is a throwaway test key; never fund it. Do not edit by hand.",
  keys: { userPrivateKey: USER_KEY, userAddress: user.address },
};
// viem keeps uint64 typed-data values as numbers here; any BigInt would fit a JSON number.
const plain = (_, value) => (typeof value === "bigint" ? Number(value) : value);
process.stdout.write(`${JSON.stringify({ ...header, vectors }, plain, 2)}\n`);
