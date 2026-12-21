//! The binding API, called from Rust exactly as Swift and Kotlin call it, against both
//! reference vector sets (the Hyperliquid Python SDK's and `@outcome.xyz/hip4` `1.4.0`'s,
//! including the web app's USDC withdrawal), and against the inputs it must refuse.

use outcome_hip4_uniffi::{
    AccountAbstraction, BuilderInput, CancelInput, CoreError, MAX_INPUT_BYTES, Network, OrderInput,
    SubBuilderInput, TimeInForce, agent_address, approve_agent_typed_data,
    approve_builder_fee_typed_data, build_agent_set_abstraction, build_cancel_action,
    build_modify_action, build_order_action_with_builder, build_set_referrer, core_version,
    format_outcome_price, recover_address, send_usdc_to_evm_typed_data, sign_agent_action,
};
use serde_json::Value;

/// The throwaway agent key of both vector sets (`0x22…22`). Never fund it.
const AGENT_KEY: [u8; 32] = [0x22; 32];

fn python() -> Value {
    serde_json::from_str(include_str!(
        "../../../crates/hip4/tests/parity/trading-vectors.json"
    ))
    .unwrap()
}

fn hip4_l1() -> Value {
    serde_json::from_str(include_str!(
        "../../../crates/hip4/tests/parity/hip4/vectors/l1-actions.json"
    ))
    .unwrap()
}

fn hip4_user_signed() -> Value {
    serde_json::from_str(include_str!(
        "../../../crates/hip4/tests/parity/hip4/vectors/user-signed.json"
    ))
    .unwrap()
}

fn hip4_always_place() -> Value {
    serde_json::from_str(include_str!(
        "../../../crates/hip4/tests/parity/hip4/vectors/modify-always-place.json"
    ))
    .unwrap()
}

fn hip4_send_to_evm() -> Value {
    serde_json::from_str(include_str!(
        "../../../crates/hip4/tests/parity/hip4/vectors/send-to-evm.json"
    ))
    .unwrap()
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("{key} is a string"))
}

fn u64_of(value: &Value, key: &str) -> u64 {
    value[key]
        .as_u64()
        .unwrap_or_else(|| panic!("{key} is an integer"))
}

fn u32_of(value: &Value, key: &str) -> u32 {
    u32::try_from(u64_of(value, key)).unwrap()
}

fn network(vector: &Value) -> Network {
    if vector["isMainnet"].as_bool().unwrap() {
        Network::Mainnet
    } else {
        Network::Testnet
    }
}

fn tif(text: &str) -> TimeInForce {
    match text {
        "Gtc" => TimeInForce::Gtc,
        "Alo" => TimeInForce::Alo,
        "Ioc" => TimeInForce::Ioc,
        "FrontendMarket" => TimeInForce::FrontendMarket,
        other => panic!("unknown tif {other}"),
    }
}

/// One order of a `coreInput`, its price formatted first as the app does.
fn order_input(order: &Value) -> OrderInput {
    OrderInput {
        asset: u64_of(order, "asset"),
        is_buy: order["isBuy"].as_bool().unwrap(),
        price: format_outcome_price(str_of(order, "price")).unwrap(),
        size: str_of(order, "size").to_owned(),
        reduce_only: order["reduceOnly"].as_bool().unwrap(),
        tif: tif(str_of(order, "tif")),
        cloid: order["cloid"].as_str().map(str::to_owned),
    }
}

fn builder_input(builder: &Value) -> BuilderInput {
    BuilderInput {
        address: str_of(builder, "address").to_owned(),
        fee: u32_of(builder, "fee"),
        sub_builders: builder["subBuilders"]
            .as_array()
            .unwrap()
            .iter()
            .map(|sub| SubBuilderInput {
                address: str_of(sub, "address").to_owned(),
                share: u32_of(sub, "share"),
            })
            .collect(),
    }
}

/// The action JSON the binding builds from a vector's `coreInput`.
fn build(core: &Value) -> String {
    match str_of(core, "kind") {
        "order" => build_order_action_with_builder(
            &core["orders"]
                .as_array()
                .unwrap()
                .iter()
                .map(order_input)
                .collect::<Vec<_>>(),
            core.get("builder").map(builder_input),
        ),
        "cancel" => build_cancel_action(
            &core["cancels"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| CancelInput {
                    asset: u64_of(c, "asset"),
                    oid: u64_of(c, "oid"),
                })
                .collect::<Vec<_>>(),
        ),
        "modify" => build_modify_action(
            u64_of(core, "oid"),
            &order_input(&core["order"]),
            // Written only as `true`; absent means off.
            match core.get("alwaysPlace") {
                None => false,
                Some(Value::Bool(true)) => true,
                Some(other) => panic!("alwaysPlace {other}"),
            },
        ),
        "setReferrer" => build_set_referrer(str_of(core, "code")),
        "agentSetAbstraction" => build_agent_set_abstraction(match str_of(core, "abstraction") {
            "i" => AccountAbstraction::Disabled,
            "u" => AccountAbstraction::UnifiedAccount,
            "p" => AccountAbstraction::PortfolioMargin,
            other => panic!("unknown abstraction {other}"),
        }),
        other => panic!("unknown kind {other}"),
    }
    .unwrap_or_else(|e| panic!("build {core}: {e}"))
}

/// Checks one agent-signed vector through the binding: build, then sign the reference text.
fn check_l1(vector: &Value) {
    let name = str_of(vector, "name");
    let built: Value = serde_json::from_str(&build(&vector["coreInput"])).unwrap();
    assert_eq!(built, vector["action"], "{name}: action");

    let reference = serde_json::to_string(&vector["action"]).unwrap();
    let signed = sign_agent_action(
        &reference,
        u64_of(vector, "nonce"),
        network(vector),
        &AGENT_KEY,
    )
    .unwrap_or_else(|e| panic!("{name}: sign: {e}"));
    assert_eq!(
        signed.action_hash,
        str_of(vector, "actionHash"),
        "{name}: hash"
    );
    let sig = &vector["signature"];
    assert_eq!(signed.signature.r, str_of(sig, "r"), "{name}: r");
    assert_eq!(signed.signature.s, str_of(sig, "s"), "{name}: s");
    assert_eq!(u64::from(signed.signature.v), u64_of(sig, "v"), "{name}: v");
}

/// Checks one wallet-signed approval through the binding: the action JSON and the digest.
fn check_user_signed(vector: &Value) {
    let name = str_of(vector, "name");
    let core = &vector["coreInput"];
    let built = match str_of(core, "kind") {
        "approveAgent" => approve_agent_typed_data(
            str_of(core, "agentAddress"),
            str_of(core, "agentName"),
            u64_of(core, "nonce"),
            network(vector),
        ),
        "approveBuilderFee" => approve_builder_fee_typed_data(
            str_of(core, "builderAddress"),
            str_of(core, "maxFeeRate"),
            u64_of(core, "nonce"),
            network(vector),
        ),
        other => panic!("unknown kind {other}"),
    }
    .unwrap_or_else(|e| panic!("{name}: {e}"));
    let action: Value = serde_json::from_str(&built.action_json).unwrap();
    assert_eq!(action, vector["action"], "{name}: action");
    assert_eq!(built.digest, str_of(vector, "digest"), "{name}: digest");
}

#[test]
fn python_and_hip4_vectors_through_the_binding_api() {
    let python = python();
    let hip4_l1 = hip4_l1();
    let hip4_user_signed = hip4_user_signed();
    let sets = [
        (&python["l1"], &python["userSigned"]),
        (&hip4_l1["vectors"], &hip4_user_signed["vectors"]),
    ];
    let mut counts = (0, 0);
    for (l1, user_signed) in sets {
        for vector in l1.as_array().unwrap() {
            check_l1(vector);
            counts.0 += 1;
        }
        for vector in user_signed.as_array().unwrap() {
            check_user_signed(vector);
            counts.1 += 1;
        }
    }
    // Python 36 + hip4 42 agent actions; 12 + 12 approvals. A file that lost vectors fails.
    assert_eq!(counts, (78, 24));
}

/// `modify` with `always_place` through the binding, from both references: built with the
/// flag, the JSON has `a: true` last; the reference text signs to the reference signature.
#[test]
fn always_place_vectors_through_the_binding_api() {
    let python = python();
    let hip4 = hip4_always_place();
    let mut count = 0;
    for vector in python["alwaysPlace"]
        .as_array()
        .unwrap()
        .iter()
        .chain(hip4["vectors"].as_array().unwrap())
        // The HTTP client's requests have no core input; `batchModify` is not a binding action.
        .filter(|v| v.get("coreInput").is_some())
    {
        assert_eq!(vector["coreInput"]["alwaysPlace"], true);
        check_l1(vector);
        count += 1;
    }
    // Python 4 + hip4 4 modifies with the flag.
    assert_eq!(count, 8);
}

#[test]
fn build_modify_action_writes_always_place_only_when_set() {
    let order = OrderInput {
        asset: 100_014_800,
        is_buy: true,
        price: "0.21".to_owned(),
        size: "150".to_owned(),
        reduce_only: false,
        tif: TimeInForce::Gtc,
        cloid: None,
    };
    let plain = r#"{"type":"modify","oid":123456789,"order":{"a":100014800,"b":true,"p":"0.21","s":"150","r":false,"t":{"limit":{"tif":"Gtc"}}}}"#;
    assert_eq!(
        build_modify_action(123_456_789, &order, false).unwrap(),
        plain
    );
    let always = build_modify_action(123_456_789, &order, true).unwrap();
    assert_eq!(
        always,
        format!(r#"{},"a":true}}"#, &plain[..plain.len() - 1])
    );
    assert!(sign_agent_action(&always, 1, Network::Mainnet, &AGENT_KEY).is_ok());
    // `a` is left out when off, never sent as `false`.
    let written_false = always.replace(r#""a":true"#, r#""a":false"#);
    match sign_agent_action(&written_false, 1, Network::Mainnet, &AGENT_KEY) {
        Err(CoreError::InvalidInput { .. }) => {}
        other => panic!("{written_false}: {other:?}"),
    }
}

/// The web app's USDC withdrawals through the binding: the action JSON byte for byte, the
/// digest, and the web wallet's signature recovering to the account over that digest.
#[test]
fn hip4_send_to_evm_vectors_through_the_binding_api() {
    let file = hip4_send_to_evm();
    let user = str_of(&file["keys"], "userAddress").to_lowercase();
    let vectors = file["vectors"].as_array().unwrap();
    for vector in vectors {
        let name = str_of(vector, "name");
        let core = &vector["coreInput"];
        let built = send_usdc_to_evm_typed_data(
            str_of(core, "amount"),
            str_of(core, "destinationRecipient"),
            u32_of(core, "destinationDomain"),
            u64_of(core, "gasLimit"),
            u64_of(core, "nonce"),
            network(vector),
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            built.action_json,
            str_of(vector, "actionJson"),
            "{name}: action"
        );
        assert_eq!(built.digest, str_of(vector, "digest"), "{name}: digest");
        let signature = alloy_primitives::hex::decode(str_of(vector, "signatureHex")).unwrap();
        let digest = alloy_primitives::hex::decode(&built.digest).unwrap();
        assert_eq!(
            recover_address(signature, digest).unwrap(),
            user,
            "{name}: the web signature recovers to the account"
        );
    }
    assert_eq!(vectors.len(), 11);
}

#[test]
fn send_usdc_to_evm_refuses_bad_input() {
    let recipient = "0x19e7e376e7c213b7e7e7e46cc70a5dd086daff2a";
    let refused = |amount: &str, recipient: &str, gas_limit: u64| {
        matches!(
            send_usdc_to_evm_typed_data(amount, recipient, 3, gas_limit, 1, Network::Mainnet),
            Err(CoreError::InvalidInput { .. })
        )
    };
    for amount in ["", "0", "0.00", "-2", "1e3", "2.", "1.000000001", "2\n"] {
        assert!(refused(amount, recipient, 350_000), "{amount:?}");
    }
    for bad in [
        "0x12",
        "0x19E7E376E7C213B7E7e7e46cc70A5dD086DAff2a",
        "0x0000000000000000000000000000000000000000",
    ] {
        assert!(refused("2.00", bad, 350_000), "{bad:?}");
    }
    assert!(refused("2.00", recipient, 0), "zero gas");
    // An agent key never signs a withdrawal, even one the core built.
    let built =
        send_usdc_to_evm_typed_data("2.00", recipient, 3, 350_000, 1, Network::Mainnet).unwrap();
    assert!(matches!(
        sign_agent_action(&built.action_json, 1, Network::Mainnet, &AGENT_KEY),
        Err(CoreError::UnsupportedAction { kind }) if kind == "sendToEvmWithData"
    ));
}

#[test]
fn agent_address_of_throwaway_key() {
    assert_eq!(
        agent_address(&AGENT_KEY).unwrap(),
        "0x1563915e194d8cfba1943570603f7606a3115508"
    );
}

/// A sample agent action the key tests sign.
fn sample_action() -> String {
    build_set_referrer("OUTCOME").unwrap()
}

#[test]
fn binding_refuses_bad_key_lengths() {
    let mut keys: Vec<Vec<u8>> = vec![
        vec![],
        vec![0x22; 31],
        vec![0x22; 33],
        vec![0x22; 64],
        vec![0; 32],
        vec![0xff; 32],
    ];
    // The group order n itself: the smallest value at or above n.
    keys.push(
        alloy_hex("fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141").to_vec(),
    );
    for key in &keys {
        let address = agent_address(key).unwrap_err();
        let signed = sign_agent_action(&sample_action(), 1, Network::Mainnet, key).unwrap_err();
        for e in [address, signed] {
            assert!(
                matches!(e, CoreError::InvalidKey),
                "{} bytes: {e:?}",
                key.len()
            );
            let text = format!("{e:?} {e}");
            assert!(!text.contains("2222"), "key bytes in {text}");
            assert!(!text.contains("ffff"), "key bytes in {text}");
        }
    }
}

fn alloy_hex(text: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap();
    }
    out
}

#[test]
fn a_key_slice_inside_a_larger_buffer_signs_like_the_key() {
    // What a platform hands over when the key sits at an offset in a larger buffer: the
    // binding reads exactly the slice it is given.
    let mut buffer = vec![0xee; 8];
    buffer.extend_from_slice(&AGENT_KEY);
    buffer.extend_from_slice(&[0xdd; 8]);
    let action = sample_action();
    let fresh = sign_agent_action(&action, 7, Network::Testnet, &AGENT_KEY).unwrap();
    let sliced = sign_agent_action(&action, 7, Network::Testnet, &buffer[8..40]).unwrap();
    assert_eq!(fresh, sliced);
    // The whole buffer is not a key.
    assert!(matches!(
        sign_agent_action(&action, 7, Network::Testnet, &buffer),
        Err(CoreError::InvalidKey)
    ));
}

#[test]
fn sign_agent_action_refuses_unknown_type() {
    let batch = r#"{"type":"batchModify","modifies":[]}"#;
    let e = sign_agent_action(batch, 1, Network::Mainnet, &AGENT_KEY).unwrap_err();
    assert!(
        matches!(&e, CoreError::UnsupportedAction { kind } if kind == "batchModify"),
        "{e:?}"
    );
}

#[test]
fn unsupported_action_escapes_control_characters_in_the_type() {
    // JSON `\n` and `\u0000` decode to a real newline and NUL; the message must not carry them.
    // Also DEL (U+007F) and the line separator U+2028, which some log viewers break on.
    let odd = r#"{"type":"a\nb\u0000c\u001bd\u007fe\u2028f","x":1}"#;
    let e = sign_agent_action(odd, 1, Network::Mainnet, &AGENT_KEY).unwrap_err();
    let CoreError::UnsupportedAction { kind } = &e else {
        panic!("{e:?}");
    };
    assert_eq!(kind, r"a\nb\0c\u{1b}d\u{7f}e\u{2028}f");
    let text = e.to_string();
    assert!(
        !text.chars().any(|c| c.is_control() || c == '\u{2028}'),
        "{text:?}"
    );
}

#[test]
fn unsupported_action_trims_a_long_type() {
    let long = format!(r#"{{"type":"{}","x":1}}"#, r"\n".repeat(10_000));
    let e = sign_agent_action(&long, 1, Network::Mainnet, &AGENT_KEY).unwrap_err();
    assert!(matches!(e, CoreError::UnsupportedAction { .. }), "{e:?}");
    let text = e.to_string();
    assert!(text.len() < 400, "{} bytes: {text}", text.len());
}

/// A valid order action in wire form, to mutate.
const ORDER: &str = r#"{"type":"order","orders":[{"a":100014800,"b":true,"p":"0.5","s":"10","r":false,"t":{"limit":{"tif":"Gtc"}}}],"grouping":"na"}"#;

#[test]
fn sign_agent_action_signs_the_wire_form() {
    assert!(sign_agent_action(ORDER, 1, Network::Mainnet, &AGENT_KEY).is_ok());
}

#[test]
fn sign_agent_action_refuses_a_struct_written_as_an_array() {
    // serde's derive would read the order from a JSON array; the strict reader must not.
    let as_array = r#"{"type":"order","orders":[[100014800,true,"0.5","10",false,{"limit":{"tif":"Gtc"}}]],"grouping":"na"}"#;
    let e = sign_agent_action(as_array, 1, Network::Mainnet, &AGENT_KEY).unwrap_err();
    assert!(matches!(e, CoreError::InvalidInput { .. }), "{e:?}");
}

#[test]
fn sign_agent_action_refuses_an_escaped_price() {
    // `"0\u002e5"` reads as "0.5" but is not the text the wire writes.
    let escaped = ORDER.replace(r#""p":"0.5""#, r#""p":"0\u002e5""#);
    assert_ne!(escaped, ORDER);
    let e = sign_agent_action(&escaped, 1, Network::Mainnet, &AGENT_KEY).unwrap_err();
    assert!(matches!(e, CoreError::InvalidInput { .. }), "{e:?}");
}

#[test]
fn sign_agent_action_refuses_other_non_wire_json() {
    for bad in [
        ORDER.replace(r#""p":"0.5""#, r#""p":"0.50""#),
        ORDER.replace(r#""grouping":"na""#, r#""grouping":"na","builder":null"#),
        ORDER.replace("100014800", "100014800.0"),
        ORDER.replace(r#""p":"0.5""#, r#""p":"0""#),
        format!("{ORDER}{{}}"),
        String::new(),
        "[]".to_owned(),
    ] {
        match sign_agent_action(&bad, 1, Network::Mainnet, &AGENT_KEY) {
            Err(CoreError::InvalidInput { .. }) => {}
            other => panic!("{bad}: {other:?}"),
        }
    }
}

#[test]
fn sign_agent_action_refuses_oversized_json() {
    // Whitespace pads a valid action past the cap; refused before it is read.
    let padded = format!("{ORDER}{}", " ".repeat(MAX_INPUT_BYTES));
    let e = sign_agent_action(&padded, 1, Network::Mainnet, &AGENT_KEY).unwrap_err();
    assert!(
        matches!(e, CoreError::InputTooLarge { len, max } if len == padded.len() as u64 && max == MAX_INPUT_BYTES as u64),
        "{e:?}"
    );
}

#[test]
fn errors_trim_long_echoed_input() {
    let long_code = "x".repeat(10_000);
    let e = build_cancel_action(&[]).unwrap_err();
    assert!(matches!(e, CoreError::InvalidInput { .. }));
    let price = format!("0.{long_code}");
    let e = format_outcome_price(&price).unwrap_err();
    let text = e.to_string();
    assert!(text.len() < 400, "{} bytes: {text}", text.len());
    let order = OrderInput {
        asset: 100_014_800,
        is_buy: true,
        price: format!("0.5{}", "0".repeat(10_000)),
        size: "1".to_owned(),
        reduce_only: false,
        tif: TimeInForce::Gtc,
        cloid: None,
    };
    let text = build_order_action_with_builder(&[order], None)
        .unwrap_err()
        .to_string();
    assert!(text.len() < 400, "{} bytes: {text}", text.len());
}

#[test]
fn builders_refuse_bad_input() {
    let order = |price: &str, size: &str| OrderInput {
        asset: 100_014_800,
        is_buy: true,
        price: price.to_owned(),
        size: size.to_owned(),
        reduce_only: false,
        tif: TimeInForce::Gtc,
        cloid: None,
    };
    for (price, size) in [("0.50", "1"), ("0", "1"), ("0.5", "0"), ("0.5", "1.0")] {
        assert!(
            matches!(
                build_order_action_with_builder(&[order(price, size)], None),
                Err(CoreError::InvalidInput { .. })
            ),
            "{price} {size}"
        );
    }
    let mut bad_asset = order("0.5", "1");
    bad_asset.asset = 1;
    assert!(build_order_action_with_builder(&[bad_asset], None).is_err());
    assert!(build_order_action_with_builder(&[], None).is_err());
    let mut bad_cloid = order("0.5", "1");
    bad_cloid.cloid = Some("0x1234".to_owned());
    assert!(build_order_action_with_builder(&[bad_cloid], None).is_err());
    for address in [
        "",
        "0x1234",
        "ab5dbc057628bc18523c4cdfc0e1e2ebdbecb704",
        "0xzz5dbc057628bc18523c4cdfc0e1e2ebdbecb704",
    ] {
        let builder = BuilderInput {
            address: address.to_owned(),
            fee: 10,
            sub_builders: vec![],
        };
        assert!(
            matches!(
                build_order_action_with_builder(&[order("0.5", "1")], Some(builder)),
                Err(CoreError::InvalidInput { .. })
            ),
            "{address:?}"
        );
    }
    assert!(build_set_referrer("").is_err());
    assert!(
        approve_builder_fee_typed_data(
            "0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704",
            "1.0%",
            1,
            Network::Mainnet
        )
        .is_err()
    );
    assert!(approve_agent_typed_data("0x12", "x", 1, Network::Mainnet).is_err());
}

#[test]
fn default_orders_sign_with_network_attribution() {
    let order = OrderInput {
        asset: 100_014_800,
        is_buy: true,
        price: "0.5".to_owned(),
        size: "10".to_owned(),
        reduce_only: false,
        tif: TimeInForce::Gtc,
        cloid: None,
    };
    for (network, expected) in [
        (
            Network::Mainnet,
            "0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704",
        ),
        (
            Network::Testnet,
            "0x6967d7acd1ec5f210e9590666498e0cc5d13a843",
        ),
    ] {
        let action =
            outcome_hip4_uniffi::build_order_action(std::slice::from_ref(&order), network).unwrap();
        let parsed: Value = serde_json::from_str(&action).unwrap();
        assert_eq!(
            parsed["builder"],
            serde_json::json!({"b":expected, "f":0,"s":[{"b":"0x51feebc79641338fd7250eb1c7dec610c99a46df","s":1}]})
        );
        sign_agent_action(&action, 1, network, &AGENT_KEY).unwrap();
    }
}

#[test]
fn a_checksummed_builder_is_written_lowercase() {
    let order = OrderInput {
        asset: 100_014_800,
        is_buy: true,
        price: "0.5".to_owned(),
        size: "10".to_owned(),
        reduce_only: false,
        tif: TimeInForce::Gtc,
        cloid: None,
    };
    let builder = BuilderInput {
        address: "0xAb5DBc057628Bc18523c4CDfc0e1E2eBDbeCB704".to_owned(),
        fee: 10,
        sub_builders: vec![],
    };
    let json = build_order_action_with_builder(&[order], Some(builder)).unwrap();
    assert!(
        json.ends_with(r#""builder":{"b":"0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704","f":10}}"#),
        "{json}"
    );
}

#[test]
fn core_version_is_the_crate_version() {
    assert_eq!(core_version(), env!("CARGO_PKG_VERSION"));
}

#[test]
fn invalid_input_escapes_control_characters_in_an_unknown_key() {
    // serde_json names an unknown field as given; a newline or NUL in it must not reach
    // the reason an app may log.
    let forged =
        r#"{"type":"cancel","cancels":[{"a":100014800,"o":1}],"x\n[ERROR] forged\u0000":1}"#;
    let e = sign_agent_action(forged, 1, Network::Mainnet, &AGENT_KEY).unwrap_err();
    let CoreError::InvalidInput { reason } = &e else {
        panic!("{e:?}");
    };
    assert!(!reason.chars().any(char::is_control), "{reason:?}");
    assert!(reason.contains(r"x\n[ERROR] forged\0"), "{reason:?}");
}

#[test]
fn every_text_input_is_capped() {
    let big = "1".repeat(MAX_INPUT_BYTES + 1);
    let address = "0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704";
    let too_large = |result: Result<String, CoreError>, what: &str| {
        assert!(
            matches!(result, Err(CoreError::InputTooLarge { max, .. }) if max == MAX_INPUT_BYTES as u64),
            "{what}"
        );
    };
    too_large(format_outcome_price(&big), "price text");
    too_large(build_set_referrer(&big), "referrer code");
    too_large(
        approve_agent_typed_data(address, &big, 1, Network::Mainnet).map(|a| a.action_json),
        "agent name",
    );
    too_large(
        approve_agent_typed_data(&big, "x", 1, Network::Mainnet).map(|a| a.action_json),
        "agent address",
    );
    too_large(
        approve_builder_fee_typed_data(address, &big, 1, Network::Mainnet).map(|a| a.action_json),
        "fee rate",
    );
    too_large(
        send_usdc_to_evm_typed_data(&big, address, 3, 350_000, 1, Network::Mainnet)
            .map(|a| a.action_json),
        "withdrawal amount",
    );
    too_large(
        send_usdc_to_evm_typed_data("2.00", &big, 3, 350_000, 1, Network::Mainnet)
            .map(|a| a.action_json),
        "withdrawal recipient",
    );
    let order = |price: &str, size: &str, cloid: Option<String>| OrderInput {
        asset: 100_014_800,
        is_buy: true,
        price: price.to_owned(),
        size: size.to_owned(),
        reduce_only: false,
        tif: TimeInForce::Gtc,
        cloid,
    };
    too_large(
        build_order_action_with_builder(&[order(&big, "1", None)], None),
        "price",
    );
    too_large(
        build_order_action_with_builder(&[order("0.5", &big, None)], None),
        "size",
    );
    too_large(
        build_order_action_with_builder(&[order("0.5", "1", Some(big.clone()))], None),
        "cloid",
    );
    too_large(
        build_modify_action(1, &order(&big, "1", None), false),
        "modify price",
    );
    // The cap is on the call's text in all, not on each string.
    let half = "1".repeat(MAX_INPUT_BYTES / 2 + 1);
    too_large(
        build_order_action_with_builder(&[order(&half, "1", None), order(&half, "1", None)], None),
        "two halves",
    );
    let builder = BuilderInput {
        address: big.clone(),
        fee: 10,
        sub_builders: vec![],
    };
    too_large(
        build_order_action_with_builder(&[order("0.5", "1", None)], Some(builder)),
        "builder address",
    );
    let builder = BuilderInput {
        address: address.to_owned(),
        fee: 10,
        sub_builders: vec![SubBuilderInput {
            address: big.clone(),
            share: 1,
        }],
    };
    too_large(
        build_order_action_with_builder(&[order("0.5", "1", None)], Some(builder)),
        "sub-builder address",
    );
}

#[test]
fn cancel_batch_output_fits_the_signing_budget() {
    let cancel = CancelInput {
        asset: 100_014_800,
        oid: u64::MAX,
    };
    let one = build_cancel_action(&[cancel]).unwrap();
    let two = build_cancel_action(&[cancel, cancel]).unwrap();
    let step = two.len() - one.len();
    let largest = 1 + (MAX_INPUT_BYTES - one.len()) / step;
    let batch = vec![cancel; largest + 1];
    let json = build_cancel_action(&batch[..largest]).unwrap();
    sign_agent_action(&json, 1, Network::Testnet, &AGENT_KEY).unwrap();
    assert!(matches!(
        build_cancel_action(&batch),
        Err(CoreError::InputTooLarge { .. })
    ));
    assert!(matches!(
        build_cancel_action(&vec![cancel; MAX_INPUT_BYTES / 13 + 1]),
        Err(CoreError::InputTooLarge { .. })
    ));
}
