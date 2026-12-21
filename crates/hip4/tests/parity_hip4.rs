//! Product regression tests for the frozen HIP-4 mobile action and price fixtures.

mod common;

use common::{any_order, b256, build_l1, build_user_signed, chain, label, str_of, u32_of, u64_of};
use outcome_hip::signing::{Context, agent_digest, connection_id};
use outcome_hip4::actions::{
    AgentAction, SendToEvmWithData, format_outcome_price, strip_zeros, usdc_token,
};
use serde_json::Value;

/// What the generator printed. A file that silently lost vectors fails here.
const L1_COUNT: usize = 42;
const USER_SIGNED_COUNT: usize = 12;
const PRICE_COUNT: usize = 53;
const STRIP_COUNT: usize = 13;
const SEND_TO_EVM_COUNT: usize = 11;
const ALWAYS_PLACE_COUNT: usize = 4;

fn l1_file() -> Value {
    serde_json::from_str(include_str!("parity/hip4/vectors/l1-actions.json")).unwrap()
}

fn user_signed_file() -> Value {
    serde_json::from_str(include_str!("parity/hip4/vectors/user-signed.json")).unwrap()
}

fn price_file() -> Value {
    serde_json::from_str(include_str!("parity/hip4/vectors/price-format.json")).unwrap()
}

fn send_to_evm_file() -> Value {
    serde_json::from_str(include_str!("parity/hip4/vectors/send-to-evm.json")).unwrap()
}

fn always_place_file() -> Value {
    serde_json::from_str(include_str!("parity/hip4/vectors/modify-always-place.json")).unwrap()
}

fn python_file() -> Value {
    serde_json::from_str(include_str!("parity/trading-vectors.json")).unwrap()
}

fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key]
        .as_array()
        .unwrap_or_else(|| panic!("{key} is an array"))
}

#[test]
fn hip4_headers_name_the_pinned_versions() {
    let python = python_file();
    for file in [l1_file(), user_signed_file(), price_file()] {
        assert_eq!(file["sdk"], "1.4.0");
        assert_eq!(file["viem"], "2.48.1");
        // The same throwaway keys as the Python vectors.
        assert_eq!(file["keys"], python["keys"]);
    }
}

#[test]
fn hip4_l1_vectors_match() {
    let file = l1_file();
    for vector in array(&file, "vectors") {
        let name = label(vector);
        let chain = chain(vector);
        assert_eq!(vector["signedBy"], "agent", "{name}");
        assert!(vector["vaultAddress"].is_null(), "{name}: no vault");
        // `preserve_order`: hip4's key order survives the round trip.
        let reference = serde_json::to_string(&vector["action"]).unwrap();

        let built = build_l1(&vector["coreInput"]);
        assert_eq!(built.to_json().unwrap(), reference, "{name}: built JSON");

        let parsed =
            AgentAction::from_json(&reference).unwrap_or_else(|e| panic!("{name}: from_json: {e}"));
        assert_eq!(parsed, built, "{name}: parsed equals built");

        let hash = connection_id(&parsed, Context::new(u64_of(vector, "nonce"))).unwrap();
        assert_eq!(hash, b256(vector, "actionHash"), "{name}: action hash");
        assert_eq!(
            agent_digest(chain, hash),
            b256(vector, "agentDigest"),
            "{name}: agent digest"
        );
    }
}

/// `trading.modifyOrder` with `alwaysPlace` from a hip4 build that has it: the core writes
/// the JSON hip4 posted, `a` last, byte for byte, and hashes it to hip4's hash; and hip4 and
/// the Python SDK agree on every hash, digest and signature for the same modify and nonce.
#[test]
fn hip4_always_place_vectors_match() {
    let file = always_place_file();
    let python = python_file();
    assert_eq!(file["keys"], python["keys"]);
    assert_eq!(file["viem"], "2.48.1");
    assert!(
        file["sdk"].as_str().unwrap().starts_with("1.7.0"),
        "a hip4 build with alwaysPlace"
    );
    let vectors = array(&file, "vectors");
    assert_eq!(vectors.len(), ALWAYS_PLACE_COUNT);
    for vector in vectors {
        let name = label(vector);
        let chain = chain(vector);
        assert_eq!(vector["signedBy"], "agent", "{name}");
        assert!(vector["vaultAddress"].is_null(), "{name}: no vault");
        assert_eq!(vector["input"]["params"]["alwaysPlace"], true, "{name}");
        let posted = str_of(vector, "actionJson");
        assert!(posted.ends_with(r#","a":true}"#), "{name}: `a` is last");

        let built = build_l1(&vector["coreInput"]);
        assert_eq!(built.to_json().unwrap(), posted, "{name}: built JSON");
        let parsed =
            AgentAction::from_json(posted).unwrap_or_else(|e| panic!("{name}: from_json: {e}"));
        assert_eq!(parsed, built, "{name}: parsed equals built");

        let hash = connection_id(&parsed, Context::new(u64_of(vector, "nonce"))).unwrap();
        assert_eq!(hash, b256(vector, "actionHash"), "{name}: action hash");
        assert_eq!(
            agent_digest(chain, hash),
            b256(vector, "agentDigest"),
            "{name}: agent digest"
        );

        let reference = array(&python, "alwaysPlace")
            .iter()
            .find(|p| p["name"] == vector["name"] && p["isMainnet"] == vector["isMainnet"])
            .unwrap_or_else(|| panic!("{name}: no Python vector"));
        for key in ["action", "nonce", "actionHash", "agentDigest", "signature"] {
            assert_eq!(
                vector[key], reference[key],
                "{name}: {key} differs from Python"
            );
        }
    }
}

#[test]
fn hip4_user_signed_vectors_match() {
    let file = user_signed_file();
    for vector in array(&file, "vectors") {
        let name = label(vector);
        assert_eq!(vector["signedBy"], "user", "{name}");
        let request = &vector["request"];
        // The top-level copies are what hip4 posted.
        assert_eq!(vector["action"], request["action"], "{name}: action");
        assert_eq!(
            vector["signature"], request["signature"],
            "{name}: signature"
        );
        assert_eq!(
            request["nonce"], vector["coreInput"]["nonce"],
            "{name}: request nonce"
        );
        // The signature hip4 posted is the wallet's hex signature split, byte for byte.
        let sig = &vector["signature"];
        let joined = format!(
            "0x{}{}{:02x}",
            &str_of(sig, "r")[2..],
            &str_of(sig, "s")[2..],
            u64_of(sig, "v")
        );
        assert_eq!(joined, str_of(vector, "signatureHex"), "{name}: split");

        let (json, digest) = build_user_signed(&vector["coreInput"], chain(vector));
        assert_eq!(
            json,
            serde_json::to_string(&vector["action"]).unwrap(),
            "{name}: built JSON"
        );
        assert_eq!(digest, b256(vector, "digest"), "{name}: digest");
    }
}

/// `wallet.sendUsdcToEvm` as the Outcome web app calls it: the core writes the JSON hip4
/// posted, byte for byte, and the digest viem hashed from the typed data hip4 showed the wallet.
#[test]
fn hip4_send_to_evm_vectors_match() {
    let file = send_to_evm_file();
    assert_eq!(file["sdk"], "1.4.0");
    assert_eq!(file["viem"], "2.48.1");
    assert_eq!(
        file["keys"]["userAddress"],
        python_file()["keys"]["userAddress"]
    );
    let vectors = array(&file, "vectors");
    assert_eq!(vectors.len(), SEND_TO_EVM_COUNT);
    for vector in vectors {
        let name = label(vector);
        assert_eq!(vector["signedBy"], "user", "{name}");
        let request = &vector["request"];
        assert_eq!(vector["action"], request["action"], "{name}: action");
        assert_eq!(
            vector["signature"], request["signature"],
            "{name}: signature"
        );
        let core = &vector["coreInput"];
        assert_eq!(request["nonce"], core["nonce"], "{name}: request nonce");
        // The web's own call carries the inputs the core takes, and nothing else varies.
        let params = &vector["input"]["params"];
        assert_eq!(params["amount"], core["amount"], "{name}: amount");
        assert_eq!(
            params["destinationRecipient"], core["destinationRecipient"],
            "{name}: recipient"
        );
        assert_eq!(
            params["destinationChainId"], core["destinationDomain"],
            "{name}: domain"
        );
        assert_eq!(params["gasLimit"], core["gasLimit"], "{name}: gas limit");
        assert_eq!(params["data"], "0x", "{name}: data");
        assert_eq!(params["sourceDex"], "spot", "{name}: source dex");
        assert_eq!(params["addressEncoding"], "hex", "{name}: encoding");

        let chain = chain(vector);
        let built = SendToEvmWithData::usdc(
            chain,
            str_of(core, "amount"),
            str_of(core, "destinationRecipient"),
            u32_of(core, "destinationDomain"),
            u64_of(core, "gasLimit"),
            u64_of(core, "nonce"),
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            serde_json::to_string(&built).unwrap(),
            str_of(vector, "actionJson"),
            "{name}: built JSON"
        );
        assert_eq!(
            built.digest().unwrap(),
            b256(vector, "digest"),
            "{name}: digest"
        );
        assert_eq!(built.token(), usdc_token(chain), "{name}: token");
        assert_eq!(
            built.token(),
            str_of(&vector["action"], "token"),
            "{name}: token"
        );
    }
}

#[test]
fn hip4_price_text_matches() {
    let file = price_file();
    for case in array(&file, "vectors") {
        let price = str_of(case, "price");
        assert_eq!(
            format_outcome_price(price).unwrap(),
            str_of(case, "formatted"),
            "formatOutcomePrice({price:?})"
        );
    }
    for case in array(&file, "stripZeros") {
        let input = str_of(case, "input");
        assert_eq!(
            strip_zeros(input),
            str_of(case, "output"),
            "stripZeros({input:?})"
        );
    }
}

#[test]
fn hip4_vector_counts() {
    assert_eq!(array(&l1_file(), "vectors").len(), L1_COUNT);
    assert_eq!(
        array(&user_signed_file(), "vectors").len(),
        USER_SIGNED_COUNT
    );
    let prices = price_file();
    assert_eq!(array(&prices, "vectors").len(), PRICE_COUNT);
    assert_eq!(array(&prices, "stripZeros").len(), STRIP_COUNT);
}

/// Every case the hip4 set is meant to hold is there, on both networks.
#[test]
fn hip4_vector_set_covers_every_case() {
    let file = l1_file();
    let l1 = array(&file, "vectors");
    let has = |pred: &dyn Fn(&Value) -> bool| {
        [true, false].iter().all(|&mainnet| {
            l1.iter()
                .any(|x| x["isMainnet"].as_bool() == Some(mainnet) && pred(x))
        })
    };
    let action = |pred: &'static dyn Fn(&Value) -> bool| move |x: &Value| pred(&x["action"]);

    for tif in ["Gtc", "Alo", "Ioc", "FrontendMarket"] {
        assert!(
            has(&|x: &Value| any_order(&x["action"], |o| o["t"]["limit"]["tif"] == tif)),
            "{tif}"
        );
    }
    assert!(
        has(&action(
            &|a| a["type"] == "order" && a.get("builder").is_none()
        )),
        "no builder"
    );
    for subs in [1, 5] {
        assert!(
            has(&|x: &Value| x["action"]["builder"]["s"]
                .as_array()
                .is_some_and(|s| s.len() == subs)),
            "{subs} sub-builders"
        );
    }
    assert!(
        has(&action(
            &|a| a["builder"].is_object() && a["builder"].get("s").is_none()
        )),
        "builder without sub-builders"
    );
    assert!(
        has(&action(&|a| a["builder"]["f"] == 1000)),
        "the largest builder fee"
    );
    assert!(
        has(&action(
            &|a| a["type"] == "order" && a["orders"].as_array().unwrap().len() == 2
        )),
        "two-order batch"
    );
    assert!(
        has(&|x: &Value| x["input"]["params"]["skipMinNotionalCheck"] == true),
        "an order under $1"
    );
    let big = 1_u64 << 32;
    assert!(
        has(&|x: &Value| x["action"]["type"] == "cancel"
            && array(&x["action"], "cancels")
                .iter()
                .any(|c| c["o"].as_u64().unwrap() > big)),
        "cancel oid above 2^32"
    );
    assert!(
        has(&|x: &Value| x["action"]["type"] == "modify"
            && x["action"]["oid"].as_u64().unwrap() > big),
        "modify oid above 2^32"
    );
    for kind in ["setReferrer", "agentSetAbstraction"] {
        assert!(has(&|x: &Value| x["action"]["type"] == kind), "{kind}");
    }

    let file = user_signed_file();
    let user = array(&file, "vectors");
    for kind in ["approveAgent", "approveBuilderFee"] {
        for (mainnet, chain_id) in [(true, "0xa4b1"), (false, "0x66eee")] {
            assert!(
                user.iter()
                    .any(|x| x["isMainnet"].as_bool() == Some(mainnet)
                        && x["action"]["type"] == kind
                        && x["action"]["signatureChainId"] == chain_id),
                "{kind} {chain_id}"
            );
        }
    }

    // Prices at both edges, and half-way ties below and above 1.
    let prices = price_file();
    let formatted = |price: &str| {
        array(&prices, "vectors")
            .iter()
            .find(|c| c["price"] == price)
            .map_or_else(
                || panic!("no price case {price}"),
                |c| str_of(c, "formatted").to_owned(),
            )
    };
    for (price, want) in [
        ("0.000004", "0"),
        ("0.000005", "0.00001"),
        ("0.999995", "1"),
        ("0.999996", "1"),
        ("0.123455", "0.12346"),
        ("1.23455", "1.2346"),
        ("99999.5", "100000"),
    ] {
        assert_eq!(formatted(price), want, "{price}");
    }
}
