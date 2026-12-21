//! Exercise the full submission boundary with a real test signature and local HTTP.
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

use alloy_primitives::{Address, B256};
use k256::ecdsa::SigningKey;
use outcome_hip::signing::{Chain, Context, Signature};
use outcome_hip4::deployer::{OutcomeDeploy, SettleableOutcome, Venue, fee_scale, settle_fraction};
use outcome_hip4::{ExchangeClient, ExchangeError, read::InfoClient};
use serde_json::{Value, json};

#[path = "support/http.rs"]
mod http;
use http::{read_request, server};

fn sign(key: &SigningKey, digest: B256) -> Signature {
    let (sig, parity) = key.sign_prehash_recoverable(digest.as_slice());
    Signature::from_parts(&sig.r().to_bytes(), &sig.s().to_bytes(), parity.to_byte()).unwrap()
}

fn register() -> OutcomeDeploy {
    OutcomeDeploy::register_standalone_outcome(
        Venue::new("abc").unwrap(),
        "example",
        [],
        fee_scale("0").unwrap(),
    )
    .unwrap()
}

#[test]
fn register_read_back_and_settle() {
    let ack = json!({"status":"ok","response":{"type":"default"}});
    let (url, task) = server(vec![
        ack.clone(),
        json!({"outcomes":[{"outcome":41,"venue":"abc","name":"template:example",
        "sideSpecs":[{"name":"Yes"},{"name":"No"}]}],"questions":[]}),
        ack,
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, format!("{url}/exchange")).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let ctx = Context::new(1)
        .vault(Address::repeat_byte(0xab))
        .expires_after(80);
    let response = client
        .submit(&register(), ctx, signer, |d| Ok(sign(&key, d)))
        .unwrap();
    assert_eq!(response["type"], "default");
    let meta = InfoClient::new(format!("{url}/info"))
        .unwrap()
        .outcome_meta()
        .unwrap();
    let outcome = &meta.outcomes[0];
    let settle = OutcomeDeploy::settle_outcome(
        Venue::new(outcome.venue.as_ref().unwrap()).unwrap(),
        &SettleableOutcome {
            outcome: outcome.outcome,
            name: outcome.name.clone(),
            description: outcome.description.clone(),
            side_names: outcome
                .side_specs
                .iter()
                .map(|side| side.name.clone())
                .collect(),
        },
        settle_fraction("0.5").unwrap(),
    )
    .unwrap();
    client
        .submit(&settle, Context::new(2), signer, |d| Ok(sign(&key, d)))
        .unwrap();
    let requests = task.join().unwrap();
    let first = &requests[0];
    assert_eq!(first["vaultAddress"], format!("0x{}", "ab".repeat(20)));
    assert_eq!(first["expiresAfter"], 80);
    assert_eq!(first["nonce"], 1);
    let actual: Signature = serde_json::from_value(first["signature"].clone()).unwrap();
    actual
        .verify(
            outcome_hip::signing::l1_action_digest(&first["action"], ctx, Chain::Testnet).unwrap(),
            signer,
        )
        .unwrap();
    assert_eq!(requests[1], json!({"type":"outcomeMeta"}));
    assert_eq!(
        requests[2]["action"]["operation"]["settleOutcome"]["outcome"],
        41
    );
    assert!(requests[2].get("expiresAfter").is_none());
}

#[test]
fn distinguish_signer_failure_rejection_and_uncertain_submission() {
    let (url, task) = server(vec![
        json!({"status":"err","response":"venue rejected"}),
        json!({"status":"ok","response":{"type":"default","data":{"statuses":[{"error":"operation refused"}]}}}),
        json!({"status":"unexpected"}),
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let ctx = Context::new(7);
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    assert!(matches!(
        client.submit(&register(), ctx, Address::ZERO, |d| Ok(sign(&key, d))),
        Err(ExchangeError::Signing(_))
    ));
    assert!(matches!(
        client.submit(&register(), ctx, signer, |_| Err("cancelled".into())),
        Err(ExchangeError::Signer(_))
    ));
    assert!(
        matches!(client.submit(&register(), ctx, signer, |d| Ok(sign(&key,d))), Err(ExchangeError::Rejected(reason)) if reason=="venue rejected")
    );
    assert!(
        matches!(client.submit(&register(), ctx, signer, |d| Ok(sign(&key,d))),
        Err(ExchangeError::Rejected(reason)) if reason=="operation refused")
    );
    assert!(matches!(
        client.submit(&register(), ctx, signer, |d| Ok(sign(&key, d))),
        Err(ExchangeError::Unconfirmed { nonce: 7, .. })
    ));
    assert_eq!(task.join().unwrap().len(), 3);
}

#[test]
fn reconcile_uncertain_placement_then_cancel_by_original_id() {
    use alloy_primitives::B128;
    use outcome_hip4::{
        read::Side,
        trading::{Direction, LimitOrder, OrderId},
    };
    let cloid = B128::repeat_byte(0x11);
    let id = OrderId::new(42, Side::Second, cloid).unwrap();
    let size = 7.try_into().unwrap();
    assert!(OrderId::new(u64::MAX, Side::First, cloid).is_err());
    for price in ["1", "0", "0.0", "0.123456", "0.NaN"] {
        assert!(LimitOrder::new(id, Direction::Buy, price, size).is_err());
    }
    let order = LimitOrder::new(id, Direction::Buy, "0.4100", size).unwrap();
    let (url, task) = server(vec![
        Value::Null,
        json!({"status":"unknownOid"}),
        json!({"status":"order","order":{"order":{"coin":"#421","side":"B","limitPx":"0.41","sz":"7","origSz":"7","oid":123,"timestamp":2,"cloid":format!("{cloid:#x}")},"status":"open","statusTimestamp":2}}),
        json!({"status":"ok","response":{"type":"cancel","data":{"statuses":["success"]}}}),
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url).unwrap();
    let info = InfoClient::new(&url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    assert!(matches!(
        client.place_limit(&order, Context::new(1), signer, |d| Ok(sign(&key, d))),
        Err(ExchangeError::Unconfirmed { nonce: 1, .. })
    ));
    assert!(info.order_status(signer, cloid).unwrap().is_none());
    assert_eq!(
        info.order_status(signer, cloid).unwrap().unwrap().order.oid,
        123
    );
    client
        .cancel_order(id, Context::new(2), signer, |d| Ok(sign(&key, d)))
        .unwrap();
    let requests = task.join().unwrap();
    assert_eq!(
        requests[0]["action"].to_string(),
        format!(
            r#"{{"type":"order","orders":[{{"a":100000421,"b":true,"p":"0.41","s":"7","r":false,"t":{{"limit":{{"tif":"Gtc"}}}},"c":"{cloid:#x}"}}],"grouping":"na","builder":{{"b":"0x6967d7acd1ec5f210e9590666498e0cc5d13a843","f":0,"s":[{{"b":"0x51feebc79641338fd7250eb1c7dec610c99a46df","s":1}}]}}}}"#
        )
    );
    assert_eq!(
        requests[1],
        json!({"type":"orderStatus","user":format!("{signer:#x}"),"oid":format!("{cloid:#x}")})
    );
    assert_eq!(requests[1], requests[2]);
    assert_eq!(
        requests[3]["action"],
        json!({"type":"cancelByCloid","cancels":[{"asset":100_000_421,"cloid":format!("{cloid:#x}")}]})
    );
}

#[test]
fn resting_and_filled_receipts_use_the_exchange_order_id() {
    use outcome_hip4::{
        read::Side,
        trading::{Direction, LimitOrder, OrderId, OrderReceipt},
    };
    let statuses = [
        json!({"resting":{"oid":18}}),
        json!({"filled":{"oid":19,"totalSz":"2.0","avgPx":"0.51"}}),
    ];
    let (url, task) = server(
        statuses
            .into_iter()
            .map(|s| json!({"status":"ok","response":{"type":"order","data":{"statuses":[s]}}}))
            .collect(),
    );
    let client = ExchangeClient::with_endpoint(Chain::Testnet, url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let place = |nonce: u8| {
        let id = OrderId::new(1, Side::First, alloy_primitives::B128::repeat_byte(nonce)).unwrap();
        let order = LimitOrder::new(id, Direction::Sell, "0.51", 2.try_into().unwrap()).unwrap();
        client
            .place_limit(&order, Context::new(u64::from(nonce)), signer, |d| {
                Ok(sign(&key, d))
            })
            .unwrap()
    };
    assert!(matches!(place(1), OrderReceipt::Resting { oid: 18 }));
    assert!(
        matches!(place(2), OrderReceipt::Filled { oid:19,total_sz,avg_px } if total_sz=="2.0" && avg_px=="0.51")
    );
    assert_eq!(task.join().unwrap().len(), 2);
}

#[test]
fn partial_execution_reconciles_after_canceling_remainder() {
    use outcome_hip4::{
        read::Side,
        trading::{Direction, LimitOrder, OrderId, OrderReceipt},
    };
    let fixture: Value = serde_json::from_str(include_str!("parity/orders.json")).unwrap();
    let default = &fixture["vectors"][0];
    assert_eq!(default["name"], "default");
    let cloid = fixture["clientId"].as_str().unwrap().parse().unwrap();
    let oid = 66_405_125_062_u64;
    let snapshot = |status| {
        json!({"status":"order","order":{"status":status,"statusTimestamp":3,
        "order":{"coin":"#275900","side":"B","limitPx":"0.51","sz":"7.0","origSz":"20.0",
        "oid":oid,"timestamp":1,"cloid":format!("{cloid:#x}")}}})
    };
    let (url, task) = server(vec![
        default["response"].clone(),
        snapshot("open"),
        json!({"status":"ok","response":{"type":"cancel","data":{"statuses":["success"]}}}),
        snapshot("canceled"),
        json!([{"oid":oid,"coin":"#275900","px":"0.51","sz":"13.0","fee":"0.0","feeToken":"USDC","tid":4,"side":"B","time":2}]),
        json!({"balances":[{"coin":"+275900","total":"13.0","hold":"0.0","entryNtl":"6.63"}]}),
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url)
        .unwrap()
        .with_builder_fee(None);
    let info = InfoClient::new(&url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let owner = Address::repeat_byte(2);
    let id = OrderId::new(27_590, Side::First, cloid).unwrap();
    let order = LimitOrder::new(id, Direction::Buy, "0.51", 20.try_into().unwrap()).unwrap();
    let receipt = client
        .place_limit(
            &order,
            Context::new(fixture["nonce"].as_u64().unwrap()),
            signer,
            |d| {
                assert_eq!(
                    d,
                    outcome_hip::signing::agent_digest(
                        Chain::Testnet,
                        default["connectionId"].as_str().unwrap().parse().unwrap()
                    )
                );
                Ok(sign(&key, d))
            },
        )
        .unwrap();
    assert!(
        matches!(receipt,OrderReceipt::PartiallyFilled{oid:actual,total_sz,avg_px} if actual==oid && total_sz=="13.0" && avg_px=="0.51")
    );
    let check_state = |state| {
        let s = info.order_status(owner, cloid).unwrap().unwrap();
        assert_eq!(s.order.oid, oid);
        assert_eq!(s.status, state);
        assert_eq!(s.order.orig_sz, "20.0");
        assert_eq!(s.order.sz, "7.0");
    };
    check_state("open");
    client
        .cancel_order(id, Context::new(2), signer, |d| Ok(sign(&key, d)))
        .unwrap();
    check_state("canceled");
    let fills = info.recent_outcome_fills(owner).unwrap();
    let [fill] = fills.as_slice() else {
        panic!("expected one fill")
    };
    assert_eq!(fill.oid, oid);
    assert_eq!(fill.px, "0.51");
    assert_eq!(fill.sz, "13.0");
    assert_eq!((&*fill.fee, &*fill.fee_token), ("0.0", "USDC"));
    let balances = info.outcome_balances(owner).unwrap();
    let [shares] = balances.as_slice() else {
        panic!("expected one outcome balance")
    };
    assert_eq!(shares.coin, "+275900");
    assert_eq!(shares.total, fill.sz);
    assert_eq!(shares.entry_ntl, "6.63");
    let requests = task.join().unwrap();
    assert_eq!(requests[0]["action"], default["action"]);
    assert_eq!(
        requests[2]["action"]["cancels"][0]["cloid"],
        format!("{cloid:#x}")
    );
}

#[test]
fn limit_time_in_force_matches_typescript_actions_and_signing_inputs() {
    use outcome_hip4::{
        read::Side,
        trading::{Direction, LimitOrder, OrderId, OrderReceipt, TimeInForce},
    };
    let fixture: Value = serde_json::from_str(include_str!("parity/orders.json")).unwrap();
    let cloid = fixture["clientId"].as_str().unwrap().parse().unwrap();
    let ctx = Context::new(fixture["nonce"].as_u64().unwrap());
    let id = OrderId::new(27_590, Side::First, cloid).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    for vector in fixture["vectors"].as_array().unwrap() {
        let name = vector["name"].as_str().unwrap();
        let order = LimitOrder::new(id, Direction::Buy, "0.51", 20.try_into().unwrap()).unwrap();
        let order = match name {
            "default" => order,
            "immediateOrCancel" => order.with_time_in_force(TimeInForce::ImmediateOrCancel),
            "postOnlyReject" | "postOnlyRest" => order.with_time_in_force(TimeInForce::PostOnly),
            _ => panic!("unhandled reference case {name}"),
        };
        let mut replies = vec![vector["response"].clone()];
        if name == "immediateOrCancel" {
            // The exchange cancels the seven unexecuted shares without a second write.
            replies.push(json!([]));
        }
        let (url, task) = server(replies);
        let client = ExchangeClient::with_endpoint(Chain::Testnet, &url)
            .unwrap()
            .with_builder_fee(None);
        let hash = vector["connectionId"].as_str().unwrap().parse().unwrap();
        let result = client.place_limit(&order, ctx, signer, |digest| {
            assert_eq!(
                digest,
                outcome_hip::signing::agent_digest(Chain::Testnet, hash),
                "{name}"
            );
            Ok(sign(&key, digest))
        });
        let ts = &vector["typescriptResult"];
        match name {
            "default" | "immediateOrCancel" => {
                let OrderReceipt::PartiallyFilled {
                    oid,
                    total_sz,
                    avg_px,
                } = result.unwrap()
                else {
                    panic!("expected partial execution")
                };
                assert_eq!(oid.to_string(), ts["orderId"]);
                assert_eq!(total_sz, ts["shares"]);
                assert_eq!(avg_px, "0.51");
            }
            "postOnlyRest" => {
                let OrderReceipt::Resting { oid } = result.unwrap() else {
                    panic!("expected resting receipt")
                };
                assert_eq!(oid.to_string(), ts["orderId"]);
            }
            _ => assert!(
                matches!(result,Err(ExchangeError::Rejected(reason)) if reason == ts["error"])
            ),
        }
        if name == "immediateOrCancel" {
            let open = InfoClient::new(&url)
                .unwrap()
                .outcome_open_orders(Address::repeat_byte(2))
                .unwrap();
            assert!(open.is_empty());
        }
        let requests = task.join().unwrap();
        assert_eq!(
            requests
                .iter()
                .filter(|r| r.get("action").is_some())
                .count(),
            1
        );
        assert_eq!(requests[0]["action"], vector["action"], "{name}");
    }
}

#[test]
fn modify_order_matches_reference_and_reconciles_ambiguous_responses() {
    use outcome_hip4::{
        read::Side,
        trading::{Direction, LimitOrder, OrderId, OrderReceipt, TimeInForce},
    };
    let fixture: Value = serde_json::from_str(include_str!("parity/orders.json")).unwrap();
    let reference = &fixture["modify"];
    let oid = reference["action"]["oid"].as_u64().unwrap();
    let replacement_id = fixture["clientId"].as_str().unwrap().parse().unwrap();
    let id = OrderId::new(27_590, Side::First, replacement_id).unwrap();
    let order = LimitOrder::new(id, Direction::Buy, "0.49", 21.try_into().unwrap())
        .unwrap()
        .with_time_in_force(TimeInForce::PostOnly);
    let status = |tag: &str, sz: &str| json!({"status":"order","order":{"status":tag,"statusTimestamp":3,"order":{"coin":"#275900","side":"B","limitPx":"0.49","sz":sz,"origSz":"21","oid":oid+1,"timestamp":2,"cloid":fixture["clientId"]}}});
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let owner = Address::repeat_byte(2);
    let (url, task) = server(vec![
        reference["response"].clone(),
        status("open", "21"),
        json!({"status":"ok","response":{"type":"cancel","data":{"statuses":["success"]}}}),
        status("canceled", "21"),
        json!({"status":"err","response":"original is no longer open"}),
        json!({"status":"ok","response":{"type":"order","data":{"statuses":[{"error":"would cross"}]}}}),
        json!({"status":"ok"}),
        json!({"status":"ok","response":{"type":"default"}}),
        json!({"status":"ok","response":{"type":"order","data":{"statuses":[]}}}),
        Value::Null,
    ]);
    let exchange = ExchangeClient::with_endpoint(Chain::Testnet, &url).unwrap();
    let info = InfoClient::new(&url).unwrap();
    let receipt = exchange
        .modify_order(
            oid,
            &order,
            Context::new(fixture["nonce"].as_u64().unwrap()),
            signer,
            |digest| {
                assert_eq!(
                    digest,
                    outcome_hip::signing::agent_digest(
                        Chain::Testnet,
                        reference["connectionId"].as_str().unwrap().parse().unwrap()
                    )
                );
                Ok(sign(&key, digest))
            },
        )
        .unwrap();
    assert!(matches!(receipt,Some(OrderReceipt::Resting{oid:actual}) if actual==oid+1));
    let open = info.order_status(owner, replacement_id).unwrap().unwrap();
    assert_eq!(
        (
            open.status.as_str(),
            open.order.limit_px.as_str(),
            open.order.sz.as_str()
        ),
        ("open", "0.49", "21")
    );
    exchange
        .cancel_order(id, Context::new(2), signer, |d| Ok(sign(&key, d)))
        .unwrap();
    assert_eq!(
        info.order_status(owner, replacement_id)
            .unwrap()
            .unwrap()
            .status,
        "canceled"
    );
    let modify =
        |n| exchange.modify_order(oid, &order, Context::new(n), signer, |d| Ok(sign(&key, d)));
    for (n, message) in [(3, "original is no longer open"), (4, "would cross")] {
        assert!(matches!(modify(n),Err(ExchangeError::Rejected(reason)) if reason==message));
    }
    for n in [5, 6] {
        assert!(modify(n).unwrap().is_none());
    }
    for n in [7, 8] {
        assert!(matches!(modify(n),Err(ExchangeError::Unconfirmed{nonce,..}) if nonce==n));
    }
    let requests = task.join().unwrap();
    assert_eq!(requests[0]["action"], reference["action"]);
    assert_eq!(requests.len(), 10);
}

#[test]
fn batches_preserve_mixed_results_in_input_order() {
    use outcome_hip4::{
        read::Side,
        trading::{CancelTarget, Direction, LimitOrder, OrderId, OrderReceipt},
    };
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let submit = |d| Ok(sign(&key, d));
    let orders = [1, 2].map(|n| {
        LimitOrder::new(
            OrderId::new(27_590, Side::First, alloy_primitives::B128::repeat_byte(n)).unwrap(),
            Direction::Buy,
            "0.49",
            21.try_into().unwrap(),
        )
        .unwrap()
    });
    let targets = [20, 21].map(|oid| CancelTarget::new(27_590, Side::First, oid).unwrap());
    let reply =
        |kind, entries| json!({"status":"ok","response":{"type":kind,"data":{"statuses":entries}}});
    let (url, task) = server(vec![
        reply(
            "order",
            json!([{"error":"price rejected"},{"resting":{"oid":21}}]),
        ),
        reply("cancel", json!(["success",{"error":"already filled"}])),
        reply("order", json!([{"resting":{"oid":20}}])),
        reply("cancel", json!([null, "success"])),
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url).unwrap();
    assert!(
        client
            .place_limits(&[], Context::new(1), signer, |_| panic!(
                "empty batch signed"
            ))
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        client.cancel_orders(&[], Context::new(1), signer, |_| panic!(
            "empty batch signed"
        )),
        Err(ExchangeError::InvalidOrder(_))
    ));
    let placed = client
        .place_limits(&orders, Context::new(1), signer, submit)
        .unwrap();
    assert!(
        matches!(&placed[..],[Err(ExchangeError::Rejected(msg)),Ok(OrderReceipt::Resting{oid:21})] if msg=="price rejected")
    );
    let canceled = client
        .cancel_orders(&targets, Context::new(2), signer, submit)
        .unwrap();
    assert!(
        matches!(&canceled[..],[Ok(()),Err(ExchangeError::Rejected(msg))] if msg=="already filled")
    );
    assert!(matches!(
        client.place_limits(&orders, Context::new(3), signer, submit),
        Err(ExchangeError::Unconfirmed { nonce: 3, .. })
    ));
    let uncertain = client
        .cancel_orders(&targets, Context::new(4), signer, submit)
        .unwrap();
    assert!(matches!(
        &uncertain[..],
        [Err(ExchangeError::Unconfirmed { nonce: 4, .. }), Ok(())]
    ));
    let requests = task.join().unwrap();
    assert_eq!(requests.len(), 4);
    assert_eq!(
        requests[0]["action"]["builder"],
        json!({"b":"0x6967d7acd1ec5f210e9590666498e0cc5d13a843","f":0,"s":[{"b":"0x51feebc79641338fd7250eb1c7dec610c99a46df","s":1}]})
    );
    assert_eq!(
        requests[0]["action"]["orders"][1]["c"],
        format!("{:#x}", alloy_primitives::B128::repeat_byte(2))
    );
    assert_eq!(
        requests[1]["action"],
        json!({"type":"cancel","cancels":[{"a":100_275_900,"o":20},{"a":100_275_900,"o":21}]})
    );
}

#[test]
fn schedule_refresh_clear_and_uncertain_refresh() {
    let fixture: Value = serde_json::from_str(include_str!("parity/orders.json")).unwrap();
    let schedules = fixture["schedules"].as_array().unwrap();
    let ack = json!({"status":"ok","response":{"type":"default"}});
    let (url, task) = server(vec![
        ack.clone(),
        ack.clone(),
        ack,
        json!({"status":"err","response":"deadline too soon"}),
        json!({"status":"ok","response":{"type":"cancel"}}),
        Value::Null,
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    for vector in schedules {
        let ctx = Context::new(vector["nonce"].as_u64().unwrap());
        client
            .schedule_cancel(vector["deadline"].as_u64(), ctx, signer, |digest| {
                assert_eq!(
                    digest,
                    outcome_hip::signing::agent_digest(
                        Chain::Testnet,
                        vector["connectionId"].as_str().unwrap().parse().unwrap()
                    )
                );
                Ok(sign(&key, digest))
            })
            .unwrap();
    }
    let submit = |n| {
        client.schedule_cancel(Some(n + 10_000), Context::new(n), signer, |d| {
            Ok(sign(&key, d))
        })
    };
    assert!(matches!(submit(4),Err(ExchangeError::Rejected(s)) if s=="deadline too soon"));
    for n in [5, 6] {
        assert!(matches!(submit(n),Err(ExchangeError::Unconfirmed{nonce,..}) if nonce==n));
    }
    let requests = task.join().unwrap();
    assert_eq!(requests.len(), 6);
    for (req, vector) in requests.iter().zip(schedules) {
        assert_eq!(req["action"], vector["action"]);
    }
    assert!(requests[2]["action"].get("time").is_none());
}

#[test]
fn protected_orders_send_one_ioc_at_the_callers_bound() {
    use outcome_hip4::{
        read::Side,
        trading::{LimitOrder, OrderId, OrderReceipt},
    };
    let response =
        |status| json!({"status":"ok","response":{"type":"order","data":{"statuses":[status]}}});
    let (url, task) = server(vec![
        response(json!({"filled":{"oid":31,"totalSz":"20","avgPx":"0.50"}})),
        response(json!({"filled":{"oid":32,"totalSz":"7","avgPx":"0.50"}})),
        response(json!({"error":"IOC order could not immediately match"})),
        Value::Null,
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Mainnet, &url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let size = 20.try_into().unwrap();
    let id = |n| OrderId::new(27_590, Side::First, alloy_primitives::B128::repeat_byte(n)).unwrap();
    assert!(LimitOrder::protected_buy(id(1), "0.501234", size).is_err());
    assert!(LimitOrder::protected_sell(id(2), "0.491234", size).is_err());
    let place =
        |order, n| client.place_limit(&order, Context::new(n), signer, |d| Ok(sign(&key, d)));
    assert!(
        matches!(place(LimitOrder::protected_buy(id(1),"0.51000",size).unwrap(),1),
        Ok(OrderReceipt::Filled {oid:31,total_sz,avg_px}) if total_sz=="20" && avg_px=="0.50")
    );
    assert!(
        matches!(place(LimitOrder::protected_sell(id(2),"0.49000",size).unwrap(),2),
        Ok(OrderReceipt::PartiallyFilled {oid:32,total_sz,avg_px}) if total_sz=="7" && avg_px=="0.50")
    );
    assert!(
        matches!(place(LimitOrder::protected_buy(id(3),"0.40",size).unwrap(),3),Err(ExchangeError::Rejected(reason)) if reason=="IOC order could not immediately match")
    );
    assert!(matches!(
        place(LimitOrder::protected_sell(id(4), "0.60", size).unwrap(), 4),
        Err(ExchangeError::Unconfirmed { nonce: 4, .. })
    ));
    let requests = task.join().unwrap();
    assert_eq!(requests.len(), 4);
    for (req, (n, buy, price)) in requests.iter().zip([
        (1, true, "0.51"),
        (2, false, "0.49"),
        (3, true, "0.4"),
        (4, false, "0.6"),
    ]) {
        assert_eq!(
            req["action"],
            json!({"type":"order","orders":[{"a":100_275_900,"b":buy,"p":price,"s":"20","r":false,"t":{"limit":{"tif":"Ioc"}},"c":format!("{:#x}",alloy_primitives::B128::repeat_byte(n))}],"grouping":"na","builder":{"b":"0xab5dbc057628bc18523c4cdfc0e1e2ebdbecb704","f":0,"s":[{"b":"0x51feebc79641338fd7250eb1c7dec610c99a46df","s":1}]}})
        );
    }
}

fn replacement_order(byte: u8, price: &str, shares: u64) -> outcome_hip4::trading::LimitOrder {
    use outcome_hip4::{
        read::Side,
        trading::{Direction, LimitOrder, OrderId, TimeInForce},
    };
    LimitOrder::new(
        OrderId::new(
            27_590,
            Side::First,
            alloy_primitives::B128::repeat_byte(byte),
        )
        .unwrap(),
        Direction::Buy,
        price,
        shares.try_into().unwrap(),
    )
    .unwrap()
    .with_time_in_force(TimeInForce::PostOnly)
}

#[test]
fn batch_modify_matches_reference_and_reconciles_replacement_id() {
    use outcome_hip4::trading::OrderReceipt;
    let fixture: Value = serde_json::from_str(include_str!("parity/orders.json")).unwrap();
    let reference = &fixture["batchModify"];
    let oid = 66_405_125_062;
    let cid = |byte| alloy_primitives::B128::repeat_byte(byte);
    let amendments = [
        (oid, replacement_order(4, "0.49", 21)),
        (oid + 1, replacement_order(5, "0.47", 22)),
    ];
    let reply = |statuses| json!({"status":"ok","response":{"type":"batchModify","data":{"statuses":statuses}}});
    let (url, task) = server(vec![
        reply(json!([{"error":"original already canceled"},{"resting":{"oid":91}}])),
        json!({"status":"order","order":{"status":"open","statusTimestamp":3,"order":{"coin":"#275900","side":"B","limitPx":"0.47","sz":"22","origSz":"22","oid":91,"timestamp":2,"cloid":format!("{:#x}",cid(5))}}}),
        json!({"status":"ok","response":{"type":"default"}}),
        json!({"status":"ok"}),
        reply(json!([{"resting":{"oid":92}}])),
        reply(json!([null,{"filled":{"oid":93,"totalSz":"4","avgPx":"0.46"}}])),
        json!({"status":"err","response":"batch rejected"}),
        Value::Null,
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let first = client
        .modify_orders(&amendments, Context::new(1), signer, |digest| {
            assert_eq!(
                digest,
                outcome_hip::signing::agent_digest(
                    Chain::Testnet,
                    reference["connectionId"].as_str().unwrap().parse().unwrap()
                )
            );
            Ok(sign(&key, digest))
        })
        .unwrap()
        .unwrap();
    assert!(
        matches!(&first[..],[Err(ExchangeError::Rejected(s)),Ok(OrderReceipt::Resting{oid:91})] if s=="original already canceled")
    );
    let status = InfoClient::new(&url)
        .unwrap()
        .order_status(Address::repeat_byte(2), cid(5))
        .unwrap()
        .unwrap();
    assert_eq!(status.order.oid, 91);
    assert_eq!(
        (
            status.status.as_str(),
            status.order.limit_px.as_str(),
            status.order.sz.as_str()
        ),
        ("open", "0.47", "22")
    );
    let submit = |nonce| {
        client.modify_orders(&amendments, Context::new(nonce), signer, |d| {
            Ok(sign(&key, d))
        })
    };
    for n in [2, 3] {
        assert!(submit(n).unwrap().is_none());
    }
    assert!(matches!(
        submit(4),
        Err(ExchangeError::Unconfirmed { nonce: 4, .. })
    ));
    let entries = submit(5).unwrap().unwrap();
    assert!(matches!(
        &entries[..],
        [
            Err(ExchangeError::Unconfirmed { nonce: 5, .. }),
            Ok(OrderReceipt::PartiallyFilled { oid: 93, .. })
        ]
    ));
    assert!(matches!(submit(6),Err(ExchangeError::Rejected(s)) if s=="batch rejected"));
    assert!(matches!(
        submit(7),
        Err(ExchangeError::Unconfirmed { nonce: 7, .. })
    ));
    let requests = task.join().unwrap();
    assert_eq!(requests.len(), 8);
    assert_eq!(requests[0]["action"], reference["action"]);
    assert_eq!(requests[1]["oid"], format!("{:#x}", cid(5)));
}

/// The Python SDK's vector for the HTTP client's `kind` request with `always_place`.
fn always_place_reference(kind: &str) -> Value {
    let vectors: Value = serde_json::from_str(include_str!("parity/trading-vectors.json")).unwrap();
    vectors["alwaysPlace"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["httpRequest"] == kind)
        .unwrap_or_else(|| panic!("no {kind} always_place vector"))
        .clone()
}

fn agent_digest_of(vector: &Value) -> B256 {
    vector["agentDigest"].as_str().unwrap().parse().unwrap()
}

/// The request's action as sent, keys in the order they were posted.
fn posted_action(request: &Value) -> String {
    serde_json::to_string(&request["action"]).unwrap()
}

#[test]
fn modify_with_always_place_sends_a_last_and_signs_it() {
    use outcome_hip4::{
        read::Side,
        trading::{Direction, LimitOrder, ModifyOptions, OrderId, OrderReceipt, TimeInForce},
    };
    let fixture: Value = serde_json::from_str(include_str!("parity/orders.json")).unwrap();
    let plain = &fixture["modify"];
    // The same request with `a: true`, hashed and signed by the Python SDK.
    let always = always_place_reference("modify");
    let nonce = fixture["nonce"].as_u64().unwrap();
    assert_eq!(always["nonce"], nonce);
    let oid = plain["action"]["oid"].as_u64().unwrap();
    let id = fixture["clientId"].as_str().unwrap().parse().unwrap();
    let order = LimitOrder::new(
        OrderId::new(27_590, Side::First, id).unwrap(),
        Direction::Buy,
        "0.49",
        21.try_into().unwrap(),
    )
    .unwrap()
    .with_time_in_force(TimeInForce::PostOnly);
    let ack = json!({"status":"ok","response":{"type":"default"}});
    let (url, task) = server(vec![
        ack.clone(),
        ack,
        json!({"status":"ok","response":{"type":"order","data":{"statuses":[{"filled":{"oid":oid+1,"totalSz":"21","avgPx":"0.49"}}]}}}),
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let on = ModifyOptions::default().with_always_place(true);
    assert!(on.always_place);
    assert!(!ModifyOptions::default().always_place);
    let modify = |options, expected: B256| {
        client.modify_order_with(oid, &order, options, Context::new(nonce), signer, |d| {
            assert_eq!(d, expected);
            Ok(sign(&key, d))
        })
    };

    // With the flag. Hyperliquid answers a successful modify, one that fills included, with
    // a bare acknowledgement only, so the normal result is `Ok(None)`.
    assert!(modify(on, agent_digest_of(&always)).unwrap().is_none());
    // Without it, the reference request and signature.
    let plain_digest = outcome_hip::signing::agent_digest(
        Chain::Testnet,
        plain["connectionId"].as_str().unwrap().parse().unwrap(),
    );
    modify(ModifyOptions::default(), plain_digest).unwrap();
    // Not what Hyperliquid sends for a modify today: a reply that does carry a receipt is
    // still parsed.
    let filled = modify(on, agent_digest_of(&always)).unwrap();
    assert!(matches!(filled, Some(OrderReceipt::Filled { oid: actual, .. }) if actual == oid + 1));

    let requests = task.join().unwrap();
    // Key order is wire order: `a` comes last, after `order`.
    let sent = posted_action(&requests[0]);
    assert_eq!(sent, serde_json::to_string(&always["action"]).unwrap());
    assert!(sent.ends_with(r#"},"a":true}"#), "{sent}");
    assert_eq!(
        posted_action(&requests[1]),
        serde_json::to_string(&plain["action"]).unwrap(),
        "no flag: byte-identical to the reference"
    );
}

#[test]
fn batch_modify_with_always_place_sends_a_last_and_signs_it() {
    use outcome_hip4::trading::ModifyOptions;
    let fixture: Value = serde_json::from_str(include_str!("parity/orders.json")).unwrap();
    let plain = &fixture["batchModify"];
    let always = always_place_reference("batchModify");
    assert_eq!(always["nonce"], 1);
    let amendments = [
        (66_405_125_062, replacement_order(4, "0.49", 21)),
        (66_405_125_063, replacement_order(5, "0.47", 22)),
    ];
    let ack = json!({"status":"ok","response":{"type":"default"}});
    let (url, task) = server(vec![ack.clone(), ack]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let modify = |options, expected: B256| {
        client.modify_orders_with(&amendments, options, Context::new(1), signer, |d| {
            assert_eq!(d, expected);
            Ok(sign(&key, d))
        })
    };

    let on = ModifyOptions::default().with_always_place(true);
    assert!(modify(on, agent_digest_of(&always)).unwrap().is_none());
    let plain_digest = outcome_hip::signing::agent_digest(
        Chain::Testnet,
        plain["connectionId"].as_str().unwrap().parse().unwrap(),
    );
    modify(ModifyOptions::default(), plain_digest).unwrap();

    let requests = task.join().unwrap();
    // One `a: true` for the whole batch, after `modifies`.
    let sent = posted_action(&requests[0]);
    assert_eq!(sent, serde_json::to_string(&always["action"]).unwrap());
    assert!(sent.ends_with(r#"}],"a":true}"#), "{sent}");
    assert_eq!(
        posted_action(&requests[1]),
        serde_json::to_string(&plain["action"]).unwrap(),
        "no flag: byte-identical to the reference"
    );
}

#[test]
fn batch_modify_validates_before_signing() {
    use outcome_hip4::trading::LimitOrder;
    let client = ExchangeClient::with_endpoint(Chain::Testnet, "http://127.0.0.1:1").unwrap();
    let signer = Address::ZERO;
    let no_write = |items: &[(u64, LimitOrder)]| {
        client.modify_orders(items, Context::new(8), signer, |_| {
            panic!("unexpected signer call")
        })
    };
    assert!(no_write(&[]).unwrap().unwrap().is_empty());
    assert!(matches!(
        no_write(&[
            (1, replacement_order(4, "0.49", 21)),
            (1, replacement_order(5, "0.47", 22))
        ]),
        Err(ExchangeError::InvalidOrder(_))
    ));
    assert!(matches!(
        no_write(&[
            (1, replacement_order(4, "0.49", 21)),
            (2, replacement_order(4, "0.47", 22))
        ]),
        Err(ExchangeError::InvalidOrder(_))
    ));
}

#[test]
fn native_market_orders_match_typescript_wire_and_signatures() {
    use outcome_hip4::{
        read::Side,
        trading::{Direction, OrderId, OrderReceipt},
    };
    let fixture: Value = serde_json::from_str(include_str!("parity/orders.json")).unwrap();
    let vectors = fixture["market"].as_array().unwrap();
    let (url, task) = server(vectors.iter().map(|v| v["response"].clone()).collect());
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url)
        .unwrap()
        .with_builder_fee(None);
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let id = OrderId::new(
        27_590,
        Side::First,
        fixture["clientId"].as_str().unwrap().parse().unwrap(),
    )
    .unwrap();
    for v in vectors {
        let direction = match v["name"].as_str().unwrap() {
            "buyFull" | "unmatched" => Direction::Buy,
            "sellPartial" => Direction::Sell,
            other => panic!("unexpected market fixture {other}"),
        };
        let result = client.place_market(
            id,
            direction,
            20.try_into().unwrap(),
            Context::new(1),
            signer,
            |digest| {
                assert_eq!(
                    digest,
                    outcome_hip::signing::agent_digest(
                        Chain::Testnet,
                        v["connectionId"].as_str().unwrap().parse().unwrap()
                    )
                );
                Ok(sign(&key, digest))
            },
        );
        match v["name"].as_str().unwrap() {
            "buyFull" => assert!(
                matches!(result, Ok(OrderReceipt::Filled { total_sz, avg_px, .. }) if total_sz=="20" && avg_px=="0.50")
            ),
            "sellPartial" => assert!(
                matches!(result, Ok(OrderReceipt::PartiallyFilled { total_sz, avg_px, .. }) if total_sz=="7" && avg_px=="0.48")
            ),
            _ => assert!(
                matches!(result, Err(ExchangeError::Rejected(reason)) if reason=="Market order could not immediately match")
            ),
        }
    }
    let requests = task.join().unwrap();
    assert_eq!(requests.len(), 3);
    for (req, vector) in requests.iter().zip(vectors) {
        assert_eq!(req["action"], vector["action"]);
    }
}

#[test]
fn decimal_limit_batch_matches_typescript_preflight_and_signature() {
    use outcome_hip4::{
        read::Side,
        trading::{Direction, NotionalCheck, OrderId, OrderReceipt, OrderSizing},
    };
    let fixture: Value = serde_json::from_str(include_str!("parity/orders.json")).unwrap();
    let v = &fixture["sizing"];
    let (url, task) = server(vec![
        json!({"status":"ok","response":{"type":"order","data":{"statuses":v["statuses"]}}}),
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url)
        .unwrap()
        .with_builder_fee(None);
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let sizing = OrderSizing::new("1.25").unwrap();
    let order = |byte, price, amount, check| {
        sizing.limit(
            OrderId::new(
                27_590,
                Side::First,
                alloy_primitives::B128::repeat_byte(byte),
            )
            .unwrap(),
            Direction::Buy,
            price,
            amount,
            check,
        )
    };
    let orders = [
        order(1, "0.499994", "2.5", NotionalCheck::LimitPrice),
        order(2, "0.499995", "2.5000", NotionalCheck::LimitPrice),
        order(3, "0.75", "4.999", NotionalCheck::MarkPrice("0.75")),
        order(4, "0.123456", "0.010", NotionalCheck::Skip),
    ];
    let results = client
        .place_checked_limits(orders, Context::new(1), signer, |digest| {
            assert_eq!(
                digest,
                outcome_hip::signing::agent_digest(
                    Chain::Testnet,
                    v["connectionId"].as_str().unwrap().parse().unwrap()
                )
            );
            Ok(sign(&key, digest))
        })
        .unwrap();
    assert_eq!(
        json!(results.iter().map(Result::is_ok).collect::<Vec<_>>()),
        v["accepted"]
    );
    assert!(
        matches!(&results[..], [Err(ExchangeError::InvalidOrder(_)),Ok(OrderReceipt::Filled { total_sz,.. }),Err(ExchangeError::InvalidOrder(_)),Ok(OrderReceipt::Resting { .. })] if total_sz=="2.5")
    );
    assert_eq!(task.join().unwrap()[0]["action"], v["action"]);
    let invalid = order(1, "1.000001", "100", NotionalCheck::Skip);
    assert!(matches!(
        &client
            .place_checked_limits([invalid], Context::new(2), signer, |_| panic!(
                "unexpected signature"
            ))
            .unwrap()[..],
        [Err(ExchangeError::InvalidOrder(_))]
    ));
    for mark in ["0.001", "0.999"] {
        assert!(order(1, "0.5", "125", NotionalCheck::MarkPrice(mark)).is_ok());
        assert!(order(1, "0.5", "124.999", NotionalCheck::MarkPrice(mark)).is_err());
    }
    assert!(OrderSizing::new("0.99").is_err());
    assert!(order(1, "0.5", "0", NotionalCheck::Skip).is_err());
}

#[test]
fn market_decimal_preserves_fractional_sizes() {
    use outcome_hip4::{
        read::Side,
        trading::{Direction, OrderId, OrderReceipt},
    };
    let (url, task) = server(vec![
        json!({"status":"ok","response":{"type":"order","data":{"statuses":[{"filled":{"oid":7,"totalSz":"0.00000001","avgPx":"0.5"}}]}}}),
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let id = OrderId::new(1, Side::First, alloy_primitives::B128::repeat_byte(1)).unwrap();
    let place = |sz| {
        client.place_market_decimal(id, Direction::Sell, sz, Context::new(1), signer, |d| {
            Ok(sign(&key, d))
        })
    };
    assert!(matches!(place("0"), Err(ExchangeError::InvalidOrder(_))));
    assert!(matches!(
        place("0.00000002000"),
        Ok(OrderReceipt::PartiallyFilled { oid: 7, .. })
    ));
    let requests = task.join().unwrap();
    assert_eq!(requests[0]["action"]["orders"][0]["s"], "0.00000002");
    assert_eq!(
        requests[0]["action"]["builder"],
        json!({"b":"0x6967d7acd1ec5f210e9590666498e0cc5d13a843","f":0,"s":[{"b":"0x51feebc79641338fd7250eb1c7dec610c99a46df","s":1}]})
    );
}

#[test]
fn builder_batch_matches_typescript_and_rejects_mixed_fees_before_signing() {
    use outcome_hip4::{
        read::Side,
        trading::{BuilderFee, Direction, LimitOrder, OrderId},
    };
    let fixture: Value = serde_json::from_str(include_str!("parity/orders.json")).unwrap();
    let v = &fixture["builder"];
    let builder = Address::repeat_byte(0xab);
    let sub = Address::repeat_byte(0xcd);
    let fee = BuilderFee::new(builder, 25)
        .with_splits(&[(sub, 50_000)])
        .unwrap();
    for invalid in [
        vec![(sub, 0)],
        vec![(builder, 1)],
        vec![(sub, 1), (sub, 2)],
        vec![(sub, 1); 6],
        vec![(sub, 100_000), (builder, 1)],
    ] {
        assert!(fee.clone().with_splits(&invalid).is_err());
    }
    let reply =
        |statuses| json!({"status":"ok","response":{"type":"order","data":{"statuses":statuses}}});
    let (url, task) = server(vec![
        reply(json!([{"resting":{"oid":1}},{"resting":{"oid":2}}])),
        reply(json!([{"resting":{"oid":3}}])),
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url)
        .unwrap()
        .with_builder_fee(Some(fee.clone()));
    let order = |byte| {
        LimitOrder::new(
            OrderId::new(
                27_590,
                Side::First,
                alloy_primitives::B128::repeat_byte(byte),
            )
            .unwrap(),
            Direction::Buy,
            "0.51",
            20.try_into().unwrap(),
        )
        .unwrap()
    };
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let invalid = fee
        .clone()
        .with_splits(&[(sub, 0)])
        .map(|config| order(2).with_builder_fee(config));
    assert!(matches!(
        client.place_checked_limits(
            [Ok(order(1)), invalid],
            Context::new(1),
            signer,
            |_| panic!("unexpected signature")
        ),
        Err(ExchangeError::InvalidBuilder(_))
    ));
    let mixed = [
        order(1),
        order(2).with_builder_fee(fee.clone().with_rate(26)),
    ];
    assert!(matches!(
        client.place_limits(&mixed, Context::new(1), signer, |_| panic!(
            "unexpected signature"
        )),
        Err(ExchangeError::InvalidOrder(_))
    ));
    let orders = [order(1), order(2).with_builder_fee(fee.clone())];
    let receipts = client
        .place_limits(&orders, Context::new(1), signer, |digest| {
            assert_eq!(
                digest,
                outcome_hip::signing::agent_digest(
                    Chain::Testnet,
                    v["connectionId"].as_str().unwrap().parse().unwrap()
                )
            );
            Ok(sign(&key, digest))
        })
        .unwrap();
    assert!(receipts.iter().all(Result::is_ok));
    let override_fee = fee.with_rate(7).with_splits(&[]).unwrap();
    client
        .place_limit(
            &order(3).with_builder_fee(override_fee),
            Context::new(2),
            signer,
            |d| Ok(sign(&key, d)),
        )
        .unwrap();
    let requests = task.join().unwrap();
    assert_eq!(requests[0]["action"], v["action"]);
    assert_eq!(
        requests[1]["action"]["builder"],
        json!({"b":format!("{builder:#x}"),"f":7})
    );
}

#[test]
fn wallet_builder_approval_and_readback_match_reference() {
    let v: Value = serde_json::from_str(include_str!("parity/orders.json")).unwrap();
    let builder = Address::repeat_byte(0xab);
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let owner =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    for (chain, name) in [(Chain::Testnet, "testnet"), (Chain::Mainnet, "mainnet")] {
        let expected: B256 = v["approvals"][name].as_str().unwrap().parse().unwrap();
        let (url, task) = server(vec![
            json!({"status":"ok","response":{"type":"default"}}),
            json!("25"),
            json!([format!("{builder:#x}")]),
            json!({"status":"ok"}),
            json!(0),
        ]);
        let exchange = ExchangeClient::with_endpoint(chain, &url).unwrap();
        let info = InfoClient::new(&url).unwrap();
        assert!(matches!(
            exchange.approve_builder_fee(builder, 25, 1, Address::ZERO, |d| Ok(sign(&key, d))),
            Err(ExchangeError::Signing(_))
        ));
        exchange
            .approve_builder_fee(builder, 25, 1, owner, |d| {
                assert_eq!(d, expected);
                Ok(sign(&key, d))
            })
            .unwrap();
        assert_eq!(info.max_builder_fee(owner, builder).unwrap(), 25);
        assert_eq!(info.approved_builders(owner).unwrap(), vec![builder]);
        exchange
            .approve_builder_fee(builder, 0, 2, owner, |d| Ok(sign(&key, d)))
            .unwrap();
        assert_eq!(info.max_builder_fee(owner, builder).unwrap(), 0);
        let requests = task.join().unwrap();
        assert_eq!(
            requests[0]["action"],
            json!({"type":"approveBuilderFee","signatureChainId":chain.signature_chain_id(),"hyperliquidChain":chain.name(),"maxFeeRate":"0.025%","builder":format!("{builder:#x}"),"nonce":1})
        );
        assert_eq!(requests[0]["nonce"], 1);
        assert!(requests[0].get("vaultAddress").is_none());
        assert_eq!(
            requests[1],
            json!({"type":"maxBuilderFee","user":format!("{owner:#x}"),"builder":format!("{builder:#x}")})
        );
        assert_eq!(
            requests[2],
            json!({"type":"approvedBuilders","user":format!("{owner:#x}")})
        );
        assert_eq!(requests[3]["action"]["maxFeeRate"], "0%");
    }
}

#[test]
fn share_conversions_match_typescript_wire_and_signatures() {
    use outcome_hip4::trading::{
        MergeAmount::{All, Exact},
        ShareConversion::*,
    };
    let fixture: Value = serde_json::from_str(include_str!("parity/orders.json")).unwrap();
    let vectors = fixture["conversions"].as_array().unwrap();
    let conversions = [
        SplitOutcome {
            outcome: 5,
            amount: "12.5",
        },
        MergeOutcome {
            outcome: 5,
            amount: Exact("10"),
        },
        MergeOutcome {
            outcome: 5,
            amount: All,
        },
        MergeQuestion {
            question: 3,
            amount: Exact("0.01"),
        },
        MergeQuestion {
            question: 3,
            amount: All,
        },
        NegateOutcome {
            question: 3,
            outcome: 5,
            amount: "20",
        },
    ];
    assert_eq!(vectors.len(), conversions.len());
    let (url, task) = server(vec![json!({"status":"ok"}); vectors.len()]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    for (action, v) in conversions.into_iter().zip(vectors) {
        client
            .convert_shares(action, Context::new(1), signer, |digest| {
                assert_eq!(
                    digest,
                    outcome_hip::signing::agent_digest(
                        Chain::Testnet,
                        v["connectionId"].as_str().unwrap().parse().unwrap()
                    )
                );
                Ok(sign(&key, digest))
            })
            .unwrap();
    }
    for (req, v) in task.join().unwrap().iter().zip(vectors) {
        assert_eq!(req["action"], v["action"]);
    }
}

/// Inputs the TypeScript SDK's canonical-decimal change (Outcome-xyz/hip4#32) normalises to a
/// positive amount, with its output. This SDK parses them the same way and signs the same text.
const TS_NORMALISED: [(&str, &str); 6] = [
    ("0011.11", "11.11"),
    ("000.5", "0.5"),
    ("1.0", "1"),
    ("12.3400", "12.34"),
    ("5", "5"),
    ("0.65", "0.65"),
];

/// Inputs that TypeScript normalises to zero. Both SDKs refuse a zero share-conversion amount.
const TS_ZERO: [&str; 3] = ["00", "0.000", "0"];

/// Inputs that TypeScript normalises but this SDK refuses, on purpose: the crate's plain-decimal
/// parser (shared with the order builders) takes no sign, exponent, or leading or trailing `.`.
/// TypeScript turns these into "0.5", "5", "0.25", "0" (three times), "1", and the expanded
/// exponent forms.
const TS_NORMALISED_RUST_REFUSES: [&str; 17] = [
    ".5",
    "+5",
    "+0.25",
    "-0",
    "-0.0",
    "-.0",
    "1.",
    "1e21",
    "1E+21",
    "1.5e3",
    "1.5E-3",
    "1e-7",
    "123.456e-2",
    "0.00012e4",
    "5e0",
    "1e-05",
    "2.5e100",
];

/// The inputs the TypeScript SDK refuses outright.
const TS_REJECTED: [&str; 28] = [
    "",
    " ",
    " 1.5",
    "1.5 ",
    "\t1",
    "1\n",
    "1,5",
    "1,000.5",
    "1.2.3",
    "..5",
    ".",
    "+",
    "-",
    "+-1",
    "e5",
    "1e",
    "1e+",
    "1e2.5",
    "NaN",
    "Infinity",
    "-Infinity",
    "abc",
    "0x10",
    "1_000",
    "-5",
    "-0.1",
    "-1e-7",
    "1e5000",
];

fn every_conversion(amount: &str) -> [outcome_hip4::trading::ShareConversion<'_>; 4] {
    use outcome_hip4::trading::{MergeAmount::Exact, ShareConversion::*};
    [
        SplitOutcome { outcome: 5, amount },
        MergeOutcome {
            outcome: 5,
            amount: Exact(amount),
        },
        MergeQuestion {
            question: 3,
            amount: Exact(amount),
        },
        NegateOutcome {
            question: 3,
            outcome: 5,
            amount,
        },
    ]
}

/// The exchange's canonical form: `0` or digits without a leading zero, then optionally `.`
/// and digits that do not end in `0`.
fn is_canonical(s: &str) -> bool {
    let (int, frac) = s.split_once('.').map_or((s, None), |(i, f)| (i, Some(f)));
    let int_ok = int == "0"
        || (!int.is_empty() && !int.starts_with('0') && int.bytes().all(|b| b.is_ascii_digit()));
    let frac_ok = frac.is_none_or(|f| {
        !f.is_empty() && !f.ends_with('0') && f.bytes().all(|b| b.is_ascii_digit())
    });
    int_ok && frac_ok
}

fn assert_refused(amount: &str, reason: Option<&str>) {
    let client = ExchangeClient::with_endpoint(Chain::Testnet, "http://127.0.0.1:9").unwrap();
    for conversion in every_conversion(amount) {
        let result = client.convert_shares(conversion, Context::new(1), Address::ZERO, |_| {
            panic!("signed a refused amount {amount:?}")
        });
        match result {
            Err(ExchangeError::InvalidOrder(message)) => {
                if let Some(reason) = reason {
                    assert_eq!(message, reason, "{amount:?} in {conversion:?}");
                }
            }
            other => panic!("{amount:?} in {conversion:?}: {other:?}"),
        }
    }
}

#[test]
fn share_conversions_refuse_what_typescript_refuses() {
    for amount in TS_REJECTED {
        assert_refused(amount, None);
    }
}

#[test]
fn share_conversions_refuse_zero_in_any_spelling() {
    for amount in TS_ZERO.into_iter().chain(["0.0", "000.000"]) {
        assert_refused(amount, Some("conversion amount must be positive"));
    }
}

#[test]
fn share_conversions_refuse_signs_exponents_and_bare_points_typescript_normalises() {
    for amount in TS_NORMALISED_RUST_REFUSES.into_iter().chain(["10.", "-1"]) {
        assert_refused(amount, None);
    }
}

#[test]
fn share_conversions_sign_the_canonical_form_typescript_signs() {
    // The TypeScript table, plus leading and trailing zeros the canonical form strips.
    let cases: Vec<(&str, &str)> = TS_NORMALISED
        .into_iter()
        .chain([
            ("007", "7"),
            ("0007.10", "7.1"),
            ("12.500", "12.5"),
            ("00.5", "0.5"),
            ("01", "1"),
            ("0.50", "0.5"),
            ("1.10", "1.1"),
            ("100", "100"),
            ("0.01", "0.01"),
            ("0.123456789", "0.123456789"),
            ("1000000000000000000000", "1000000000000000000000"),
        ])
        .collect();
    let (url, task) = server(vec![json!({"status":"ok"}); cases.len() * 4]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer = signer_of(&key);
    for (amount, _) in &cases {
        for conversion in every_conversion(amount) {
            client
                .convert_shares(conversion, Context::new(1), signer, |d| Ok(sign(&key, d)))
                .unwrap_or_else(|e| panic!("{amount:?} in {conversion:?}: {e}"));
        }
    }
    let requests = task.join().unwrap();
    assert_eq!(requests.len(), cases.len() * 4);
    let expected = cases.iter().flat_map(|(input, out)| [(*input, *out); 4]);
    for (req, (input, out)) in requests.iter().zip(expected) {
        let action = req["action"].as_object().unwrap();
        let (_, body) = action.iter().find(|(k, _)| *k != "type").unwrap();
        let sent = body["amount"].as_str().unwrap();
        assert_eq!(sent, out, "{input:?}");
        assert!(is_canonical(sent), "{input:?} signed as {sent:?}");
        assert!(
            outcome_hip4::actions::WireSize::parse(sent).is_ok(),
            "{sent:?}"
        );
    }
}

#[test]
fn share_conversion_normalised_amount_signs_like_its_canonical_form() {
    use outcome_hip4::trading::{MergeAmount::Exact, ShareConversion::MergeOutcome};
    let (url, task) = server(vec![json!({"status":"ok"}); 2]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer = signer_of(&key);
    let mut digests = Vec::new();
    for amount in ["0012.500", "12.5"] {
        let conversion = MergeOutcome {
            outcome: 5,
            amount: Exact(amount),
        };
        client
            .convert_shares(conversion, Context::new(1), signer, |d| {
                digests.push(d);
                Ok(sign(&key, d))
            })
            .unwrap();
    }
    assert_eq!(digests[0], digests[1]);
    let requests = task.join().unwrap();
    assert_eq!(requests[0]["action"], requests[1]["action"]);
}

#[test]
fn share_conversions_validate_and_distinguish_rejection_from_uncertainty() {
    use outcome_hip4::trading::{MergeAmount, ShareConversion};
    let (url, task) = server(vec![
        json!({"status":"err","response":{"error":"insufficient paired shares"}}),
        Value::Null,
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url).unwrap();
    for amount in ["0.000", "-1", "", "1e2", "1.2.3"] {
        let conversion = ShareConversion::MergeOutcome {
            outcome: 5,
            amount: MergeAmount::Exact(amount),
        };
        assert!(matches!(
            client.convert_shares(conversion, Context::new(1), Address::ZERO, |_| panic!(
                "unexpected signature"
            )),
            Err(ExchangeError::InvalidOrder(_))
        ));
    }
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let merge = |nonce| {
        client.convert_shares(
            ShareConversion::MergeOutcome {
                outcome: 5,
                amount: MergeAmount::All,
            },
            Context::new(nonce),
            signer,
            |d| Ok(sign(&key, d)),
        )
    };
    assert!(
        matches!(merge(2),Err(ExchangeError::Rejected(message)) if message=="insufficient paired shares")
    );
    assert!(matches!(
        merge(3),
        Err(ExchangeError::Unconfirmed { nonce: 3, .. })
    ));
    assert_eq!(task.join().unwrap().len(), 2);
}

#[test]
fn rounded_limit_price_matches_display_and_typescript_signature() {
    use outcome_hip4::{
        read::Side,
        trading::{Direction, LimitOrder, NotionalCheck, OrderId, OrderSizing},
    };
    let fixture: Value = serde_json::from_str(include_str!("parity/orders.json")).unwrap();
    let cases = fixture["roundedLimits"].as_array().unwrap();
    let reply = json!({"status":"ok","response":{"type":"order","data":{"statuses":[{"resting":{"oid":1}}]}}});
    let (url, task) = server(vec![reply; cases.len()]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url)
        .unwrap()
        .with_builder_fee(None);
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let id = OrderId::new(27_590, Side::First, alloy_primitives::B128::repeat_byte(3)).unwrap();
    let sizing = OrderSizing::default();
    let prepare = |input| sizing.limit(id, Direction::Buy, input, "20", NotionalCheck::LimitPrice);
    for case in cases {
        let input = case["input"].as_str().unwrap();
        let order = prepare(input).unwrap();
        assert_eq!(
            order.price(),
            case["action"]["orders"][0]["p"].as_str().unwrap()
        );
        client
            .place_limit(&order, Context::new(1), signer, |digest| {
                assert_eq!(
                    digest,
                    outcome_hip::signing::agent_digest(
                        Chain::Testnet,
                        case["connectionId"].as_str().unwrap().parse().unwrap()
                    )
                );
                Ok(sign(&key, digest))
            })
            .unwrap();
        let size = 20.try_into().unwrap();
        assert!(LimitOrder::new(id, Direction::Buy, input, size).is_err());
        assert!(LimitOrder::protected_buy(id, input, size).is_err());
        assert!(LimitOrder::protected_sell(id, input, size).is_err());
    }
    for (request, case) in task.join().unwrap().iter().zip(cases) {
        assert_eq!(request["action"], case["action"]);
    }
    for input in ["0", "0.000004", "1", "1.000001"] {
        assert!(
            sizing
                .limit(id, Direction::Buy, input, "20", NotionalCheck::Skip)
                .is_err()
        );
    }
}

#[test]
fn mixed_market_and_limit_batch_matches_typescript() {
    use outcome_hip4::{
        read::Side,
        trading::{
            BatchOrder, Direction, NotionalCheck, OrderId, OrderReceipt, OrderSizing, TimeInForce,
        },
    };
    let reference: Value = serde_json::from_str(include_str!("parity/orders.json")).unwrap();
    let v = &reference["mixedBatch"];
    let (url, task) = server(vec![
        json!({"status":"ok","response":{"type":"order","data":{"statuses":v["statuses"]}}}),
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, &url)
        .unwrap()
        .with_builder_fee(None);
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let id = |byte| {
        OrderId::new(
            27_590,
            Side::First,
            alloy_primitives::B128::repeat_byte(byte),
        )
        .unwrap()
    };
    let sizing = OrderSizing::default();
    assert_eq!(sizing.min_order_notional(), "1");
    assert_eq!(
        OrderSizing::new("10.500").unwrap().min_order_notional(),
        "10.5"
    );
    let limit = |byte, sz| {
        sizing
            .limit(
                id(byte),
                Direction::Buy,
                "0.51",
                sz,
                NotionalCheck::LimitPrice,
            )
            .map(|o| BatchOrder::from(&o.with_time_in_force(TimeInForce::PostOnly)))
    };
    let orders = [
        BatchOrder::market(id(1), Direction::Sell, "2.500"),
        limit(2, "1"),
        limit(3, "20"),
    ];
    let results = client
        .place_orders(orders, Context::new(1), signer, |d| {
            assert_eq!(
                d,
                outcome_hip::signing::agent_digest(
                    Chain::Testnet,
                    v["connectionId"].as_str().unwrap().parse().unwrap()
                )
            );
            Ok(sign(&key, d))
        })
        .unwrap();
    assert_eq!(
        json!(results.iter().map(Result::is_ok).collect::<Vec<_>>()),
        v["accepted"]
    );
    assert!(matches!(
        &results[..],
        [
            Ok(OrderReceipt::PartiallyFilled { .. }),
            Err(ExchangeError::InvalidOrder(_)),
            Ok(OrderReceipt::Resting { .. })
        ]
    ));
    assert_eq!(task.join().unwrap()[0]["action"], v["action"]);
}

#[test]
fn portfolio_cache_reuses_metadata_and_refreshes_for_new_holdings() {
    use outcome_hip4::read::PositionCache;
    let fixture: Value = serde_json::from_str(include_str!("parity/portfolio.json")).unwrap();
    let snapshot = &fixture["snapshot"];
    let balances = json!({"balances":snapshot["balances"]});
    let mut expanded = balances.clone();
    let mut new_balance = snapshot["balances"].as_array().unwrap()[0].clone();
    new_balance["coin"] = json!("#987650");
    new_balance["total"] = json!("2");
    new_balance["entryNtl"] = json!("1");
    expanded["balances"]
        .as_array_mut()
        .unwrap()
        .push(new_balance);
    let mids = &snapshot["mids"];
    let meta = &snapshot["meta"];
    let templates = &snapshot["templates"];
    let (url, task) = server(vec![
        balances.clone(),
        mids.clone(),
        meta.clone(),
        templates.clone(),
        balances,
        mids.clone(),
        expanded.clone(),
        mids.clone(),
        meta.clone(),
        templates.clone(),
        expanded,
        mids.clone(),
        json!({"balances":[]}),
    ]);
    let info = InfoClient::new(url).unwrap();
    let mut cache = PositionCache::default();
    let mut poll = || {
        info.positions_with_cache(Address::ZERO, &mut cache)
            .unwrap()
    };
    for _ in 0..2 {
        assert_eq!(json!(poll()), fixture["positions"]);
    }
    for _ in 0..2 {
        assert!(poll().iter().any(|p| p.outcome == "#987650"));
    }
    assert!(poll().is_empty());
    let requests = task.join().unwrap();
    let kinds: Vec<_> = requests
        .iter()
        .map(|r| r["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "spotClearinghouseState",
            "allMids",
            "outcomeMeta",
            "outcomeTemplates",
            "spotClearinghouseState",
            "allMids",
            "spotClearinghouseState",
            "allMids",
            "outcomeMeta",
            "outcomeTemplates",
            "spotClearinghouseState",
            "allMids",
            "spotClearinghouseState"
        ]
    );
}

#[test]
fn portfolio_snapshots_and_activity_match_typescript() {
    let source = std::env::var_os("HIP4_PORTFOLIO_FIXTURE").map_or_else(
        || include_str!("parity/portfolio.json").to_owned(),
        |p| std::fs::read_to_string(p).unwrap(),
    );
    let f: Value = serde_json::from_str(&source).unwrap();
    let s = &f["snapshot"];
    let replies = vec![
        json!({"balances":s["balances"]}),
        s["mids"].clone(),
        s["meta"].clone(),
        s["templates"].clone(),
        s["fills"].clone(),
        json!([{"hash":"0xabc","time":99,"delta":{"type":"transfer","newField":7}}]),
        json!({"balances":s["balances"]}),
        json!([]),
    ];
    let (url, task) = server(replies);
    let info = InfoClient::new(&url).unwrap();
    let user = Address::repeat_byte(3);
    let positions = info.position_updates(user).next().unwrap().unwrap();
    assert_eq!(serde_json::to_value(positions).unwrap(), f["positions"]);
    assert_eq!(
        serde_json::to_value(info.activity_by_time(user, 10, 200).unwrap()).unwrap(),
        f["activity"]
    );
    assert_eq!(info.ledger_updates(user).unwrap()[0].delta["newField"], 7);
    assert_eq!(
        info.spot_balances(user).unwrap().len(),
        s["balances"].as_array().unwrap().len()
    );
    assert!(info.open_orders(user).unwrap().is_empty());
    assert!(info.fills_by_time(user, 201, 200).is_err());
    let reqs = task.join().unwrap();
    assert_eq!(
        reqs[4],
        json!({"type":"userFillsByTime","user":format!("{user:#x}"),"startTime":10,"endTime":200,"aggregateByTime":true,"reversed":true,"dex":"ALL_DEXS"})
    );
    assert_eq!(
        reqs[5],
        json!({"type":"userNonFundingLedgerUpdates","user":format!("{user:#x}")})
    );
}

#[test]
fn presigned_submission_verifies_before_sending() {
    let (url, task) = server(vec![
        json!({"status":"ok","response":{"type":"outcomeDeploy","data":{"outcome":16638}}}),
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let ctx = Context::new(9);
    let digest = outcome_hip::signing::l1_action_digest(&register(), ctx, Chain::Testnet).unwrap();
    let presigned = sign(&key, digest);

    assert!(matches!(
        client.submit_signed(&register(), Context::new(10), signer, presigned.clone()),
        Err(ExchangeError::Signing(_))
    ));
    let response = client
        .submit_signed(&register(), ctx, signer, presigned)
        .unwrap();
    assert_eq!(
        outcome_hip4::deploy_acceptance(&register(), &response),
        Some(outcome_hip4::DeployAcceptance::Assigned(16638))
    );
    let requests = task.join().unwrap();
    assert_eq!(
        requests.len(),
        1,
        "a mismatched signature never reaches the wire"
    );
    assert_eq!(requests[0]["nonce"], 9);
}

#[derive(Default)]
struct Recorder(std::sync::Mutex<Vec<(String, outcome_hip4::read::CallResult)>>);

impl outcome_hip4::read::Observer for Recorder {
    fn on_call(&self, call: &outcome_hip4::read::Call<'_>) {
        assert_eq!(call.endpoint, outcome_hip4::read::Endpoint::Exchange);
        self.0
            .lock()
            .unwrap()
            .push((call.kind.to_owned(), call.result));
    }
}

#[cfg(feature = "async")]
#[tokio::test]
async fn async_submission_matches_blocking_classification_and_reports_calls() {
    use outcome_hip4::{AsyncExchangeClient, read::CallResult};
    use std::sync::Arc;

    let (url, task) = server(vec![
        json!({"status":"ok","response":{"type":"default"}}),
        json!({"status":"err","response":"venue rejected"}),
        json!({"status":"unexpected"}),
    ]);
    let recorder = Arc::new(Recorder::default());
    let client = AsyncExchangeClient::with_endpoint(Chain::Testnet, url)
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer =
        Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..]);
    let ctx = Context::new(3);
    let presigned = sign(
        &key,
        outcome_hip::signing::l1_action_digest(&register(), ctx, Chain::Testnet).unwrap(),
    );

    let accepted = client
        .submit_signed(&register(), ctx, signer, presigned.clone())
        .await
        .unwrap();
    assert_eq!(
        outcome_hip4::deploy_acceptance(&register(), &accepted),
        Some(outcome_hip4::DeployAcceptance::Unassigned)
    );
    assert!(matches!(
        client.submit(&register(), ctx, signer, async |d| Ok(sign(&key, d))).await,
        Err(ExchangeError::Rejected(reason)) if reason == "venue rejected"
    ));
    assert!(matches!(
        client
            .submit_signed(&register(), ctx, signer, presigned)
            .await,
        Err(ExchangeError::Unconfirmed { nonce: 3, .. })
    ));
    assert_eq!(task.join().unwrap().len(), 3);
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![
            (KIND.to_owned(), CallResult::Success),
            (KIND.to_owned(), CallResult::Rejected),
            (KIND.to_owned(), CallResult::Failed),
        ]
    );
}

const KIND: &str = "registerStandaloneOutcomeFromTemplate";

fn signer_of(key: &SigningKey) -> Address {
    Address::from_raw_public_key(&key.verifying_key().to_sec1_point(false).as_bytes()[1..])
}

/// Accepts one request, then sends `head` and stalls.
fn stalling(head: &'static str) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        read_request(&socket);
        socket.write_all(head.as_bytes()).unwrap();
        socket.flush().unwrap();
        thread::sleep(Duration::from_secs(2));
    });
    (url, task)
}

#[test]
fn a_blocking_body_timeout_is_unconfirmed_and_reported_as_timeout() {
    use outcome_hip4::read::CallResult;
    use std::sync::Arc;

    let (url, task) = stalling(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 1000\r\n\r\n{\"status\":",
    );
    let recorder = Arc::new(Recorder::default());
    let client = ExchangeClient::with_endpoint(Chain::Testnet, url)
        .unwrap()
        .with_timeout(Duration::from_millis(300))
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    assert!(matches!(
        client.submit(&register(), Context::new(4), signer_of(&key), |d| Ok(sign(
            &key, d
        ))),
        Err(ExchangeError::Unconfirmed { nonce: 4, .. })
    ));
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![(KIND.to_owned(), CallResult::Timeout)]
    );
    task.join().unwrap();
}

#[test]
fn an_order_reply_that_fails_interpretation_is_not_counted_as_success() {
    use alloy_primitives::B128;
    use outcome_hip4::{
        read::{CallResult, Side},
        trading::{Direction, LimitOrder, OrderId},
    };
    use std::sync::Arc;

    let (url, task) = server(vec![
        json!({"status":"ok","response":{"type":"order","data":{"statuses":[]}}}),
    ]);
    let recorder = Arc::new(Recorder::default());
    let client = ExchangeClient::with_endpoint(Chain::Testnet, url)
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let id = OrderId::new(1, Side::First, B128::repeat_byte(5)).unwrap();
    let order = LimitOrder::new(id, Direction::Buy, "0.5", 1.try_into().unwrap()).unwrap();
    assert!(matches!(
        client.place_limit(&order, Context::new(5), signer_of(&key), |d| Ok(sign(
            &key, d
        ))),
        Err(ExchangeError::Unconfirmed { nonce: 5, .. })
    ));
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![("order".to_owned(), CallResult::Failed)]
    );
    task.join().unwrap();
}

#[cfg(feature = "async")]
#[tokio::test]
async fn an_async_reply_over_one_mib_is_unconfirmed() {
    use outcome_hip4::{AsyncExchangeClient, read::CallResult};
    use std::sync::Arc;

    // The client stops reading past the limit, so the server's write may fail; don't join it.
    let (url, _task) = server(vec![
        json!({"status":"ok","response":{"type":"default","pad":"x".repeat(1 << 20)}}),
    ]);
    let recorder = Arc::new(Recorder::default());
    let client = AsyncExchangeClient::with_endpoint(Chain::Testnet, url)
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    assert!(matches!(
        client
            .submit(&register(), Context::new(6), signer_of(&key), async |d| Ok(
                sign(&key, d)
            ))
            .await,
        Err(ExchangeError::Unconfirmed { nonce: 6, .. })
    ));
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![(KIND.to_owned(), CallResult::Failed)]
    );
}

#[cfg(feature = "async")]
#[tokio::test]
async fn an_async_stall_before_headers_is_unconfirmed_and_reported_as_timeout() {
    use outcome_hip4::{AsyncExchangeClient, read::CallResult};
    use std::sync::Arc;

    let (url, task) = stalling("");
    let recorder = Arc::new(Recorder::default());
    let client = AsyncExchangeClient::with_endpoint(Chain::Testnet, url)
        .unwrap()
        .with_timeout(Duration::from_millis(300))
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    assert!(matches!(
        client
            .submit(&register(), Context::new(7), signer_of(&key), async |d| Ok(
                sign(&key, d)
            ))
            .await,
        Err(ExchangeError::Unconfirmed { nonce: 7, .. })
    ));
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![(KIND.to_owned(), CallResult::Timeout)]
    );
    task.join().unwrap();
}

/// Accepts one request, sends `head`, then one byte every 100 ms for about 3 s.
fn trickling(head: &'static str) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        read_request(&socket);
        let _ = socket.write_all(head.as_bytes());
        for _ in 0..30 {
            thread::sleep(Duration::from_millis(100));
            if socket
                .write_all(b" ")
                .and_then(|()| socket.flush())
                .is_err()
            {
                return;
            }
        }
    });
    (url, task)
}

const SLOW_HEAD: &str =
    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 100000\r\n\r\n";

#[test]
fn a_trickling_blocking_reply_stops_near_the_timeout() {
    use outcome_hip4::read::CallResult;
    use std::{sync::Arc, time::Instant};

    let (url, _task) = trickling(SLOW_HEAD);
    let recorder = Arc::new(Recorder::default());
    let client = ExchangeClient::with_endpoint(Chain::Testnet, url)
        .unwrap()
        .with_timeout(Duration::from_millis(300))
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let started = Instant::now();
    assert!(matches!(
        client.submit(&register(), Context::new(8), signer_of(&key), |d| Ok(sign(
            &key, d
        ))),
        Err(ExchangeError::Unconfirmed { nonce: 8, .. })
    ));
    assert!(
        started.elapsed() < Duration::from_millis(1200),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![(KIND.to_owned(), CallResult::Timeout)]
    );
}

#[test]
fn a_blocking_stall_before_headers_is_reported_as_timeout() {
    use outcome_hip4::read::CallResult;
    use std::sync::Arc;

    let (url, task) = stalling("");
    let recorder = Arc::new(Recorder::default());
    let client = ExchangeClient::with_endpoint(Chain::Testnet, url)
        .unwrap()
        .with_timeout(Duration::from_millis(300))
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    assert!(matches!(
        client.submit(&register(), Context::new(9), signer_of(&key), |d| Ok(sign(
            &key, d
        ))),
        Err(ExchangeError::Unconfirmed { nonce: 9, .. })
    ));
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![(KIND.to_owned(), CallResult::Timeout)]
    );
    task.join().unwrap();
}

#[test]
fn failures_before_sending_are_not_reported_as_calls() {
    use std::sync::Arc;

    let recorder = Arc::new(Recorder::default());
    // Nothing listens here: any send would fail and be reported.
    let client = ExchangeClient::with_endpoint(Chain::Testnet, "http://127.0.0.1:9/exchange")
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer = signer_of(&key);
    assert!(matches!(
        client.submit(&register(), Context::new(1), signer, |_| Err(
            "cancelled".into()
        )),
        Err(ExchangeError::Signer(_))
    ));
    let other_nonce = sign(
        &key,
        outcome_hip::signing::l1_action_digest(&register(), Context::new(2), Chain::Testnet)
            .unwrap(),
    );
    assert!(matches!(
        client.submit_signed(&register(), Context::new(1), signer, other_nonce),
        Err(ExchangeError::Signing(_))
    ));
    assert!(recorder.0.lock().unwrap().is_empty());
}

#[test]
fn order_rejections_and_odd_cancel_statuses_are_labelled() {
    use alloy_primitives::B128;
    use outcome_hip4::{
        read::{CallResult, Side},
        trading::{Direction, LimitOrder, OrderId},
    };
    use std::sync::Arc;

    let (url, task) = server(vec![
        json!({"status":"ok","response":{"type":"order","data":{"statuses":[{"error":"price too far"}]}}}),
        json!({"status":"ok","response":{"type":"cancel","data":{"statuses":["already canceled"]}}}),
    ]);
    let recorder = Arc::new(Recorder::default());
    let client = ExchangeClient::with_endpoint(Chain::Testnet, url)
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer = signer_of(&key);
    let id = OrderId::new(1, Side::First, B128::repeat_byte(6)).unwrap();
    let order = LimitOrder::new(id, Direction::Buy, "0.5", 1.try_into().unwrap()).unwrap();
    assert!(matches!(
        client.place_limit(&order, Context::new(1), signer, |d| Ok(sign(&key, d))),
        Err(ExchangeError::Rejected(reason)) if reason == "price too far"
    ));
    assert!(matches!(
        client.cancel_order(id, Context::new(2), signer, |d| Ok(sign(&key, d))),
        Err(ExchangeError::Unconfirmed { nonce: 2, .. })
    ));
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![
            ("order".to_owned(), CallResult::Rejected),
            ("cancelByCloid".to_owned(), CallResult::Failed),
        ]
    );
    task.join().unwrap();
}

#[cfg(feature = "async")]
#[tokio::test]
async fn an_async_stall_mid_body_is_reported_as_timeout() {
    use outcome_hip4::{AsyncExchangeClient, read::CallResult};
    use std::sync::Arc;

    let (url, _task) = trickling(SLOW_HEAD);
    let recorder = Arc::new(Recorder::default());
    let client = AsyncExchangeClient::with_endpoint(Chain::Testnet, url)
        .unwrap()
        .with_timeout(Duration::from_millis(300))
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    assert!(matches!(
        client
            .submit(
                &register(),
                Context::new(10),
                signer_of(&key),
                async |d| Ok(sign(&key, d))
            )
            .await,
        Err(ExchangeError::Unconfirmed { nonce: 10, .. })
    ));
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![(KIND.to_owned(), CallResult::Timeout)]
    );
}

struct Panicking;

impl outcome_hip4::read::Observer for Panicking {
    fn on_call(&self, _: &outcome_hip4::read::Call<'_>) {
        panic!("metrics bug");
    }
}

#[test]
fn a_panicking_observer_cannot_lose_a_signed_result() {
    use std::sync::Arc;

    let (url, task) = server(vec![
        json!({"status":"ok","response":{"type":"outcomeDeploy","data":{"outcome":77}}}),
    ]);
    let client = ExchangeClient::with_endpoint(Chain::Testnet, url)
        .unwrap()
        .with_observer(Arc::new(Panicking));
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let response = client
        .submit(&register(), Context::new(1), signer_of(&key), |d| {
            Ok(sign(&key, d))
        })
        .unwrap();
    assert_eq!(
        outcome_hip4::deploy_acceptance(&register(), &response),
        Some(outcome_hip4::DeployAcceptance::Assigned(77))
    );
    task.join().unwrap();
}

#[test]
fn a_reply_cut_off_mid_body_is_unconfirmed_and_failed() {
    use outcome_hip4::read::CallResult;
    use std::sync::Arc;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        read_request(&socket);
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n{\"status\":")
            .unwrap();
    });
    let recorder = Arc::new(Recorder::default());
    let client = ExchangeClient::with_endpoint(Chain::Testnet, url)
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    assert!(matches!(
        client.submit(&register(), Context::new(11), signer_of(&key), |d| Ok(
            sign(&key, d)
        )),
        Err(ExchangeError::Unconfirmed { nonce: 11, .. })
    ));
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![(KIND.to_owned(), CallResult::Failed)]
    );
    task.join().unwrap();
}

#[test]
fn settle_and_activation_carry_their_own_labels() {
    use outcome_hip4::deployer::DeployerActivation;
    use outcome_hip4::read::CallResult;
    use std::sync::Arc;

    let ack = json!({"status":"ok","response":{"type":"default"}});
    let (url, task) = server(vec![ack.clone(), ack]);
    let recorder = Arc::new(Recorder::default());
    let client = ExchangeClient::with_endpoint(Chain::Testnet, url)
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer = signer_of(&key);
    let settle = OutcomeDeploy::settle_outcome(
        Venue::new("abc").unwrap(),
        &SettleableOutcome {
            outcome: 41,
            name: "template:example".into(),
            description: String::new(),
            side_names: vec!["Yes".into(), "No".into()],
        },
        settle_fraction("1").unwrap(),
    )
    .unwrap();
    client
        .submit(&settle, Context::new(1), signer, |d| Ok(sign(&key, d)))
        .unwrap();
    client
        .submit_activation(
            &DeployerActivation::Activate(Venue::new("abc").unwrap()),
            Context::new(2),
            signer,
            |d| Ok(sign(&key, d)),
        )
        .unwrap();
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![
            ("settleOutcome".to_owned(), CallResult::Success),
            ("activateOutcomeDeployer".to_owned(), CallResult::Success),
        ]
    );
    task.join().unwrap();
}

/// Accepts one request, reads it fully, and answers with `status_line` and `body`.
fn answering(status_line: &'static str, body: Value) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        read_request(&socket);
        let body = body.to_string();
        write!(
            socket,
            "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    (url, task)
}

#[test]
fn an_err_body_on_a_gateway_error_is_unconfirmed_end_to_end() {
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    for (status, nonce) in [("502 Bad Gateway", 20), ("429 Too Many Requests", 21)] {
        let (url, task) = answering(status, json!({"status":"err","response":"upstream"}));
        let client = ExchangeClient::with_endpoint(Chain::Testnet, url).unwrap();
        assert!(matches!(
            client.submit(&register(), Context::new(nonce), signer_of(&key), |d| Ok(sign(&key, d))),
            Err(ExchangeError::Unconfirmed { nonce: n, .. }) if n == nonce
        ));
        task.join().unwrap();
    }
    let (url, task) = answering(
        "400 Bad Request",
        json!({"status":"err","response":"bad venue"}),
    );
    let client = ExchangeClient::with_endpoint(Chain::Testnet, url).unwrap();
    assert!(matches!(
        client.submit(&register(), Context::new(22), signer_of(&key), |d| Ok(sign(&key, d))),
        Err(ExchangeError::Rejected(reason)) if reason == "bad venue"
    ));
    task.join().unwrap();
}

#[test]
fn deploy_acceptance_is_only_for_registrations() {
    let settle = OutcomeDeploy::settle_outcome(
        Venue::new("abc").unwrap(),
        &SettleableOutcome {
            outcome: 41,
            name: "n".into(),
            description: String::new(),
            side_names: vec!["Yes".into(), "No".into()],
        },
        settle_fraction("1").unwrap(),
    )
    .unwrap();
    let typed = json!({"type":"outcomeDeploy","data":{"outcome":41}});
    assert_eq!(outcome_hip4::deploy_acceptance(&settle, &typed), None);
    assert_eq!(
        outcome_hip4::deploy_acceptance(&register(), &typed),
        Some(outcome_hip4::DeployAcceptance::Assigned(41))
    );
}

#[test]
fn exchange_clients_clone_cheaply() {
    let client = ExchangeClient::new(Chain::Testnet).unwrap();
    let _copy = client.clone();
}

#[cfg(feature = "async")]
#[tokio::test]
async fn an_async_err_body_on_a_gateway_error_is_unconfirmed_end_to_end() {
    use outcome_hip4::AsyncExchangeClient;

    let (url, task) = answering(
        "503 Service Unavailable",
        json!({"status":"err","response":"x"}),
    );
    let client = AsyncExchangeClient::with_endpoint(Chain::Testnet, url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    assert!(matches!(
        client
            .submit(
                &register(),
                Context::new(23),
                signer_of(&key),
                async |d| Ok(sign(&key, d))
            )
            .await,
        Err(ExchangeError::Unconfirmed { nonce: 23, .. })
    ));
    task.join().unwrap();
}

#[cfg(feature = "async")]
#[tokio::test]
async fn an_async_mismatched_presignature_sends_and_reports_nothing() {
    use outcome_hip4::AsyncExchangeClient;
    use std::sync::Arc;

    let recorder = Arc::new(Recorder::default());
    let client = AsyncExchangeClient::with_endpoint(Chain::Testnet, "http://127.0.0.1:9/exchange")
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer = signer_of(&key);
    let other_nonce = sign(
        &key,
        outcome_hip::signing::l1_action_digest(&register(), Context::new(2), Chain::Testnet)
            .unwrap(),
    );
    assert!(matches!(
        client
            .submit_signed(&register(), Context::new(1), signer, other_nonce.clone())
            .await,
        Err(ExchangeError::Signing(_))
    ));
    assert!(matches!(
        client
            .submit_signed(&register(), Context::new(2), Address::ZERO, other_nonce)
            .await,
        Err(ExchangeError::Signing(_))
    ));
    assert!(recorder.0.lock().unwrap().is_empty());
}

#[test]
fn a_refused_connection_is_not_sent_and_reported_as_failed() {
    use outcome_hip4::read::CallResult;
    use std::sync::Arc;

    // Bind then drop, so the port is closed and the connection is refused.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let recorder = Arc::new(Recorder::default());
    let client = ExchangeClient::with_endpoint(Chain::Testnet, format!("http://127.0.0.1:{port}"))
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    assert!(matches!(
        client.submit(&register(), Context::new(30), signer_of(&key), |d| Ok(
            sign(&key, d)
        )),
        Err(ExchangeError::NotSent { nonce: 30, .. })
    ));
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![(KIND.to_owned(), CallResult::Failed)]
    );
}

#[test]
fn a_blocking_reply_over_one_mib_is_unconfirmed_and_failed() {
    use outcome_hip4::read::CallResult;
    use std::sync::Arc;

    let (url, _task) = server(vec![
        json!({"status":"ok","response":{"type":"default","pad":"x".repeat(1 << 20)}}),
    ]);
    let recorder = Arc::new(Recorder::default());
    let client = ExchangeClient::with_endpoint(Chain::Testnet, url)
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    assert!(matches!(
        client.submit(&register(), Context::new(31), signer_of(&key), |d| Ok(
            sign(&key, d)
        )),
        Err(ExchangeError::Unconfirmed { nonce: 31, .. })
    ));
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![(KIND.to_owned(), CallResult::Failed)]
    );
}

#[test]
fn may_send_joins_published_grants_to_operations() {
    use outcome_hip4::DeployerEntry;

    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let agent = signer_of(&key);
    let entry = DeployerEntry {
        deployer: "0xabc".into(),
        venue: "abc".into(),
        sub_deployers: Some(vec![(
            "registerStandaloneOutcomeFromTemplate".into(),
            vec![format!("{agent:#x}").to_uppercase().replace("0X", "0x")],
        )]),
    };
    assert!(outcome_hip4::may_send(&entry, agent, &register()));
    assert!(!outcome_hip4::may_send(&entry, Address::ZERO, &register()));
    let grants = OutcomeDeploy::set_sub_deployers(
        Venue::new("abc").unwrap(),
        vec![outcome_hip4::deployer::SubDeployerEntry::grant(
            outcome_hip4::deployer::SubDeployerVariant::SettleOutcome,
            agent,
        )],
    )
    .unwrap();
    assert!(!outcome_hip4::may_send(&entry, agent, &grants));
    let deployer = Address::repeat_byte(0xde);
    let owned = DeployerEntry {
        deployer: format!("{deployer:#x}"),
        ..entry.clone()
    };
    assert!(
        outcome_hip4::may_send(&owned, deployer, &grants),
        "the deployer may send anything, setSubDeployers included"
    );
    let elsewhere = DeployerEntry {
        venue: "xyz".into(),
        ..owned
    };
    assert!(
        !outcome_hip4::may_send(&elsewhere, deployer, &register()),
        "an entry for another venue grants nothing"
    );
}

#[cfg(feature = "async")]
#[tokio::test]
async fn async_futures_are_send_and_a_failing_signer_sends_nothing() {
    use outcome_hip4::{AsyncExchangeClient, read::AsyncInfoClient};
    use std::sync::Arc;

    fn assert_send<T: Send>(_: &T) {}

    let recorder = Arc::new(Recorder::default());
    let client = AsyncExchangeClient::with_endpoint(Chain::Testnet, "http://127.0.0.1:9/exchange")
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let action = register();
    let custody = async |digest: B256| -> Result<Signature, outcome_hip4::SignerError> {
        tokio::task::yield_now().await;
        Ok(sign(&key, digest))
    };
    let future = client.submit(&action, Context::new(1), signer_of(&key), custody);
    assert_send(&future);
    drop(future);
    let info = AsyncInfoClient::new("http://127.0.0.1:9/info").unwrap();
    let read = info.outcome_meta();
    assert_send(&read);
    drop(read);

    let declined = client
        .submit(&action, Context::new(2), signer_of(&key), async |_| {
            Err("custody declined".into())
        })
        .await;
    assert!(matches!(declined, Err(ExchangeError::Signer(_))));
    assert!(recorder.0.lock().unwrap().is_empty());
}

#[cfg(feature = "async")]
#[tokio::test]
async fn an_async_reply_cut_off_mid_body_is_failed_and_panics_are_contained() {
    use outcome_hip4::{AsyncExchangeClient, read::CallResult};
    use std::sync::Arc;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        read_request(&socket);
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n{\"status\":")
            .unwrap();
    });
    let recorder = Arc::new(Recorder::default());
    let client = AsyncExchangeClient::with_endpoint(Chain::Testnet, url)
        .unwrap()
        .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    assert!(matches!(
        client
            .submit(
                &register(),
                Context::new(32),
                signer_of(&key),
                async |d| Ok(sign(&key, d))
            )
            .await,
        Err(ExchangeError::Unconfirmed { nonce: 32, .. })
    ));
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![(KIND.to_owned(), CallResult::Failed)]
    );
    task.join().unwrap();

    let (url, task) = server(vec![json!({"status":"ok","response":{"type":"default"}})]);
    let client = AsyncExchangeClient::with_endpoint(Chain::Testnet, url)
        .unwrap()
        .with_observer(Arc::new(Panicking));
    assert!(
        client
            .submit(
                &register(),
                Context::new(33),
                signer_of(&key),
                async |d| Ok(sign(&key, d))
            )
            .await
            .is_ok()
    );
    task.join().unwrap();
}

#[test]
fn an_unbuildable_request_is_not_sent() {
    let client = ExchangeClient::with_endpoint(Chain::Testnet, "not a url").unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    assert!(matches!(
        client.submit(&register(), Context::new(40), signer_of(&key), |d| Ok(
            sign(&key, d)
        )),
        Err(ExchangeError::NotSent { nonce: 40, .. })
    ));
}

/// Answers the first request on a kept-alive connection, then reads the second and closes
/// without replying: the second request was written, so it must not be `NotSent`.
#[test]
fn a_request_lost_on_a_reused_connection_is_unconfirmed() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(socket.try_clone().unwrap());
        let mut writer = socket;
        for round in 0..2 {
            let mut line = String::new();
            let mut len = 0;
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                    len = value.trim().parse().unwrap();
                }
            }
            reader.read_exact(&mut vec![0; len]).unwrap();
            if round == 0 {
                let body = r#"{"status":"ok","response":{"type":"default"}}"#;
                write!(
                    writer,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        }
    });
    let client = ExchangeClient::with_endpoint(Chain::Testnet, url).unwrap();
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    let signer = signer_of(&key);
    client
        .submit(&register(), Context::new(41), signer, |d| Ok(sign(&key, d)))
        .unwrap();
    assert!(matches!(
        client.submit(&register(), Context::new(42), signer, |d| Ok(sign(&key, d))),
        Err(ExchangeError::Unconfirmed { nonce: 42, .. })
    ));
    task.join().unwrap();
}

#[test]
fn deploy_acceptance_ignores_grants_and_question_settlement() {
    let grants = OutcomeDeploy::set_sub_deployers(
        Venue::new("abc").unwrap(),
        vec![outcome_hip4::deployer::SubDeployerEntry::grant(
            outcome_hip4::deployer::SubDeployerVariant::SettleOutcome,
            Address::ZERO,
        )],
    )
    .unwrap();
    let settle_question = outcome_hip4::deployer::settle_question(
        Venue::new("abc").unwrap(),
        &outcome_hip4::deployer::QuestionToSettle {
            question: 1,
            name: "q".into(),
            description: String::new(),
            named_outcomes: vec![2],
            settled_named_outcomes: vec![],
        },
        &[SettleableOutcome {
            outcome: 2,
            name: "o".into(),
            description: String::new(),
            side_names: vec!["Yes".into(), "No".into()],
        }],
        2,
    )
    .unwrap();
    let typed = json!({"type":"outcomeDeploy","data":{"outcome":9}});
    assert_eq!(outcome_hip4::deploy_acceptance(&grants, &typed), None);
    assert_eq!(
        outcome_hip4::deploy_acceptance(&settle_question, &typed),
        None
    );
}

#[cfg(feature = "async")]
#[tokio::test]
async fn an_async_refused_connection_is_not_sent() {
    use outcome_hip4::{AsyncExchangeClient, read::CallResult};
    use std::sync::Arc;

    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let recorder = Arc::new(Recorder::default());
    let client =
        AsyncExchangeClient::with_endpoint(Chain::Testnet, format!("http://127.0.0.1:{port}"))
            .unwrap()
            .with_observer(recorder.clone());
    let key = SigningKey::from_slice(&[1; 32]).unwrap();
    assert!(matches!(
        client
            .submit(
                &register(),
                Context::new(43),
                signer_of(&key),
                async |d| Ok(sign(&key, d))
            )
            .await,
        Err(ExchangeError::NotSent { nonce: 43, .. })
    ));
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![(KIND.to_owned(), CallResult::Failed)]
    );
}
