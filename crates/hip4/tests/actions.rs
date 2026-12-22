//! The trading actions in wire form: JSON key order, the builder rules and the `MessagePack`
//! bytes the exchange hashes.

use alloy_primitives::{Address, B256, address, b256};
use outcome_hip::signing::{Chain, encode};
use outcome_hip4::actions::{
    Abstraction, AgentAction, AgentSetAbstraction, ApproveAgent, ApproveBuilderFee, AssetId,
    Builder, Cancel, CancelAction, Cloid, DEFAULT_CCTP_GAS_LIMIT, Error, MAX_SUB_BUILDERS,
    ModifyAction, Order, OrderAction, SUB_BUILDER_SHARE_TOTAL, SendToEvmWithData, SetReferrer,
    SubBuilder, Tif, USDC_TOKEN_MAINNET, USDC_TOKEN_TESTNET, WirePrice, WireSize, asset_id,
};
use serde::Serialize;

/// Checksummed on purpose: the wire must carry it lowercase.
const BUILDER: Address = address!("AB5DBC057628bc18523c4CdFc0e1E2eBDbEcB704");
const SUB_ONE: Address = address!("1563915e194D8CfBA1943570603F7606A3115508");
const SUB_TWO: Address = address!("00000000000000000000000000000000000000aA");
const CLOID: &str = "0x0123456789abcdef0123456789abcdef";
/// Above 2^32, as real order ids are.
const BIG_OID: u64 = 5_000_000_123;

fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap()
}

fn price(s: &str) -> WirePrice {
    WirePrice::parse(s).unwrap()
}

fn size(s: &str) -> WireSize {
    WireSize::parse(s).unwrap()
}

fn ioc_buy() -> Order {
    Order::limit(
        asset_id(1480, 0).unwrap(),
        true,
        price("0.2484"),
        size("25"),
        false,
        Tif::Ioc,
        None,
    )
    .unwrap()
}

#[test]
fn order_json_is_wire_order() {
    let a = OrderAction::new(
        vec![ioc_buy()],
        Some(Builder::new(BUILDER, 0, vec![]).unwrap()),
    )
    .unwrap();
    assert_eq!(
        json(&a),
        r#"{"type":"order","orders":[{"a":100014800,"b":true,"p":"0.2484","s":"25","r":false,"t":{"limit":{"tif":"Ioc"}}}],"grouping":"na","builder":{"b":"0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704","f":0}}"#
    );

    let no_builder = OrderAction::new(vec![ioc_buy()], None).unwrap();
    assert_eq!(
        json(&no_builder),
        r#"{"type":"order","orders":[{"a":100014800,"b":true,"p":"0.2484","s":"25","r":false,"t":{"limit":{"tif":"Ioc"}}}],"grouping":"na"}"#
    );
}

#[test]
fn sub_builders_follow_b_f_s() {
    let builder = Builder::new(
        BUILDER,
        10,
        vec![
            SubBuilder::new(SUB_ONE, 25_000).unwrap(),
            SubBuilder::new(SUB_TWO, 75_000).unwrap(),
        ],
    )
    .unwrap();
    let a = OrderAction::new(vec![ioc_buy()], Some(builder)).unwrap();
    assert!(
        json(&a).ends_with(
            r#""grouping":"na","builder":{"b":"0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704","f":10,"s":[{"b":"0x1563915e194d8cfba1943570603f7606a3115508","s":25000},{"b":"0x00000000000000000000000000000000000000aa","s":75000}]}}"#
        ),
        "{}",
        json(&a)
    );
}

#[test]
fn frontend_market_and_cloid() {
    let order = Order::limit(
        asset_id(1480, 1).unwrap(),
        false,
        price("0.00001"),
        size("0.5"),
        true,
        Tif::FrontendMarket,
        Some(Cloid::parse(CLOID).unwrap()),
    )
    .unwrap();
    assert_eq!(
        json(&order),
        r#"{"a":100014801,"b":false,"p":"0.00001","s":"0.5","r":true,"t":{"limit":{"tif":"FrontendMarket"}},"c":"0x0123456789abcdef0123456789abcdef"}"#
    );
    for (tif, text) in [
        (Tif::Gtc, "Gtc"),
        (Tif::Alo, "Alo"),
        (Tif::Ioc, "Ioc"),
        (Tif::FrontendMarket, "FrontendMarket"),
    ] {
        let order = Order::limit(
            asset_id(1, 0).unwrap(),
            true,
            price("0.99999"),
            size("1"),
            false,
            tif,
            None,
        )
        .unwrap();
        assert!(
            json(&order).ends_with(&format!(r#""t":{{"limit":{{"tif":"{text}"}}}}}}"#)),
            "{}",
            json(&order)
        );
    }
}

#[test]
fn cloid_rules() {
    assert_eq!(Cloid::parse(CLOID).unwrap().as_str(), CLOID);
    for bad in [
        "0x0123456789ABCDEF0123456789abcdef",
        "0x1234",
        "0123456789abcdef0123456789abcdef00",
        "0x0123456789abcdef0123456789abcdef0",
        "0x0123456789abcdef0123456789abcdeg",
        "0X0123456789abcdef0123456789abcdef",
        "",
    ] {
        assert!(matches!(Cloid::parse(bad), Err(Error::Cloid(_))), "{bad}");
    }
}

#[test]
fn cancel_modify_referrer_abstraction_json() {
    let asset = asset_id(1480, 0).unwrap();
    let cancel = CancelAction::new(vec![Cancel {
        a: asset,
        o: 123_456_789,
    }])
    .unwrap();
    assert_eq!(
        json(&cancel),
        r#"{"type":"cancel","cancels":[{"a":100014800,"o":123456789}]}"#
    );

    let modify = ModifyAction::new(123_456_789, ioc_buy()).unwrap();
    assert_eq!(
        json(&modify),
        r#"{"type":"modify","oid":123456789,"order":{"a":100014800,"b":true,"p":"0.2484","s":"25","r":false,"t":{"limit":{"tif":"Ioc"}}}}"#
    );

    assert!(!modify.is_always_place());

    // `a` is the last key, and present only when set.
    let always = ModifyAction::new(123_456_789, ioc_buy())
        .unwrap()
        .always_place();
    assert!(always.is_always_place());
    assert_eq!(always.oid(), 123_456_789);
    assert_eq!(always.order(), &ioc_buy());
    assert_eq!(
        json(&always),
        r#"{"type":"modify","oid":123456789,"order":{"a":100014800,"b":true,"p":"0.2484","s":"25","r":false,"t":{"limit":{"tif":"Ioc"}}},"a":true}"#
    );
    assert_eq!(always.clone().always_place(), always, "idempotent");

    assert_eq!(
        json(&SetReferrer::new("OUTCOME").unwrap()),
        r#"{"type":"setReferrer","code":"OUTCOME"}"#
    );
    assert!(matches!(
        SetReferrer::new(""),
        Err(Error::EmptyReferrerCode)
    ));

    for (mode, text) in [
        (Abstraction::Disabled, "i"),
        (Abstraction::UnifiedAccount, "u"),
        (Abstraction::PortfolioMargin, "p"),
    ] {
        assert_eq!(
            json(&AgentSetAbstraction::new(mode)),
            format!(r#"{{"type":"agentSetAbstraction","abstraction":"{text}"}}"#)
        );
    }

    assert!(matches!(
        CancelAction::new(vec![]),
        Err(Error::EmptyList(_))
    ));
    assert!(matches!(
        OrderAction::new(vec![], None),
        Err(Error::EmptyList(_))
    ));
}

#[test]
fn asset_id_rule() {
    assert_eq!(asset_id(1480, 1).unwrap().get(), 100_014_801);
    assert_eq!(asset_id(0, 0).unwrap().get(), 100_000_000);
    assert_eq!(
        asset_id(u32::MAX, 1).unwrap().get(),
        100_000_000 + u64::from(u32::MAX) * 10 + 1
    );
    assert!(matches!(asset_id(1480, 2), Err(Error::SideIndex(2))));
    assert!(matches!(
        AssetId::try_from(99_999_999),
        Err(Error::AssetId(99_999_999))
    ));
    assert!(matches!(
        AssetId::try_from(100_000_002),
        Err(Error::AssetId(100_000_002))
    ));
    assert!(matches!(AssetId::try_from(14_800), Err(Error::AssetId(_))));
    assert_eq!(AssetId::try_from(100_014_801).unwrap().get(), 100_014_801);

    // The highest id `asset_id` can make is the highest `TryFrom` takes.
    let max = 100_000_000 + u64::from(u32::MAX) * 10 + 1;
    assert_eq!(
        AssetId::try_from(max).unwrap(),
        asset_id(u32::MAX, 1).unwrap()
    );
    assert!(matches!(AssetId::try_from(max + 9), Err(Error::AssetId(_))));
    assert!(matches!(
        AssetId::try_from(u64::MAX - 4),
        Err(Error::AssetId(_))
    ));
}

#[test]
fn builder_rules() {
    // Checksummed input, lowercase output, for the builder and each sub-builder.
    let b = Builder::new(BUILDER, 3, vec![SubBuilder::new(SUB_ONE, 1).unwrap()]).unwrap();
    let text = json(&b);
    assert_eq!(text, text.to_lowercase());

    assert_eq!(
        json(&Builder::new(BUILDER, 7, vec![]).unwrap()),
        r#"{"b":"0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704","f":7}"#
    );

    let subs = |shares: &[u32]| -> Vec<SubBuilder> {
        shares
            .iter()
            .zip(1u8..)
            .map(|(&s, i)| SubBuilder::new(Address::repeat_byte(i), s).unwrap())
            .collect()
    };
    let self_split = SubBuilder::new(BUILDER, 1).unwrap();
    assert!(Builder::new(BUILDER, 0, vec![self_split]).is_err());
    let repeated = SubBuilder::new(SUB_ONE, 1).unwrap();
    assert!(Builder::new(BUILDER, 0, vec![repeated; 2]).is_err());
    assert_eq!(MAX_SUB_BUILDERS, 5);
    assert_eq!(SUB_BUILDER_SHARE_TOTAL, 100_000);
    assert!(matches!(
        Builder::new(BUILDER, 0, subs(&[1; 6])),
        Err(Error::SubBuilders(_))
    ));
    assert!(Builder::new(BUILDER, 0, subs(&[1; 5])).is_ok());
    assert!(matches!(
        SubBuilder::new(SUB_ONE, 0),
        Err(Error::SubBuilders(_))
    ));
    assert!(matches!(
        Builder::new(BUILDER, 0, subs(&[50_000, 50_001])),
        Err(Error::SubBuilders(_))
    ));
    assert!(Builder::new(BUILDER, 0, subs(&[50_000, 50_000])).is_ok());
    assert!(Builder::new(BUILDER, 0, subs(&[20_000; 5])).is_ok());
    // Shares that would overflow a u32 sum are refused, not a panic.
    assert!(matches!(
        Builder::new(BUILDER, 0, subs(&[u32::MAX; 5])),
        Err(Error::SubBuilders(_))
    ));
    assert!(matches!(
        Builder::new(BUILDER, 0, subs(&[u32::MAX, 1])),
        Err(Error::SubBuilders(_))
    ));
}

#[test]
fn order_refuses_zero_price() {
    assert!(matches!(WirePrice::parse("0"), Err(Error::Price { .. })));
    // The same price arriving as app JSON is refused before anything is built or signed.
    let zero = ORDER_JSON.replace(r#""p":"0.2484""#, r#""p":"0""#);
    assert!(matches!(
        AgentAction::from_json(&zero),
        Err(Error::Price { .. })
    ));
    let zero = MODIFY_JSON.replace(r#""p":"0.2484""#, r#""p":"0""#);
    assert!(matches!(
        AgentAction::from_json(&zero),
        Err(Error::Price { .. })
    ));
}

#[test]
fn order_refuses_price_not_in_outcome_form() {
    // Valid wire decimals that `format_outcome_price` would print differently: more than
    // five significant digits at 1 or above.
    for p in ["1.23456", "123456", "10.00001"] {
        let refused = Order::limit(
            asset_id(1480, 0).unwrap(),
            true,
            price(p),
            size("1"),
            false,
            Tif::Gtc,
            None,
        );
        assert!(matches!(refused, Err(Error::Price { .. })), "{p}");
    }
    for p in ["0.5", "0.00001", "0.99999", "1", "1.2346", "12345"] {
        assert!(
            Order::limit(
                asset_id(1480, 0).unwrap(),
                true,
                price(p),
                size("1"),
                false,
                Tif::Gtc,
                None,
            )
            .is_ok(),
            "{p}"
        );
    }

    // An order put together field by field is checked when it goes into an action.
    let mut order = ioc_buy();
    order.p = price("1.23456");
    assert!(matches!(
        OrderAction::new(vec![order.clone()], None),
        Err(Error::Price { .. })
    ));
    assert!(matches!(
        ModifyAction::new(1, order),
        Err(Error::Price { .. })
    ));
}

/// `MessagePack` decoded back to JSON must be the JSON text: same keys, same order, no
/// `nil` for an absent optional field.
fn assert_msgpack_is_json<T: Serialize>(action: &T) {
    let bytes = encode(action).unwrap();
    let decoded: serde_json::Value = rmp_serde::from_slice(&bytes).unwrap();
    assert_eq!(serde_json::to_string(&decoded).unwrap(), json(action));
}

#[test]
fn msgpack_matches_json_order() {
    let order = Order::limit(
        asset_id(1480, 1).unwrap(),
        false,
        price("0.2484"),
        size("25"),
        true,
        Tif::Alo,
        Some(Cloid::parse(CLOID).unwrap()),
    )
    .unwrap();
    let builder = Builder::new(
        BUILDER,
        10,
        vec![
            SubBuilder::new(SUB_ONE, 25_000).unwrap(),
            SubBuilder::new(SUB_TWO, 75_000).unwrap(),
        ],
    )
    .unwrap();
    assert_msgpack_is_json(&OrderAction::new(vec![order.clone()], Some(builder)).unwrap());
    assert_msgpack_is_json(
        &OrderAction::new(
            vec![ioc_buy()],
            Some(Builder::new(BUILDER, 0, vec![]).unwrap()),
        )
        .unwrap(),
    );
    assert_msgpack_is_json(&OrderAction::new(vec![ioc_buy()], None).unwrap());
    assert_msgpack_is_json(
        &CancelAction::new(vec![Cancel {
            a: asset_id(1480, 0).unwrap(),
            o: BIG_OID,
        }])
        .unwrap(),
    );
    assert_msgpack_is_json(&ModifyAction::new(BIG_OID, order.clone()).unwrap());
    assert_msgpack_is_json(&ModifyAction::new(BIG_OID, order).unwrap().always_place());
    assert_msgpack_is_json(&SetReferrer::new("OUTCOME").unwrap());
    assert_msgpack_is_json(&AgentSetAbstraction::new(Abstraction::UnifiedAccount));

    // The enum-like values are plain msgpack strings: fixstr header then the text.
    let bytes = encode(&AgentSetAbstraction::new(Abstraction::UnifiedAccount)).unwrap();
    assert!(bytes.ends_with(&[
        0xab, b'a', b'b', b's', b't', b'r', b'a', b'c', b't', b'i', b'o', b'n', 0xa1, b'u'
    ]));
    let bytes = encode(&ioc_buy()).unwrap();
    assert!(bytes.ends_with(&[0xa3, b't', b'i', b'f', 0xa3, b'I', b'o', b'c']));
}

#[test]
fn integers_take_the_smallest_msgpack_width() {
    // An order id above 2^32 is a uint64 (0xcf); one below is a uint32 (0xce).
    let big = encode(
        &CancelAction::new(vec![Cancel {
            a: asset_id(1480, 0).unwrap(),
            o: BIG_OID,
        }])
        .unwrap(),
    )
    .unwrap();
    let mut tail = vec![0xa1, b'o', 0xcf];
    tail.extend_from_slice(&BIG_OID.to_be_bytes());
    assert!(big.ends_with(&tail), "{big:02x?}");

    let small = encode(
        &CancelAction::new(vec![Cancel {
            a: asset_id(1480, 0).unwrap(),
            o: 123_456_789,
        }])
        .unwrap(),
    )
    .unwrap();
    let mut tail = vec![0xa1, b'o', 0xce];
    tail.extend_from_slice(&123_456_789_u32.to_be_bytes());
    assert!(small.ends_with(&tail), "{small:02x?}");

    // `a: true` is the last pair: fixstr "a" then msgpack `true` (0xc3).
    let always = encode(
        &ModifyAction::new(BIG_OID, ioc_buy())
            .unwrap()
            .always_place(),
    )
    .unwrap();
    assert!(always.ends_with(&[0xa1, b'a', 0xc3]), "{always:02x?}");

    // Builder fee 10 is a positive fixint.
    let fee = encode(&Builder::new(BUILDER, 10, vec![]).unwrap()).unwrap();
    assert!(fee.ends_with(&[0xa1, b'f', 0x0a]), "{fee:02x?}");
}

/// An order action with a builder, two sub-builders and a cloid: every optional field set.
const ORDER_JSON: &str = r#"{"type":"order","orders":[{"a":100014800,"b":true,"p":"0.2484","s":"25","r":false,"t":{"limit":{"tif":"Ioc"}},"c":"0x0123456789abcdef0123456789abcdef"}],"grouping":"na","builder":{"b":"0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704","f":10,"s":[{"b":"0x1563915e194d8cfba1943570603f7606a3115508","s":25000},{"b":"0x00000000000000000000000000000000000000aa","s":75000}]}}"#;
const NO_BUILDER_JSON: &str = r#"{"type":"order","orders":[{"a":100014800,"b":true,"p":"0.2484","s":"25","r":false,"t":{"limit":{"tif":"Ioc"}}}],"grouping":"na"}"#;
const CANCEL_JSON: &str = r#"{"type":"cancel","cancels":[{"a":100014800,"o":5000000123}]}"#;
const MODIFY_JSON: &str = r#"{"type":"modify","oid":5000000123,"order":{"a":100014800,"b":true,"p":"0.2484","s":"25","r":false,"t":{"limit":{"tif":"Ioc"}}}}"#;
const MODIFY_ALWAYS_PLACE_JSON: &str = r#"{"type":"modify","oid":5000000123,"order":{"a":100014800,"b":true,"p":"0.2484","s":"25","r":false,"t":{"limit":{"tif":"Ioc"}}},"a":true}"#;
const REFERRER_JSON: &str = r#"{"type":"setReferrer","code":"OUTCOME"}"#;
const ABSTRACTION_JSON: &str = r#"{"type":"agentSetAbstraction","abstraction":"u"}"#;

/// The variant name, so a refusal is checked by what it is called and not only that it
/// happened.
fn kind(error: &Error) -> &'static str {
    match error {
        Error::Decimal { .. } => "Decimal",
        Error::Price { .. } => "Price",
        Error::AssetId(_) => "AssetId",
        Error::SideIndex(_) => "SideIndex",
        Error::SubBuilders(_) => "SubBuilders",
        Error::Address(_) => "Address",
        Error::Cloid(_) => "Cloid",
        Error::MaxFeeRate(_) => "MaxFeeRate",
        Error::EmptyList(_) => "EmptyList",
        Error::EmptyReferrerCode => "EmptyReferrerCode",
        Error::GasLimit => "GasLimit",
        Error::Json(_) => "Json",
        Error::UnsupportedAction(_) => "UnsupportedAction",
        _ => "other",
    }
}

#[test]
fn from_json_round_trips_every_action() {
    let order = Order::limit(
        asset_id(1480, 0).unwrap(),
        true,
        price("0.2484"),
        size("25"),
        false,
        Tif::Ioc,
        Some(Cloid::parse(CLOID).unwrap()),
    )
    .unwrap();
    let builder = Builder::new(
        BUILDER,
        10,
        vec![
            SubBuilder::new(SUB_ONE, 25_000).unwrap(),
            SubBuilder::new(SUB_TWO, 75_000).unwrap(),
        ],
    )
    .unwrap();
    let mut actions = vec![
        AgentAction::Order(OrderAction::new(vec![order], Some(builder)).unwrap()),
        AgentAction::Order(OrderAction::new(vec![ioc_buy()], None).unwrap()),
        AgentAction::Order(
            OrderAction::new(
                vec![ioc_buy(), ioc_buy()],
                Some(Builder::new(BUILDER, 0, vec![]).unwrap()),
            )
            .unwrap(),
        ),
        AgentAction::Cancel(
            CancelAction::new(vec![
                Cancel {
                    a: asset_id(1480, 0).unwrap(),
                    o: BIG_OID,
                },
                Cancel {
                    a: asset_id(7, 1).unwrap(),
                    o: 0,
                },
            ])
            .unwrap(),
        ),
        AgentAction::Modify(ModifyAction::new(BIG_OID, ioc_buy()).unwrap()),
        // Codes the wire writes with an escape, or with text outside ASCII.
        AgentAction::SetReferrer(SetReferrer::new("OUTCOME").unwrap()),
        AgentAction::SetReferrer(SetReferrer::new("a\"b\\c\nd\u{1}é").unwrap()),
    ];
    for tif in [Tif::Gtc, Tif::Alo, Tif::FrontendMarket] {
        let order = Order::limit(
            asset_id(1, 1).unwrap(),
            false,
            price("0.00001"),
            size("0.5"),
            true,
            tif,
            None,
        )
        .unwrap();
        actions.push(AgentAction::Order(
            OrderAction::new(vec![order], None).unwrap(),
        ));
    }
    for mode in [
        Abstraction::Disabled,
        Abstraction::UnifiedAccount,
        Abstraction::PortfolioMargin,
    ] {
        actions.push(AgentAction::AgentSetAbstraction(AgentSetAbstraction::new(
            mode,
        )));
    }

    for action in actions {
        let text = action.to_json().unwrap();
        assert_eq!(text, json(&action), "to_json is the Serialize output");
        let read = AgentAction::from_json(&text).unwrap();
        assert_eq!(read, action, "{text}");
        assert_eq!(encode(&read).unwrap(), encode(&action).unwrap(), "{text}");
    }

    // The fixed texts read and write back byte for byte.
    for text in [
        ORDER_JSON,
        NO_BUILDER_JSON,
        CANCEL_JSON,
        MODIFY_JSON,
        REFERRER_JSON,
        ABSTRACTION_JSON,
    ] {
        assert_eq!(
            AgentAction::from_json(text).unwrap().to_json().unwrap(),
            text
        );
    }

    // Control characters without a short escape are written as a lowercase `\u00xx`
    // escape, and that form is read.
    let control = format!(r#"{{"type":"setReferrer","code":"a{}u001fb"}}"#, '\\');
    assert_eq!(
        AgentAction::from_json(&control).unwrap(),
        AgentAction::SetReferrer(SetReferrer::new("a\u{1f}b").unwrap())
    );

    // Whitespace between tokens is not part of the value and is accepted.
    let pretty = "{\n  \"type\": \"cancel\",\n  \"cancels\": [ { \"a\": 100014800, \"o\": 5000000123 } ]\n}\n";
    assert_eq!(
        AgentAction::from_json(pretty).unwrap().to_json().unwrap(),
        CANCEL_JSON
    );
}

#[test]
fn from_json_round_trips_modify_always_place() {
    let action = AgentAction::Modify(
        ModifyAction::new(BIG_OID, ioc_buy())
            .unwrap()
            .always_place(),
    );
    assert_eq!(action.to_json().unwrap(), MODIFY_ALWAYS_PLACE_JSON);
    let read = AgentAction::from_json(MODIFY_ALWAYS_PLACE_JSON).unwrap();
    assert_eq!(read, action);
    assert!(matches!(&read, AgentAction::Modify(m) if m.is_always_place()));
    assert_eq!(encode(&read).unwrap(), encode(&action).unwrap());
    // Without the flag the action reads back without it.
    let plain = AgentAction::from_json(MODIFY_JSON).unwrap();
    assert!(matches!(&plain, AgentAction::Modify(m) if !m.is_always_place()));
    assert_ne!(encode(&plain).unwrap(), encode(&action).unwrap());
}

#[test]
#[allow(clippy::too_many_lines)]
fn from_json_refuses_non_wire_json() {
    let order = |from: &str, to: &str| {
        assert!(ORDER_JSON.contains(from), "{from}");
        ORDER_JSON.replacen(from, to, 1)
    };
    let cancel = |from: &str, to: &str| {
        assert!(CANCEL_JSON.contains(from), "{from}");
        CANCEL_JSON.replacen(from, to, 1)
    };
    let modify = |from: &str, to: &str| {
        assert!(MODIFY_JSON.contains(from), "{from}");
        MODIFY_JSON.replacen(from, to, 1)
    };
    let modify_a = |value: &str| {
        let end = MODIFY_JSON.len() - 1;
        format!(r#"{},"a":{value}}}"#, &MODIFY_JSON[..end])
    };
    let builder_b = r#""b":"0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704","f":10"#;
    let subs = |list: &str| {
        let start = ORDER_JSON.find(r#","s":[{"b""#).unwrap();
        format!("{},\"s\":{list}}}}}", &ORDER_JSON[..start])
    };
    let sub =
        |share: u32| format!(r#"{{"b":"0x1563915e194d8cfba1943570603f7606a3115508","s":{share}}}"#);
    let six = format!("[{}]", vec![sub(1); 6].join(","));
    let over = format!("[{},{}]", sub(50_000), sub(50_001));
    let zero_share = format!("[{}]", sub(0));
    // A `\u` escape built at run time, so the source holds no escape to be decoded.
    let esc = |hex: &str| format!("{}u{hex}", '\\');
    let referrer = |code: &str| format!(r#"{{"type":"setReferrer","code":"{code}"}}"#);
    let no_c = order(r#","c":"0x0123456789abcdef0123456789abcdef""#, "");

    let cases: Vec<(&str, String, &str)> = vec![
        // Duplicates.
        (
            "duplicate key",
            r#"{"type":"cancel","cancels":[{"a":100014800,"o":1}],"cancels":[]}"#.into(),
            "Json",
        ),
        (
            "duplicate type",
            r#"{"type":"cancel","type":"cancel","cancels":[{"a":100014800,"o":1}]}"#.into(),
            "Json",
        ),
        (
            "duplicate order field",
            order(r#""b":true"#, r#""b":true,"b":false"#),
            "Json",
        ),
        // Explicit nulls where the wire leaves the key out.
        (
            "null builder",
            NO_BUILDER_JSON.replace(r#""grouping":"na""#, r#""grouping":"na","builder":null"#),
            "Json",
        ),
        (
            "null cloid",
            order(r#""c":"0x0123456789abcdef0123456789abcdef""#, r#""c":null"#),
            "Json",
        ),
        ("null sub-builders", subs("null"), "Json"),
        // Sub-builder lists.
        ("empty subs", subs("[]"), "SubBuilders"),
        ("six sub-builders", subs(&six), "SubBuilders"),
        ("share sum over", subs(&over), "SubBuilders"),
        ("zero share", subs(&zero_share), "SubBuilders"),
        // Numbers in the wrong JSON type.
        (
            "float asset",
            order(r#""a":100014800"#, r#""a":100014800.0"#),
            "Json",
        ),
        (
            "exponent asset",
            order(r#""a":100014800"#, r#""a":1.000148e8"#),
            "Json",
        ),
        (
            "string asset",
            order(r#""a":100014800"#, r#""a":"100014800""#),
            "Json",
        ),
        (
            "float oid",
            cancel(r#""o":5000000123"#, r#""o":5000000123.0"#),
            "Json",
        ),
        (
            "negative oid",
            cancel(r#""o":5000000123"#, r#""o":-1"#),
            "Json",
        ),
        (
            "negative zero oid",
            cancel(r#""o":5000000123"#, r#""o":-0"#),
            "Json",
        ),
        (
            "oid over u64",
            cancel(r#""o":5000000123"#, r#""o":18446744073709551616"#),
            "Json",
        ),
        ("float fee", order(r#""f":10"#, r#""f":10.0"#), "Json"),
        (
            "fee over u32",
            order(r#""f":10"#, r#""f":4294967296"#),
            "Json",
        ),
        ("string bool", order(r#""b":true"#, r#""b":"true""#), "Json"),
        ("number bool", order(r#""r":false"#, r#""r":0"#), "Json"),
        (
            "number price",
            order(r#""p":"0.2484""#, r#""p":0.2484"#),
            "Json",
        ),
        // Addresses.
        (
            "checksummed builder",
            order(
                "0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704",
                "0xAB5DBC057628bc18523c4CdFc0e1E2eBDbEcB704",
            ),
            "Address",
        ),
        (
            "checksummed sub-builder",
            order(
                "0x1563915e194d8cfba1943570603f7606a3115508",
                "0x1563915e194D8CfBA1943570603F7606A3115508",
            ),
            "Address",
        ),
        (
            "address without 0x",
            order(
                "0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704",
                "ab5dbc057628bc18523c4cdfc0e1e2ebdbecb704",
            ),
            "Address",
        ),
        (
            "short address",
            order("0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704", "0xab5dbc"),
            "Address",
        ),
        (
            "uppercase 0X",
            order(
                "0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704",
                "0Xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704",
            ),
            "Address",
        ),
        // Prices and sizes.
        (
            "trailing zero price",
            order(r#""p":"0.2484""#, r#""p":"0.50""#),
            "Decimal",
        ),
        (
            "leading dot price",
            order(r#""p":"0.2484""#, r#""p":".5""#),
            "Decimal",
        ),
        (
            "six-decimal price",
            order(r#""p":"0.2484""#, r#""p":"0.123456""#),
            "Price",
        ),
        (
            "price not in outcome form",
            order(r#""p":"0.2484""#, r#""p":"1.23456""#),
            "Price",
        ),
        (
            "trailing zero size",
            order(r#""s":"25""#, r#""s":"25.0""#),
            "Decimal",
        ),
        ("zero size", order(r#""s":"25""#, r#""s":"0""#), "Decimal"),
        // Escapes that read as wire text but are not written as the wire writes it.
        (
            "escaped price",
            order(r#""p":"0.2484""#, &format!(r#""p":"0{}5""#, esc("002e"))),
            "Json",
        ),
        (
            "escaped tag",
            ORDER_JSON.replacen(
                r#""type":"order""#,
                &format!(r#""type":"ord{}r""#, esc("0065")),
                1,
            ),
            "Json",
        ),
        (
            "escaped key",
            order(
                r#""grouping":"na""#,
                &format!(r#""groupin{}":"na""#, esc("0067")),
            ),
            "Json",
        ),
        (
            "escaped solidus",
            r#"{"type":"setReferrer","code":"a\/b"}"#.into(),
            "Json",
        ),
        (
            "quote as a u escape",
            referrer(&format!("a{}b", esc("0022"))),
            "Json",
        ),
        (
            "uppercase u escape",
            referrer(&format!("a{}b", esc("001F"))),
            "Json",
        ),
        (
            "newline as a u escape",
            referrer(&format!("a{}b", esc("000a"))),
            "Json",
        ),
        // Unknown or extra.
        (
            "extra field",
            ORDER_JSON.replacen(r#"{"type":"order","#, r#"{"type":"order","x":1,"#, 1),
            "Json",
        ),
        (
            "extra order field",
            order(r#""r":false"#, r#""r":false,"x":1"#),
            "Json",
        ),
        (
            "extra builder field",
            order(builder_b, &format!(r#"{builder_b},"x":1"#)),
            "Json",
        ),
        (
            "extra sub-builder field",
            order(r#""s":25000}"#, r#""s":25000,"x":1}"#),
            "Json",
        ),
        (
            "extra cancel field",
            cancel(r#""o":5000000123"#, r#""o":5000000123,"x":1"#),
            "Json",
        ),
        (
            "extra limit field",
            order(r#""tif":"Ioc""#, r#""tif":"Ioc","x":1"#),
            "Json",
        ),
        (
            "unknown type",
            r#"{"type":"batchModify","modifies":[]}"#.into(),
            "UnsupportedAction",
        ),
        (
            "missing type",
            r#"{"cancels":[{"a":100014800,"o":1}]}"#.into(),
            "Json",
        ),
        ("number type", r#"{"type":1}"#.into(), "Json"),
        (
            "trigger order",
            order(
                r#""t":{"limit":{"tif":"Ioc"}}"#,
                r#""t":{"trigger":{"isMarket":true,"triggerPx":"0.5","tpsl":"tp"}}"#,
            ),
            "Json",
        ),
        (
            "limit and trigger",
            order(
                r#""t":{"limit":{"tif":"Ioc"}}"#,
                r#""t":{"limit":{"tif":"Ioc"},"trigger":{}}"#,
            ),
            "Json",
        ),
        (
            "grouping",
            order(r#""grouping":"na""#, r#""grouping":"normalTpsl""#),
            "Json",
        ),
        (
            "wrong-case tif",
            order(r#""tif":"Ioc""#, r#""tif":"ioc""#),
            "Json",
        ),
        (
            "unknown tif",
            order(r#""tif":"Ioc""#, r#""tif":"Fok""#),
            "Json",
        ),
        (
            "unknown abstraction",
            ABSTRACTION_JSON.replace(r#""u""#, r#""x""#),
            "Json",
        ),
        (
            "uppercase abstraction",
            ABSTRACTION_JSON.replace(r#""u""#, r#""U""#),
            "Json",
        ),
        (
            "abstraction name",
            ABSTRACTION_JSON.replace(r#""u""#, r#""unifiedAccount""#),
            "Json",
        ),
        // Missing.
        ("missing r", order(r#","r":false"#, ""), "Json"),
        ("missing grouping", order(r#","grouping":"na""#, ""), "Json"),
        ("missing fee", order(r#","f":10"#, ""), "Json"),
        ("missing oid", modify(r#""oid":5000000123,"#, ""), "Json"),
        // `a` is sent only as `true`: Hyperliquid wants it left out otherwise.
        ("modify a false", modify_a("false"), "Json"),
        ("modify a null", modify_a("null"), "Json"),
        ("modify a number", modify_a("1"), "Json"),
        ("modify a string", modify_a(r#""true""#), "Json"),
        (
            "modify a twice",
            MODIFY_ALWAYS_PLACE_JSON.replacen(r#""a":true}"#, r#""a":true,"a":true}"#, 1),
            "Json",
        ),
        (
            "modify unknown field after a",
            MODIFY_ALWAYS_PLACE_JSON.replacen(r#""a":true}"#, r#""a":true,"x":1}"#, 1),
            "Json",
        ),
        ("missing code", r#"{"type":"setReferrer"}"#.into(), "Json"),
        // Trailing data and shape.
        ("trailing data", format!("{ORDER_JSON} x"), "Json"),
        ("two objects", format!("{CANCEL_JSON}{CANCEL_JSON}"), "Json"),
        (
            "struct as array",
            r#"{"type":"cancel","cancels":[[100014800,1]]}"#.into(),
            "Json",
        ),
        (
            "order as array",
            modify(
                r#"{"a":100014800,"b":true,"p":"0.2484","s":"25","r":false,"t":{"limit":{"tif":"Ioc"}}}"#,
                r#"[100014800,true,"0.2484","25",false,{"limit":{"tif":"Ioc"}}]"#,
            ),
            "Json",
        ),
        (
            "type as array",
            no_c.replacen(r#""t":{"limit":{"tif":"Ioc"}}"#, r#""t":[["Ioc"]]"#, 1),
            "Json",
        ),
        (
            "action as array",
            r#"["cancel",[{"a":100014800,"o":1}]]"#.into(),
            "Json",
        ),
        ("not an object", "[]".into(), "Json"),
        ("null", "null".into(), "Json"),
        ("string", r#""order""#.into(), "Json"),
        ("empty", String::new(), "Json"),
        // Values the constructors refuse.
        (
            "uppercase cloid",
            order(CLOID, "0x0123456789ABCDEF0123456789abcdef"),
            "Cloid",
        ),
        ("short cloid", order(CLOID, "0x1234"), "Cloid"),
        (
            "asset below range",
            order(r#""a":100014800"#, r#""a":14800"#),
            "AssetId",
        ),
        (
            "asset side 2",
            order(r#""a":100014800"#, r#""a":100014802"#),
            "AssetId",
        ),
        (
            "cancel asset side 2",
            cancel(r#""a":100014800"#, r#""a":100014802"#),
            "AssetId",
        ),
        (
            "empty orders",
            r#"{"type":"order","orders":[],"grouping":"na"}"#.into(),
            "EmptyList",
        ),
        (
            "empty cancels",
            r#"{"type":"cancel","cancels":[]}"#.into(),
            "EmptyList",
        ),
        (
            "empty referrer code",
            r#"{"type":"setReferrer","code":""}"#.into(),
            "EmptyReferrerCode",
        ),
    ];
    for (case, json, expected) in &cases {
        match AgentAction::from_json(json) {
            Ok(action) => panic!("{case}: accepted {json} as {action:?}"),
            Err(error) => assert_eq!(kind(&error), *expected, "{case}: {json}: {error}"),
        }
    }
}

// ---------------------------------------------------------------------------
// Approvals (signed by the account's wallet, not by the agent key)
// ---------------------------------------------------------------------------

/// The address of throwaway key `0x22…22`, checksummed on purpose.
const AGENT: Address = address!("1563915e194D8CfBA1943570603F7606A3115508");

#[test]
fn approvals_post_the_hip4_fields() {
    let agent = ApproveAgent::new(Chain::Mainnet, AGENT, "Outcome-1a2b3c4d", 1);
    assert_eq!(
        json(&agent),
        r#"{"type":"approveAgent","signatureChainId":"0xa4b1","hyperliquidChain":"Mainnet","agentAddress":"0x1563915e194d8cfba1943570603f7606a3115508","agentName":"Outcome-1a2b3c4d","nonce":1}"#
    );
    let agent = ApproveAgent::new(Chain::Testnet, AGENT, "Outcome-1a2b3c4d", 1);
    assert_eq!(
        json(&agent),
        r#"{"type":"approveAgent","signatureChainId":"0x66eee","hyperliquidChain":"Testnet","agentAddress":"0x1563915e194d8cfba1943570603f7606a3115508","agentName":"Outcome-1a2b3c4d","nonce":1}"#
    );

    let fee = ApproveBuilderFee::new(Chain::Mainnet, BUILDER, "1%", 1).unwrap();
    assert_eq!(
        json(&fee),
        r#"{"type":"approveBuilderFee","signatureChainId":"0xa4b1","hyperliquidChain":"Mainnet","maxFeeRate":"1%","builder":"0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704","nonce":1}"#
    );
    let fee = ApproveBuilderFee::new(Chain::Testnet, BUILDER, "1%", 1).unwrap();
    assert_eq!(
        json(&fee),
        r#"{"type":"approveBuilderFee","signatureChainId":"0x66eee","hyperliquidChain":"Testnet","maxFeeRate":"1%","builder":"0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704","nonce":1}"#
    );
}

#[test]
fn approval_accessors_return_what_was_given() {
    let agent = ApproveAgent::new(
        Chain::Testnet,
        AGENT,
        "Outcome valid_until 1767225600000",
        7,
    );
    assert_eq!(agent.chain(), Chain::Testnet);
    assert_eq!(agent.agent_address(), AGENT);
    assert_eq!(agent.agent_name(), "Outcome valid_until 1767225600000");
    assert_eq!(agent.nonce(), 7);

    let fee = ApproveBuilderFee::new(Chain::Mainnet, BUILDER, "0.1%", 9).unwrap();
    assert_eq!(fee.chain(), Chain::Mainnet);
    assert_eq!(fee.builder(), BUILDER);
    assert_eq!(fee.max_fee_rate(), "0.1%");
    assert_eq!(fee.nonce(), 9);
}

#[test]
fn approve_builder_fee_rate_rules() {
    for ok in ["1%", "0.1%", "0.001%", "10%", "0%", "0.05%", "100%"] {
        assert!(
            ApproveBuilderFee::new(Chain::Mainnet, BUILDER, ok, 1).is_ok(),
            "{ok:?} should be accepted"
        );
    }
    for bad in [
        "", "1", "1.0%", "0.10%", "01%", "00%", ".1%", "1.%", "-1%", "+1%", " 1%", "1% ", "1%%",
        "1e-3%", "0x1%", "%", "1,5%", "١%",
    ] {
        match ApproveBuilderFee::new(Chain::Mainnet, BUILDER, bad, 1) {
            Ok(fee) => panic!("{bad:?} accepted as {fee:?}"),
            Err(error) => assert_eq!(kind(&error), "MaxFeeRate", "{bad:?}: {error}"),
        }
    }
}

/// The signing crate has a second, fixed-shape builder fee digest (the HTTP client uses it).
/// Both must hash the same message for the same input, on both networks.
#[test]
fn approve_builder_fee_digest_matches_signing_builder_fee_digest() {
    for chain in [Chain::Mainnet, Chain::Testnet] {
        for rate in ["0%", "0.001%", "0.05%", "0.1%", "1%", "1.5%", "100%"] {
            for nonce in [0, 1, 1_767_225_600_000, u64::MAX] {
                let fee = ApproveBuilderFee::new(chain, BUILDER, rate, nonce).unwrap();
                assert_eq!(
                    fee.digest().unwrap(),
                    outcome_hip::signing::builder_fee_digest(chain, BUILDER, rate, nonce),
                    "{chain:?} {rate} {nonce}"
                );
            }
        }
    }
}

/// Digests computed by hip4 `1.4.0`'s `getAgentApprovalTypedData` and
/// `getBuilderFeeApprovalTypedData`, hashed with viem `2.48.1`'s `hashTypedData`.
#[test]
fn approval_digests_match_hip4() {
    let cases: [(B256, B256); 8] = [
        (
            ApproveAgent::new(Chain::Mainnet, AGENT, "Outcome-1a2b3c4d", 1)
                .digest()
                .unwrap(),
            b256!("ba4e7ccb2e358edc3b5c38ebbe075aabe262ed55f7bab8cc509af4bfc26e8e2f"),
        ),
        (
            ApproveAgent::new(Chain::Testnet, AGENT, "Outcome-1a2b3c4d", 1)
                .digest()
                .unwrap(),
            b256!("032990081fa75620a348d0f0ea0d33c052457f6c84d005f191984eb8e37ab5a1"),
        ),
        (
            ApproveAgent::new(
                Chain::Mainnet,
                AGENT,
                "Outcome valid_until 1767225600000",
                1_733_212_800_000,
            )
            .digest()
            .unwrap(),
            b256!("1a8b2eb88b7daa982eeebab1c7df87aada11a4f2bc70b6d7308c183371ab8741"),
        ),
        (
            ApproveAgent::new(
                Chain::Testnet,
                AGENT,
                "Outcome valid_until 1767225600000",
                1_733_212_800_000,
            )
            .digest()
            .unwrap(),
            b256!("b76b1ad68a2ac643767c04a584c97dab95f4c191d49aad857e830e9449da0f68"),
        ),
        (
            ApproveBuilderFee::new(Chain::Mainnet, BUILDER, "1%", 1)
                .unwrap()
                .digest()
                .unwrap(),
            b256!("984b9f9cf9facce65db18dd867457a7e6b44da848065537d37f63804dd5ad8fe"),
        ),
        (
            ApproveBuilderFee::new(Chain::Testnet, BUILDER, "1%", 1)
                .unwrap()
                .digest()
                .unwrap(),
            b256!("cec69012dd1c900aa423ad4f268c579d8df9aa2cb85b5944761c76f2f67e37f2"),
        ),
        (
            ApproveBuilderFee::new(Chain::Mainnet, BUILDER, "0.1%", 1_733_212_800_000)
                .unwrap()
                .digest()
                .unwrap(),
            b256!("39b3c35a5f756b4732bc6fbdee1c0bd2d8a3f807ca925da1a4462822d818d83a"),
        ),
        (
            ApproveBuilderFee::new(Chain::Testnet, BUILDER, "0.1%", 1_733_212_800_000)
                .unwrap()
                .digest()
                .unwrap(),
            b256!("5414136e1c31f0497f4d61f70e6896e846afd8e8f25a2fe0eb312cb7467d1c5c"),
        ),
    ];
    for (index, (got, want)) in cases.iter().enumerate() {
        assert_eq!(got, want, "case {index}");
    }
}

#[test]
fn approvals_are_not_agent_actions() {
    let agent = json(&ApproveAgent::new(
        Chain::Mainnet,
        AGENT,
        "Outcome-1a2b3c4d",
        1,
    ));
    let fee = json(&ApproveBuilderFee::new(Chain::Mainnet, BUILDER, "1%", 1).unwrap());
    for text in [agent, fee] {
        match AgentAction::from_json(&text) {
            Ok(action) => panic!("agent key would sign {action:?}"),
            Err(error) => assert_eq!(kind(&error), "UnsupportedAction", "{text}"),
        }
    }
}

/// A throwaway recipient, all lowercase and in EIP-55 checksum case.
const RECIPIENT: &str = "0x19e7e376e7c213b7e7e7e46cc70a5dd086daff2a";
const RECIPIENT_CHECKSUMMED: &str = "0x19E7E376E7C213B7E7e7e46cc70A5dD086DAff2A";

fn withdrawal(amount: &str, recipient: &str) -> Result<SendToEvmWithData, Error> {
    SendToEvmWithData::usdc(
        Chain::Mainnet,
        amount,
        recipient,
        3,
        DEFAULT_CCTP_GAS_LIMIT,
        1,
    )
}

#[test]
fn send_to_evm_writes_the_web_wire_form() {
    let mainnet = SendToEvmWithData::usdc(
        Chain::Mainnet,
        "10.00",
        RECIPIENT_CHECKSUMMED,
        3,
        DEFAULT_CCTP_GAS_LIMIT,
        1_794_400_100_000,
    )
    .unwrap();
    assert_eq!(
        json(&mainnet),
        r#"{"type":"sendToEvmWithData","signatureChainId":"0xa4b1","hyperliquidChain":"Mainnet","token":"USDC:0x6d1e7cde53ba9467b783cb7c530ce054","amount":"10.00","sourceDex":"spot","destinationRecipient":"0x19E7E376E7C213B7E7e7e46cc70A5dD086DAff2A","addressEncoding":"hex","destinationChainId":3,"gasLimit":350000,"data":"0x","nonce":1794400100000}"#
    );
    assert_eq!(mainnet.token(), USDC_TOKEN_MAINNET);
    assert_eq!(mainnet.amount(), "10.00");
    assert_eq!(mainnet.destination_recipient(), RECIPIENT_CHECKSUMMED);
    assert_eq!(mainnet.destination_domain(), 3);
    assert_eq!(mainnet.gas_limit(), 350_000);
    assert_eq!(mainnet.nonce(), 1_794_400_100_000);
    assert_eq!(mainnet.chain(), Chain::Mainnet);

    let testnet =
        SendToEvmWithData::usdc(Chain::Testnet, "2.00", RECIPIENT, 0, 1, u64::MAX).unwrap();
    assert_eq!(
        json(&testnet),
        r#"{"type":"sendToEvmWithData","signatureChainId":"0x66eee","hyperliquidChain":"Testnet","token":"USDC:0xeb62eee3685fc4c43992febcd9e75443","amount":"2.00","sourceDex":"spot","destinationRecipient":"0x19e7e376e7c213b7e7e7e46cc70a5dd086daff2a","addressEncoding":"hex","destinationChainId":0,"gasLimit":1,"data":"0x","nonce":18446744073709551615}"#
    );
    assert_eq!(testnet.token(), USDC_TOKEN_TESTNET);
}

#[test]
fn send_to_evm_signs_amount_and_recipient_as_written() {
    // The exchange hashes the typed data from the strings posted, so "10" and "10.00" (or two
    // cases of one address) are different messages, and the core never rewrites either.
    let digest = |amount: &str, recipient: &str| withdrawal(amount, recipient).unwrap().digest();
    assert_ne!(
        digest("10", RECIPIENT).unwrap(),
        digest("10.00", RECIPIENT).unwrap()
    );
    assert_ne!(
        digest("10.00", RECIPIENT).unwrap(),
        digest("10.00", RECIPIENT_CHECKSUMMED).unwrap()
    );
}

#[test]
fn send_to_evm_amount_rules() {
    for ok in [
        "2",
        "2.00",
        "0.01",
        "0.00000001",
        "10.5",
        "1234.56",
        "1000000",
    ] {
        assert!(withdrawal(ok, RECIPIENT).is_ok(), "{ok}");
    }
    for bad in [
        "",
        "0",
        "0.00",
        "00.10",
        "01",
        ".5",
        "5.",
        "-2",
        "+2",
        "1e3",
        " 2",
        "2 ",
        "2,00",
        "1.000000001",
        "0x10",
        "\u{0662}",
        "NaN",
    ] {
        match withdrawal(bad, RECIPIENT) {
            Err(error @ Error::Decimal { what: "amount", .. }) => {
                assert!(error.to_string().starts_with("amount"), "{bad}: {error}");
            }
            other => panic!("{bad:?}: {other:?}"),
        }
    }
}

#[test]
fn send_to_evm_recipient_rules() {
    for ok in [RECIPIENT, RECIPIENT_CHECKSUMMED] {
        assert!(withdrawal("2.00", ok).is_ok(), "{ok}");
    }
    let wrong_checksum = "0x19E7E376E7C213B7E7e7e46cc70A5dD086DAff2a";
    let all_upper = "0x19E7E376E7C213B7E7E7E46CC70A5DD086DAFF2A";
    for bad in [
        "",
        "0x",
        "19e7e376e7c213b7e7e7e46cc70a5dd086daff2a",
        "0X19e7e376e7c213b7e7e7e46cc70a5dd086daff2a",
        "0x19e7e376e7c213b7e7e7e46cc70a5dd086daff2",
        "0x19e7e376e7c213b7e7e7e46cc70a5dd086daff2a0",
        "0x19e7e376e7c213b7e7e7e46cc70a5dd086daff2g",
        " 0x19e7e376e7c213b7e7e7e46cc70a5dd086daff2a",
        wrong_checksum,
        all_upper,
        "0x0000000000000000000000000000000000000000",
    ] {
        match withdrawal("2.00", bad) {
            Err(Error::Address(_)) => {}
            other => panic!("{bad:?}: {other:?}"),
        }
    }
}

#[test]
fn send_to_evm_refuses_zero_gas() {
    match SendToEvmWithData::usdc(Chain::Mainnet, "2.00", RECIPIENT, 3, 0, 1) {
        Err(error) => assert_eq!(kind(&error), "GasLimit"),
        Ok(action) => panic!("built {action:?}"),
    }
}

#[test]
fn send_to_evm_is_not_an_agent_action() {
    let text = json(&withdrawal("2.00", RECIPIENT).unwrap());
    match AgentAction::from_json(&text) {
        Ok(action) => panic!("agent key would sign {action:?}"),
        Err(error) => assert_eq!(kind(&error), "UnsupportedAction", "{text}"),
    }
}
