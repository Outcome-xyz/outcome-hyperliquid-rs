//! What the parity tests share: reading a vector file and building, from a vector's
//! `coreInput`, the action the core must produce. Both reference sets (the Python SDK's and
//! hip4's) use the same `coreInput` shape.

use alloy_primitives::{Address, B256};
use outcome_hip::signing::Chain;
use outcome_hip4::actions::{
    Abstraction, AgentAction, AgentSetAbstraction, ApproveAgent, ApproveBuilderFee, AssetId,
    Builder, Cancel, CancelAction, Cloid, ModifyAction, Order, OrderAction, SetReferrer,
    SubBuilder, Tif, WirePrice, WireSize, format_outcome_price,
};
use serde_json::Value;

pub fn chain(vector: &Value) -> Chain {
    if vector["isMainnet"].as_bool().unwrap() {
        Chain::Mainnet
    } else {
        Chain::Testnet
    }
}

pub fn label(vector: &Value) -> String {
    format!(
        "{} ({})",
        vector["name"].as_str().unwrap(),
        chain(vector).name()
    )
}

pub fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("{key} is a string"))
}

pub fn u64_of(value: &Value, key: &str) -> u64 {
    value[key]
        .as_u64()
        .unwrap_or_else(|| panic!("{key} is an integer"))
}

pub fn u32_of(value: &Value, key: &str) -> u32 {
    u32::try_from(u64_of(value, key)).unwrap()
}

pub fn address(value: &Value, key: &str) -> Address {
    str_of(value, key).parse().unwrap()
}

pub fn b256(value: &Value, key: &str) -> B256 {
    str_of(value, key).parse().unwrap()
}

pub fn tif(text: &str) -> Tif {
    match text {
        "Gtc" => Tif::Gtc,
        "Alo" => Tif::Alo,
        "Ioc" => Tif::Ioc,
        "FrontendMarket" => Tif::FrontendMarket,
        other => panic!("unknown tif {other}"),
    }
}

/// One order from the core's input; the raw price goes through `format_outcome_price`.
pub fn build_order(input: &Value) -> Order {
    let price = format_outcome_price(str_of(input, "price")).unwrap();
    let cloid = input
        .get("cloid")
        .map(|c| Cloid::parse(c.as_str().unwrap()).unwrap());
    Order::limit(
        AssetId::try_from(u64_of(input, "asset")).unwrap(),
        input["isBuy"].as_bool().unwrap(),
        WirePrice::parse(&price).unwrap(),
        WireSize::parse(str_of(input, "size")).unwrap(),
        input["reduceOnly"].as_bool().unwrap(),
        tif(str_of(input, "tif")),
        cloid,
    )
    .unwrap()
}

pub fn build_builder(input: &Value) -> Builder {
    let subs = input["subBuilders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| SubBuilder::new(address(s, "address"), u32_of(s, "share")).unwrap())
        .collect();
    Builder::new(address(input, "address"), u32_of(input, "fee"), subs).unwrap()
}

/// The agent action the core builds from the vector's `coreInput`.
pub fn build_l1(input: &Value) -> AgentAction {
    match str_of(input, "kind") {
        "order" => {
            let orders = input["orders"]
                .as_array()
                .unwrap()
                .iter()
                .map(build_order)
                .collect();
            let builder = input.get("builder").map(build_builder);
            AgentAction::Order(OrderAction::new(orders, builder).unwrap())
        }
        "cancel" => {
            let cancels = input["cancels"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| Cancel {
                    a: AssetId::try_from(u64_of(c, "asset")).unwrap(),
                    o: u64_of(c, "oid"),
                })
                .collect();
            AgentAction::Cancel(CancelAction::new(cancels).unwrap())
        }
        "modify" => {
            let action =
                ModifyAction::new(u64_of(input, "oid"), build_order(&input["order"])).unwrap();
            // `alwaysPlace` is only ever written as `true`; absent means off.
            AgentAction::Modify(match input.get("alwaysPlace") {
                None => action,
                Some(Value::Bool(true)) => action.always_place(),
                Some(other) => panic!("alwaysPlace {other}"),
            })
        }
        "setReferrer" => AgentAction::SetReferrer(SetReferrer::new(str_of(input, "code")).unwrap()),
        "agentSetAbstraction" => {
            let abstraction = match str_of(input, "abstraction") {
                "i" => Abstraction::Disabled,
                "u" => Abstraction::UnifiedAccount,
                "p" => Abstraction::PortfolioMargin,
                other => panic!("unknown abstraction {other}"),
            };
            AgentAction::AgentSetAbstraction(AgentSetAbstraction::new(abstraction))
        }
        other => panic!("unknown L1 kind {other}"),
    }
}

/// The approval the core builds from the vector's `coreInput`: its JSON and its digest.
pub fn build_user_signed(input: &Value, chain: Chain) -> (String, B256) {
    match str_of(input, "kind") {
        "approveAgent" => {
            let action = ApproveAgent::new(
                chain,
                address(input, "agentAddress"),
                str_of(input, "agentName"),
                u64_of(input, "nonce"),
            );
            (
                serde_json::to_string(&action).unwrap(),
                action.digest().unwrap(),
            )
        }
        "approveBuilderFee" => {
            let action = ApproveBuilderFee::new(
                chain,
                address(input, "builderAddress"),
                str_of(input, "maxFeeRate"),
                u64_of(input, "nonce"),
            )
            .unwrap();
            (
                serde_json::to_string(&action).unwrap(),
                action.digest().unwrap(),
            )
        }
        other => panic!("unknown user-signed kind {other}"),
    }
}

/// Whether `action` is an order action with an order matching `pred`.
pub fn any_order(action: &Value, pred: impl Fn(&Value) -> bool) -> bool {
    action["type"] == "order" && action["orders"].as_array().unwrap().iter().any(pred)
}
