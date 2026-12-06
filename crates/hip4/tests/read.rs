//! Public HTTP wire contracts against a local, deterministic response server.
#![cfg(feature = "http")]

use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

use outcome_hip4::read::InfoClient;
#[cfg(feature = "rewards")]
use outcome_hip4::rewards::RewardsClient;
use serde_json::{Value, json};

fn read_request(stream: &mut std::net::TcpStream) -> String {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut raw = Vec::new();
    let mut byte = [0];
    while !raw.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        raw.push(byte[0]);
    }
    let headers = String::from_utf8(raw).unwrap();
    let length = headers
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length: ")
                .map(|value| value.parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    let mut data = vec![0; length];
    stream.read_exact(&mut data).unwrap();
    format!("{headers}{}", String::from_utf8(data).unwrap())
}

fn response(body: &'static str, status: u16) -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let request = read_request(&mut stream);
        write!(
            stream,
            "HTTP/1.1 {status} Response\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        request
    });
    (url, task)
}

fn body(request: &str) -> Value {
    serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[test]
fn discovery_posts_only_info_and_requires_metadata_arrays() {
    let (url, task) = response(r#"{"outcomes":[],"questions":[],"feeScale":"1.0"}"#, 200);
    let meta = InfoClient::new(format!("{url}/info"))
        .unwrap()
        .outcome_meta()
        .unwrap();
    assert_eq!(meta.fee_scale.as_deref(), Some("1.0"));
    let request = task.join().unwrap();
    assert!(request.starts_with("POST /info "));
    assert_eq!(body(&request), json!({"type":"outcomeMeta"}));

    let (url, task) = response("{}", 200);
    assert!(InfoClient::new(url).unwrap().outcome_meta().is_err());
    task.join().unwrap();
}

#[test]
fn templates_and_token_metadata_use_their_exact_read_variants() {
    let (url, task) = response("[]", 200);
    assert!(
        InfoClient::new(url)
            .unwrap()
            .templates()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        body(&task.join().unwrap()),
        json!({"type":"outcomeTemplates"})
    );

    let (url, task) = response(
        r#"{"tokens":[{"index":37,"name":"USDH","tokenId":"0xab"},{"index":7,"name":"USDC","tokenId":"0xcd"}]}"#,
        200,
    );
    let meta = InfoClient::new(url).unwrap().spot_meta().unwrap();
    assert_eq!(meta.tokens[1].index, 7);
    assert_eq!(meta.tokens[1].name, "USDC");
    assert_eq!(body(&task.join().unwrap()), json!({"type":"spotMeta"}));

    let (url, task) = response("{}", 200);
    assert!(InfoClient::new(url).unwrap().spot_meta().is_err());
    task.join().unwrap();
}

#[test]
fn settlement_preserves_exact_fraction_parent_and_identity() {
    let settled = r#"{"spec":{"outcome":7,"name":"event","description":"rule","sideSpecs":[{"name":"Yes"},{"name":"No"}],"quoteToken":"USDC"},"settleFraction":"0.123456789012345678","details":"oracle:123.4","question":{"question":{"settled":571},"name":"Recurring","description":"class:priceBucket|underlying:BTC"}}"#;
    let (url, task) = response(settled, 200);
    let result = InfoClient::new(url)
        .unwrap()
        .settled_outcome(7)
        .unwrap()
        .unwrap();
    assert_eq!(result.settle_fraction, "0.123456789012345678");
    assert_eq!(
        result.question.unwrap().description,
        "class:priceBucket|underlying:BTC"
    );
    assert_eq!(
        body(&task.join().unwrap()),
        json!({"type":"settledOutcome","outcome":7})
    );

    let (url, task) = response(settled, 200);
    assert!(InfoClient::new(url).unwrap().settled_outcome(8).is_err());
    task.join().unwrap();

    let (url, task) = response("null", 200);
    assert!(
        InfoClient::new(url)
            .unwrap()
            .settled_outcome(7)
            .unwrap()
            .is_none()
    );
    task.join().unwrap();
}

#[test]
fn settlement_without_details_reads_as_empty() {
    let settled = r#"{"spec":{"outcome":7,"name":"event","description":"rule","sideSpecs":[{"name":"Yes"},{"name":"No"}],"quoteToken":"USDC"},"settleFraction":"1.0"}"#;
    let (url, task) = response(settled, 200);
    let result = InfoClient::new(url)
        .unwrap()
        .settled_outcome(7)
        .unwrap()
        .unwrap();
    assert_eq!(result.details, "");
    assert_eq!(result.settle_fraction, "1.0");
    task.join().unwrap();
}

#[test]
fn books_distinguish_null_shape_identity_and_http_errors() {
    for response_body in ["null", r##"{"coin":"#10","time":1,"levels":[[],[]]}"##] {
        let (url, task) = response(response_body, 200);
        let result = InfoClient::new(url).unwrap().book("#10").unwrap();
        assert_eq!(result.is_none(), response_body == "null");
        assert_eq!(
            body(&task.join().unwrap()),
            json!({"type":"l2Book","coin":"#10"})
        );
    }
    for (response_body, status) in [
        (r##"{"coin":"#20","time":1,"levels":[[],[]]}"##, 200),
        (r##"{"coin":"#10","time":1,"levels":[[]]}"##, 200),
        ("not json", 200),
        ("{}", 429),
    ] {
        let (url, task) = response(response_body, status);
        assert!(InfoClient::new(url).unwrap().book("#10").is_err());
        task.join().unwrap();
    }
}

#[test]
fn recent_trade_history_preserves_strings_and_rejects_wrong_coin() {
    let trades = r##"[{"coin":"#10","side":"B","px":"0.123456789012345678","sz":"987654321.000000001","time":10,"tid":9}]"##;
    let (url, task) = response(trades, 200);
    let result = InfoClient::new(url).unwrap().trades("#10").unwrap();
    assert_eq!(result[0].px, "0.123456789012345678");
    assert_eq!(result[0].sz, "987654321.000000001");
    assert_eq!(
        body(&task.join().unwrap()),
        json!({"type":"recentTrades","coin":"#10"})
    );

    let wrong = r##"[{"coin":"#11","side":"A","px":"0.5","sz":"1","time":10,"tid":9}]"##;
    let (url, task) = response(wrong, 200);
    assert!(InfoClient::new(url).unwrap().trades("#10").is_err());
    task.join().unwrap();
}

#[test]
#[cfg(feature = "rewards")]
fn rewards_are_public_gets_and_preserve_unknown_or_null_values() {
    assert!(serde_json::from_str::<outcome_hip4::rewards::RewardPeriods>("{}").is_err());
    let totals = r#"{"paid_usdc":"1.000000000000000001","pending_usdc":"2.0","awarded_usdc":"3.0","reward_periods":4,"last_paid_at":null}"#;
    let (url, task) = response(totals, 200);
    let result = RewardsClient::new(&url).unwrap().totals().unwrap();
    assert_eq!(result.paid_usdc, "1.000000000000000001");
    assert!(task.join().unwrap().starts_with("GET /v1/rewards "));

    let periods = r#"{"page":{"limit":500,"offset":0,"returned":1,"total":2,"has_more":true},"periods":[{"market_id":"Q10","market_name":"example","epoch_end_date":null,"period_type":"new-type","finalized_at":"2026-11-01T00:00:00Z","awarded_usdc":null,"paid_usdc":"0.000000","state":"new-state"}]}"#;
    let (url, task) = response(periods, 200);
    let result = RewardsClient::new(url).unwrap().periods().unwrap();
    assert_eq!(result.periods[0].state, "new-state");
    assert!(result.periods[0].awarded_usdc.is_none());
    assert_eq!(result.page.unwrap().total, 2);
    assert!(
        task.join()
            .unwrap()
            .starts_with("GET /v1/rewards/periods?limit=500 ")
    );
}

#[test]
fn info_response_body_has_a_hard_budget() {
    let (url, task) = response("null", 200);
    assert!(
        InfoClient::new(url)
            .unwrap()
            .with_response_limit(3)
            .settled_outcome(7)
            .is_err()
    );
    task.join().unwrap();
}

#[test]
#[cfg(feature = "rewards")]
fn rewards_response_body_has_a_hard_budget() {
    let (url, task) = response("{}", 200);
    assert!(
        RewardsClient::new(url)
            .unwrap()
            .with_response_limit(1)
            .totals()
            .is_err()
    );
    task.join().unwrap();
}

#[test]
fn account_reads_keep_only_outcome_sides_and_exact_wire_values() {
    use alloy_primitives::Address;
    let user = Address::repeat_byte(0xab);
    let account = format!("{user:#x}");
    let (url, task) = response(
        r#"{"balances":[{"coin":"USDC","total":"10","hold":"0","entryNtl":"0"},{"coin":"+71","total":"17.0001","hold":"2","entryNtl":"8.15"}]}"#,
        200,
    );
    let balances = InfoClient::new(url)
        .unwrap()
        .outcome_balances(user)
        .unwrap();
    assert_eq!(balances.len(), 1);
    assert_eq!(balances[0].total, "17.0001");
    assert_eq!(
        body(&task.join().unwrap()),
        json!({"type":"spotClearinghouseState","user":account})
    );
    let (url, task) = response(
        r##"[{"coin":"#71","side":"B","limitPx":"0.51","sz":"17","origSz":"20","oid":42,"timestamp":1,"cloid":null},{"coin":"@71","side":"B","limitPx":"1","sz":"1","origSz":"1","oid":43,"timestamp":1}]"##,
        200,
    );
    let orders = InfoClient::new(url)
        .unwrap()
        .outcome_open_orders(user)
        .unwrap();
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].oid, 42);
    assert_eq!(
        body(&task.join().unwrap()),
        json!({"type":"frontendOpenOrders","user":account,"dex":"ALL_DEXS"})
    );
    let (url, task) = response(
        r##"[{"coin":"#71","side":"B","px":"0.5","sz":"3","time":2,"oid":42,"tid":9,"fee":"0.01","feeToken":"USDC"},{"coin":"BTC","side":"A","px":"1","sz":"1","time":2,"oid":43,"tid":8,"fee":"0","feeToken":"USDC"}]"##,
        200,
    );
    let fills = InfoClient::new(url)
        .unwrap()
        .recent_outcome_fills(user)
        .unwrap();
    assert_eq!(fills.len(), 1);
    assert_eq!(fills[0].sz, "3");
    assert_eq!(
        body(&task.join().unwrap()),
        json!({"type":"userFills","user":account,"aggregateByTime":false})
    );
}

#[test]
fn market_snapshots_match_pinned_sdk_and_preserve_unquoted_sides() {
    use outcome_hip4::read::{MarketPrice, Side};
    let f: Value = serde_json::from_str(include_str!("parity/market-data.json")).unwrap();
    let mids = serde_json::from_value(f["mids"].clone()).unwrap();
    for (i, id) in [7, 8, 9].into_iter().enumerate() {
        let p = MarketPrice::from_mids(id, &mids);
        assert_eq!(
            json!([p.display_price(Side::First), p.display_price(Side::Second)]),
            f["prices"][i]
        );
    }
    let (url, peer) = response(r##"{"#80":"0"}"##, 200);
    let p = InfoClient::new(url).unwrap().market_price(8).unwrap();
    assert_eq!(p.midpoints, [Some("0".to_owned()), None]);
    assert_eq!(body(&peer.join().unwrap()), json!({"type":"allMids"}));
    let raw = r##"[{"t":3600000,"T":7199999,"s":"#70","i":"1h","o":"0.50","c":"0.51","h":"0.53","l":"0.48","v":"12.5","n":3}]"##;
    let (url, peer) = response(raw, 200);
    let candles = InfoClient::new(url)
        .unwrap()
        .candles(7, Side::First, "1h", 0, 7_200_000)
        .unwrap();
    assert_eq!(serde_json::to_value(&candles).unwrap(), f["candles"]);
    let req = body(&peer.join().unwrap());
    assert_eq!(req["type"], "candleSnapshot");
    let r = &req["req"];
    assert_eq!(
        json!([r["coin"], r["interval"], r["startTime"], r["endTime"]]),
        f["request"]
    );
    let (url, peer) = response(raw, 200);
    assert!(
        InfoClient::new(url)
            .unwrap()
            .candles(7, Side::Second, "1h", 0, 7_200_000)
            .is_err()
    );
    peer.join().unwrap();
    let (url, peer) = response("[]", 200);
    assert!(
        InfoClient::new(url)
            .unwrap()
            .candles(7, Side::Second, "1h", 0, 7_200_000)
            .unwrap()
            .is_empty()
    );
    assert_eq!(body(&peer.join().unwrap())["req"]["coin"], "#71");
}

#[test]
fn spot_contexts_use_exchange_index_and_preserve_missing_midpoint() {
    let spot = r##"[{},[{"coin":"#70","markPx":"0.5","midPx":null,"prevDayPx":"0.5","dayNtlVlm":"1","dayBaseVlm":"2","circulatingSupply":"3","totalSupply":"4"}]]"##;
    let (url, peer) = response(spot, 200);
    let ctx = InfoClient::new(url)
        .unwrap()
        .spot_asset_context(0)
        .unwrap()
        .unwrap();
    assert_eq!((ctx.coin.as_str(), ctx.mid_px), ("#70", None));
    assert_eq!(
        body(&peer.join().unwrap()),
        json!({"type":"spotMetaAndAssetCtxs"})
    );
    let (url, peer) = response(spot, 200);
    assert!(
        InfoClient::new(url)
            .unwrap()
            .spot_asset_context(1)
            .unwrap()
            .is_none()
    );
    peer.join().unwrap();
}

#[derive(Default)]
struct Recorder(std::sync::Mutex<Vec<(String, outcome_hip4::read::CallResult)>>);

impl outcome_hip4::read::Observer for Recorder {
    fn on_call(&self, call: &outcome_hip4::read::Call<'_>) {
        self.0
            .lock()
            .unwrap()
            .push((call.kind.to_owned(), call.result));
    }
}

#[test]
fn deployer_reads_send_their_exact_variants_and_report_each_call() {
    use outcome_hip4::read::CallResult;
    use std::sync::Arc;

    let recorder = Arc::new(Recorder::default());
    let (url, task) = response(
        r#"{"nDailyOutcomesRemaining":791,"nActiveOutcomesRemaining":5}"#,
        200,
    );
    let limits = InfoClient::new(url)
        .unwrap()
        .with_observer(recorder.clone())
        .deployer_limits("out")
        .unwrap()
        .unwrap();
    assert_eq!(limits.n_daily_outcomes_remaining, 791);
    assert_eq!(
        body(&task.join().unwrap()),
        json!({"type":"outcomeDeployerLimits","venue":"out"})
    );

    let (url, task) = response(r#"{"specialStatuses":null,"time":1796297712965}"#, 200);
    let status = InfoClient::new(url)
        .unwrap()
        .with_observer(recorder.clone())
        .exchange_status()
        .unwrap();
    assert_eq!(status.time, 1_796_297_712_965);
    task.join().unwrap();

    let (url, task) = response("oops", 503);
    assert!(
        InfoClient::new(url)
            .unwrap()
            .with_observer(recorder.clone())
            .all_mids()
            .is_err()
    );
    task.join().unwrap();

    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![
            ("outcomeDeployerLimits".to_owned(), CallResult::Success),
            ("exchangeStatus".to_owned(), CallResult::Success),
            ("allMids".to_owned(), CallResult::Failed),
        ]
    );
}

#[cfg(feature = "async")]
#[tokio::test]
async fn async_client_shares_the_blocking_wire_contract() {
    use outcome_hip4::read::AsyncInfoClient;

    let (url, task) = response(r#"{"outcomes":[],"questions":[],"feeScale":"1.0"}"#, 200);
    let meta = AsyncInfoClient::new(format!("{url}/info"))
        .unwrap()
        .outcome_meta()
        .await
        .unwrap();
    assert_eq!(meta.fee_scale.as_deref(), Some("1.0"));
    let request = task.join().unwrap();
    assert!(request.starts_with("POST /info "));
    assert_eq!(body(&request), json!({"type":"outcomeMeta"}));

    let (url, task) = response(
        r#"{"cumVlm":"0.0","nRequestsUsed":91,"nRequestsCap":10000,"nRequestsSurplus":0}"#,
        200,
    );
    let budget = AsyncInfoClient::new(url)
        .unwrap()
        .user_rate_limit(alloy_primitives::Address::repeat_byte(0xab))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(budget.n_requests_cap, 10_000);
    assert_eq!(
        body(&task.join().unwrap()),
        json!({"type":"userRateLimit","user":format!("0x{}", "ab".repeat(20))})
    );

    let (url, task) = response(r#"{"BTC":"97000.123456789012345678901234567890"}"#, 200);
    assert!(
        AsyncInfoClient::new(url)
            .unwrap()
            .with_response_limit(16)
            .all_mids()
            .await
            .is_err()
    );
    task.join().unwrap();
}

/// Accepts one request, then sends `head` (headers and part of a body, or nothing) and stalls.
fn stalling(head: &'static str) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        read_request(&mut stream);
        stream.write_all(head.as_bytes()).unwrap();
        stream.flush().unwrap();
        thread::sleep(Duration::from_secs(2));
    });
    (url, task)
}

#[test]
fn a_blocking_body_timeout_keeps_its_cause_and_reports_timeout() {
    use outcome_hip4::read::{CallResult, Error};
    use std::sync::Arc;

    let recorder = Arc::new(Recorder::default());
    let (url, task) = stalling(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 1000\r\n\r\n{\"BTC\":",
    );
    let result = InfoClient::new(url)
        .unwrap()
        .with_timeout(Duration::from_millis(300))
        .unwrap()
        .with_observer(recorder.clone())
        .all_mids();
    assert!(matches!(result, Err(Error::Timeout)), "{result:?}");
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![("allMids".to_owned(), CallResult::Timeout)]
    );
    task.join().unwrap();
}

#[test]
fn account_reads_report_to_the_observer() {
    use outcome_hip4::read::CallResult;
    use std::sync::Arc;

    let recorder = Arc::new(Recorder::default());
    let (url, task) = response(
        r##"{"balances":[{"coin":"#70","total":"3","hold":"0","entryNtl":"1.5"},{"coin":"USDC","total":"9","hold":"0","entryNtl":"0"}]}"##,
        200,
    );
    let balances = InfoClient::new(url)
        .unwrap()
        .with_observer(recorder.clone())
        .outcome_balances(alloy_primitives::Address::ZERO)
        .unwrap();
    assert_eq!(balances.len(), 1);
    task.join().unwrap();

    let (url, task) = response("[1]", 200);
    assert!(
        InfoClient::new(url)
            .unwrap()
            .with_observer(recorder.clone())
            .recent_outcome_fills(alloy_primitives::Address::ZERO)
            .is_err()
    );
    task.join().unwrap();
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![
            ("spotClearinghouseState".to_owned(), CallResult::Success),
            ("userFills".to_owned(), CallResult::Failed),
        ]
    );
}

#[cfg(feature = "async")]
#[tokio::test]
async fn an_async_stall_before_headers_reports_timeout() {
    use outcome_hip4::read::{AsyncInfoClient, CallResult};
    use std::sync::Arc;

    let recorder = Arc::new(Recorder::default());
    let (url, task) = stalling("");
    let result = AsyncInfoClient::new(url)
        .unwrap()
        .with_timeout(Duration::from_millis(300))
        .unwrap()
        .with_observer(recorder.clone())
        .exchange_status()
        .await;
    assert!(
        matches!(result, Err(outcome_hip4::read::Error::Timeout)),
        "{result:?}"
    );
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![("exchangeStatus".to_owned(), CallResult::Timeout)]
    );
    task.join().unwrap();
}

#[test]
fn a_trickling_blocking_read_stops_near_the_timeout() {
    use outcome_hip4::read::{CallResult, Error};
    use std::{sync::Arc, time::Instant};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        read_request(&mut stream);
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 100000\r\n\r\n",
        );
        for _ in 0..30 {
            thread::sleep(Duration::from_millis(100));
            if stream
                .write_all(b" ")
                .and_then(|()| stream.flush())
                .is_err()
            {
                return;
            }
        }
    });
    let recorder = Arc::new(Recorder::default());
    let started = Instant::now();
    let result = InfoClient::new(url)
        .unwrap()
        .with_timeout(Duration::from_millis(300))
        .unwrap()
        .with_observer(recorder.clone())
        .all_mids();
    assert!(matches!(result, Err(Error::Timeout)), "{result:?}");
    assert!(
        started.elapsed() < Duration::from_millis(1200),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![("allMids".to_owned(), CallResult::Timeout)]
    );
}

#[cfg(feature = "async")]
#[tokio::test]
async fn an_async_body_without_length_still_respects_the_limit() {
    use outcome_hip4::read::{AsyncInfoClient, Error};

    let size = br#"{"BTC":"97000.123456789012345678901234567890"}"#.len() as u64;
    for limit in [size, size - 1] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            // Read the whole request first; closing with unread input resets the connection.
            read_request(&mut stream);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
            );
            let _ = stream.write_all(br#"{"BTC":"97000.123456789012345678901234567890"}"#);
        });
        let result = AsyncInfoClient::new(url)
            .unwrap()
            .with_response_limit(limit)
            .all_mids()
            .await;
        if limit == size {
            assert!(result.is_ok());
        } else {
            assert!(matches!(result, Err(Error::Protocol(_))), "{result:?}");
        }
        task.join().unwrap();
    }
}

#[cfg(feature = "async")]
#[tokio::test]
async fn an_async_stall_mid_body_is_a_timeout() {
    use outcome_hip4::read::{AsyncInfoClient, Error};

    let (url, task) = stalling(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 1000\r\n\r\n{\"BTC\":",
    );
    let result = AsyncInfoClient::new(url)
        .unwrap()
        .with_timeout(Duration::from_millis(300))
        .unwrap()
        .all_mids()
        .await;
    assert!(matches!(result, Err(Error::Timeout)), "{result:?}");
    task.join().unwrap();
}

#[test]
fn a_blocking_reply_cut_off_mid_body_keeps_its_transport_error() {
    use outcome_hip4::read::{CallResult, Error};
    use std::sync::Arc;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        read_request(&mut stream);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n{\"BTC\":")
            .unwrap();
    });
    let recorder = Arc::new(Recorder::default());
    let result = InfoClient::new(url)
        .unwrap()
        .with_observer(recorder.clone())
        .all_mids();
    assert!(matches!(result, Err(Error::Http(_))), "{result:?}");
    assert_eq!(
        *recorder.0.lock().unwrap(),
        vec![("allMids".to_owned(), CallResult::Failed)]
    );
    task.join().unwrap();
}

struct Panicking;

impl outcome_hip4::read::Observer for Panicking {
    fn on_call(&self, _: &outcome_hip4::read::Call<'_>) {
        panic!("metrics bug");
    }
}

#[test]
fn a_panicking_observer_cannot_lose_a_read() {
    let (url, task) = response(r#"{"specialStatuses":null,"time":7}"#, 200);
    let status = InfoClient::new(url)
        .unwrap()
        .with_observer(std::sync::Arc::new(Panicking))
        .exchange_status()
        .unwrap();
    assert_eq!(status.time, 7);
    task.join().unwrap();
}
