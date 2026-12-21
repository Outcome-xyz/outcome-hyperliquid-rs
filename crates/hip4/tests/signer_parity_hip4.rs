//! Regression checks for the frozen mobile signature fixtures.

use outcome_hip::signer::{address_of, sign_digest, sign_l1_action};
use outcome_hip::signing::agent_digest;
use outcome_hip4::actions::AgentAction;
use serde_json::Value;

#[path = "signer_common/mod.rs"]
mod common;
use common::{AGENT_KEY, USER_KEY, address, b256, chain, signature, str_of, u64_of};

fn l1_file() -> Value {
    serde_json::from_str(include_str!("parity/hip4/vectors/l1-actions.json")).unwrap()
}

fn user_signed_file() -> Value {
    serde_json::from_str(include_str!("parity/hip4/vectors/user-signed.json")).unwrap()
}

fn send_to_evm_file() -> Value {
    serde_json::from_str(include_str!("parity/hip4/vectors/send-to-evm.json")).unwrap()
}

#[test]
fn keys_match_the_files() {
    for file in [l1_file(), user_signed_file(), always_place_file()] {
        let keys = &file["keys"];
        assert_eq!(b256(keys, "userPrivateKey").as_slice(), USER_KEY.as_slice());
        assert_eq!(
            b256(keys, "agentPrivateKey").as_slice(),
            AGENT_KEY.as_slice()
        );
        assert_eq!(address_of(&USER_KEY).unwrap(), address(keys, "userAddress"));
        assert_eq!(
            address_of(&AGENT_KEY).unwrap(),
            address(keys, "agentAddress")
        );
    }
}

fn always_place_file() -> Value {
    serde_json::from_str(include_str!("parity/hip4/vectors/modify-always-place.json")).unwrap()
}

#[test]
fn hip4_l1_signatures_match() {
    let l1 = l1_file();
    let always_place = always_place_file();
    let vectors: Vec<&Value> = [&l1, &always_place]
        .into_iter()
        .flat_map(|file| file["vectors"].as_array().unwrap())
        .collect();
    assert_ne!(vectors.len(), 0, "no vectors to check");
    let agent = address_of(&AGENT_KEY).unwrap();
    for vector in vectors {
        let name = str_of(vector, "name");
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
        assert_eq!(signed.signature, signature(vector), "{name}: signature");
        let digest = agent_digest(chain, signed.action_hash);
        assert_eq!(
            signed.signature.recover(digest).unwrap(),
            agent,
            "{name}: recovers"
        );
    }
}

#[test]
fn hip4_user_signed_signatures_match() {
    let file = user_signed_file();
    let vectors = file["vectors"].as_array().unwrap();
    assert_ne!(vectors.len(), 0, "no vectors to check");
    let user = address_of(&USER_KEY).unwrap();
    for vector in vectors {
        let name = str_of(vector, "name");
        // The trading crate checks that this digest is what the approval hashes to.
        let digest = b256(vector, "digest");
        let sig = sign_digest(&USER_KEY, digest).unwrap();
        // `signature` is the `request.signature` hip4 posted.
        assert_eq!(sig, signature(vector), "{name}: signature");
        assert_eq!(sig.recover(digest).unwrap(), user, "{name}: recovers");
    }
}

#[test]
fn hip4_send_to_evm_signatures_match() {
    let file = send_to_evm_file();
    assert_eq!(
        b256(&file["keys"], "userPrivateKey").as_slice(),
        USER_KEY.as_slice()
    );
    let vectors = file["vectors"].as_array().unwrap();
    assert_ne!(vectors.len(), 0, "no vectors to check");
    let user = address_of(&USER_KEY).unwrap();
    assert_eq!(user, address(&file["keys"], "userAddress"));
    for vector in vectors {
        let name = str_of(vector, "name");
        // The trading crate checks that this digest is what the transfer hashes to.
        let digest = b256(vector, "digest");
        let sig = sign_digest(&USER_KEY, digest).unwrap();
        // `signature` is the `request.signature` hip4 posted after the wallet signed.
        assert_eq!(sig, signature(vector), "{name}: signature");
        assert_eq!(sig.recover(digest).unwrap(), user, "{name}: recovers");
    }
}
