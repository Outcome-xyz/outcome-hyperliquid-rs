//! Parity against the Hyperliquid **Python** SDK: the signatures over the trading actions.
//!
//! The vectors live with the trading crate (`tests/parity/trading-vectors.json`,
//! generated from `hyperliquid.utils.signing` and `eth_account`), whose own parity test
//! checks the action JSON, the action hash and the digests. This test checks the half that
//! needs a key: each action, read through the strict reader and signed by this crate, gives
//! the reference's hash and `r`, `s`, `v`; each approval digest, signed with the user key,
//! gives the reference's signature.

use outcome_hip::signer::{address_of, sign_digest, sign_l1_action};
use outcome_hip::signing::agent_digest;
use outcome_hip4::actions::AgentAction;
use serde_json::Value;

#[path = "signer_common/mod.rs"]
mod common;
use common::{AGENT_KEY, USER_KEY, address, b256, chain, signature, u64_of};

fn vectors() -> Value {
    serde_json::from_str(include_str!("parity/trading-vectors.json")).unwrap()
}

fn label(vector: &Value) -> String {
    format!(
        "{} ({})",
        vector["name"].as_str().unwrap(),
        chain(vector).name()
    )
}

#[test]
fn keys_match_the_file() {
    let v = vectors();
    let keys = &v["keys"];
    assert_eq!(
        b256(keys, "userPrivateKey").as_slice(),
        USER_KEY.as_slice(),
        "user key constant"
    );
    assert_eq!(
        b256(keys, "agentPrivateKey").as_slice(),
        AGENT_KEY.as_slice(),
        "agent key constant"
    );
    assert_eq!(address_of(&USER_KEY).unwrap(), address(keys, "userAddress"));
    assert_eq!(
        address_of(&AGENT_KEY).unwrap(),
        address(keys, "agentAddress")
    );
}

#[test]
fn l1_signatures_match() {
    let v = vectors();
    let l1 = v["l1"].as_array().unwrap();
    assert_ne!(l1.len(), 0, "no vectors to check");
    let agent = address_of(&AGENT_KEY).unwrap();
    for vector in l1 {
        let name = label(vector);
        let chain = chain(vector);
        let reference = serde_json::to_string(&vector["action"]).unwrap();
        let parsed =
            AgentAction::from_json(&reference).unwrap_or_else(|e| panic!("{name}: from_json: {e}"));

        let signed = sign_l1_action(&parsed, u64_of(vector, "nonce"), chain, &AGENT_KEY).unwrap();
        assert_eq!(
            signed.action_hash,
            b256(vector, "actionHash"),
            "{name}: action hash"
        );
        let digest = agent_digest(chain, signed.action_hash);
        assert_eq!(digest, b256(vector, "agentDigest"), "{name}: agent digest");
        assert_eq!(signed.signature, signature(vector), "{name}: signature");
        assert_eq!(
            signed.signature.recover(digest).unwrap(),
            agent,
            "{name}: recovers"
        );
    }
}

/// `modify` and `batchModify` with `always_place`: the core's actions through the strict
/// reader, the HTTP client's requests as the JSON it sends.
#[test]
fn always_place_signatures_match() {
    let v = vectors();
    let vectors = v["alwaysPlace"].as_array().unwrap();
    assert_ne!(vectors.len(), 0, "no vectors to check");
    let agent = address_of(&AGENT_KEY).unwrap();
    for vector in vectors {
        let name = label(vector);
        let chain = chain(vector);
        let nonce = u64_of(vector, "nonce");
        let signed = if vector.get("coreInput").is_some() {
            let reference = serde_json::to_string(&vector["action"]).unwrap();
            let parsed = AgentAction::from_json(&reference)
                .unwrap_or_else(|e| panic!("{name}: from_json: {e}"));
            sign_l1_action(&parsed, nonce, chain, &AGENT_KEY).unwrap()
        } else {
            sign_l1_action(&vector["action"], nonce, chain, &AGENT_KEY).unwrap()
        };
        assert_eq!(
            signed.action_hash,
            b256(vector, "actionHash"),
            "{name}: action hash"
        );
        let digest = agent_digest(chain, signed.action_hash);
        assert_eq!(digest, b256(vector, "agentDigest"), "{name}: agent digest");
        assert_eq!(signed.signature, signature(vector), "{name}: signature");
        assert_eq!(
            signed.signature.recover(digest).unwrap(),
            agent,
            "{name}: recovers"
        );
    }
}

#[test]
fn user_signed_signatures_match() {
    let v = vectors();
    let user_signed = v["userSigned"].as_array().unwrap();
    assert_ne!(user_signed.len(), 0, "no vectors to check");
    let user = address_of(&USER_KEY).unwrap();
    for vector in user_signed {
        let name = label(vector);
        // The trading crate checks that this digest is what the approval hashes to.
        let digest = b256(vector, "digest");
        let sig = sign_digest(&USER_KEY, digest).unwrap();
        assert_eq!(sig, signature(vector), "{name}: signature");
        assert_eq!(sig.recover(digest).unwrap(), user, "{name}: recovers");
    }
}
