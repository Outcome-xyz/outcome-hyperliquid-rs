// The generated Swift API, run against both reference vector sets (the Hyperliquid Python
// SDK's and `@outcome.xyz/hip4` 1.4.0's, including the web app's USDC withdrawal), on the Mac
// and on an iOS simulator.
//
// The vector files are copied into `Vectors/` by mobile/scripts/build-ios.sh; nothing here is a
// hand-copied expected value. The agent key is the throwaway test key the vector files
// name. Never fund it.

import Foundation
import OutcomeHip4
import XCTest

final class VectorTests: XCTestCase {
    // MARK: Loading

    private func vectorFile(_ name: String) throws -> [String: Any] {
        let directory = try XCTUnwrap(
            Bundle.module.url(forResource: "Vectors", withExtension: nil),
            "Vectors/ is missing: run mobile/scripts/build-ios.sh"
        )
        let data = try Data(contentsOf: directory.appendingPathComponent(name))
        return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    private func array(_ file: [String: Any], _ key: String) throws -> [[String: Any]] {
        try XCTUnwrap(file[key] as? [[String: Any]], "\(key) is an array of objects")
    }

    /// The agent key a vector file names, as fresh bytes. The caller wipes it.
    private func agentKey(_ file: [String: Any]) throws -> Data {
        let keys = try XCTUnwrap(file["keys"] as? [String: Any])
        let text = try XCTUnwrap(keys["agentPrivateKey"] as? String)
        return try hexBytes(text)
    }

    private func hexBytes(_ text: String) throws -> Data {
        let digits = Array(text.hasPrefix("0x") ? text.dropFirst(2) : Substring(text))
        XCTAssertEqual(digits.count % 2, 0)
        var bytes = Data(capacity: digits.count / 2)
        var index = 0
        while index < digits.count {
            let byte = try XCTUnwrap(UInt8(String(digits[index ... index + 1]), radix: 16))
            bytes.append(byte)
            index += 2
        }
        return bytes
    }

    // MARK: Field readers

    private func string(_ object: [String: Any], _ key: String) throws -> String {
        try XCTUnwrap(object[key] as? String, "\(key) is a string")
    }

    private func uint64(_ object: [String: Any], _ key: String) throws -> UInt64 {
        // Through the text, so a fractional or negative number fails instead of truncating.
        try XCTUnwrap(
            (object[key] as? NSNumber).flatMap { UInt64($0.stringValue) }, "\(key) is an integer")
    }

    private func uint32(_ object: [String: Any], _ key: String) throws -> UInt32 {
        try XCTUnwrap(UInt32(exactly: uint64(object, key)))
    }

    private func bool(_ object: [String: Any], _ key: String) throws -> Bool {
        try XCTUnwrap(object[key] as? Bool, "\(key) is a bool")
    }

    private func object(_ object: [String: Any], _ key: String) throws -> [String: Any] {
        try XCTUnwrap(object[key] as? [String: Any], "\(key) is an object")
    }

    private func network(_ vector: [String: Any]) throws -> Network {
        try bool(vector, "isMainnet") ? .mainnet : .testnet
    }

    private func timeInForce(_ text: String) throws -> TimeInForce {
        switch text {
        case "Gtc": return .gtc
        case "Alo": return .alo
        case "Ioc": return .ioc
        case "FrontendMarket": return .frontendMarket
        default:
            XCTFail("unknown tif \(text)")
            throw CoreError.InvalidInput(reason: "unknown tif")
        }
    }

    /// Parses JSON text into Foundation objects, for a comparison that ignores key order.
    /// Foundation equality also takes `true` for `1` and `1` for `1.0`; the exact wire form is
    /// pinned by the hash and signature checks, which run on the built text.
    private func jsonValue(_ text: String) throws -> NSObject {
        try XCTUnwrap(
            JSONSerialization.jsonObject(with: Data(text.utf8), options: [.fragmentsAllowed])
                as? NSObject
        )
    }

    private func jsonValue(of value: Any) throws -> NSObject {
        let data = try JSONSerialization.data(withJSONObject: value, options: [.fragmentsAllowed])
        return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? NSObject)
    }

    // MARK: Inputs

    /// One order of a `coreInput`, its price formatted first as the app does.
    private func orderInput(_ order: [String: Any]) throws -> OrderInput {
        OrderInput(
            asset: try uint64(order, "asset"),
            isBuy: try bool(order, "isBuy"),
            price: try formatOutcomePrice(price: string(order, "price")),
            size: try string(order, "size"),
            reduceOnly: try bool(order, "reduceOnly"),
            tif: try timeInForce(string(order, "tif")),
            cloid: order["cloid"] as? String
        )
    }

    private func builderInput(_ builder: [String: Any]) throws -> BuilderInput {
        let subs = try XCTUnwrap(builder["subBuilders"] as? [[String: Any]])
        return BuilderInput(
            address: try string(builder, "address"),
            fee: try uint32(builder, "fee"),
            subBuilders: try subs.map {
                SubBuilderInput(address: try string($0, "address"), share: try uint32($0, "share"))
            }
        )
    }

    /// The action JSON the binding builds from a vector's `coreInput`.
    private func build(_ core: [String: Any]) throws -> String {
        switch try string(core, "kind") {
        case "order":
            let orders = try XCTUnwrap(core["orders"] as? [[String: Any]]).map(orderInput)
            let builder = try (core["builder"] as? [String: Any]).map(builderInput)
            return try buildOrderActionWithBuilder(orders: orders, builder: builder)
        case "cancel":
            let cancels = try XCTUnwrap(core["cancels"] as? [[String: Any]]).map {
                CancelInput(asset: try uint64($0, "asset"), oid: try uint64($0, "oid"))
            }
            return try buildCancelAction(cancels: cancels)
        case "modify":
            let oid = try uint64(core, "oid")
            let order = try orderInput(object(core, "order"))
            guard let flag = core["alwaysPlace"] else {
                return try buildModifyAction(oid: oid, order: order)
            }
            // Written only as `true`; absent means off.
            XCTAssertEqual(flag as? Bool, true, "alwaysPlace is true")
            return try buildModifyAction(oid: oid, order: order, alwaysPlace: true)
        case "setReferrer":
            return try buildSetReferrer(code: string(core, "code"))
        case "agentSetAbstraction":
            let abstraction: AccountAbstraction
            switch try string(core, "abstraction") {
            case "i": abstraction = .disabled
            case "u": abstraction = .unifiedAccount
            case "p": abstraction = .portfolioMargin
            case let other:
                XCTFail("unknown abstraction \(other)")
                throw CoreError.InvalidInput(reason: "unknown abstraction")
            }
            return try buildAgentSetAbstraction(abstraction: abstraction)
        case let other:
            XCTFail("unknown kind \(other)")
            throw CoreError.InvalidInput(reason: "unknown kind")
        }
    }

    // MARK: Checks

    /// One agent-signed vector: build the action, compare it with the reference, sign the
    /// built text, compare hash and signature.
    private func checkL1(_ vector: [String: Any], key: Data) throws {
        let name = try string(vector, "name")
        let built = try build(object(vector, "coreInput"))
        XCTAssertEqual(
            try jsonValue(built), try jsonValue(of: object(vector, "action")), "\(name): action")

        let signed = try signAgentAction(
            actionJson: built, nonce: uint64(vector, "nonce"), network: network(vector), key: key)
        XCTAssertEqual(signed.actionHash, try string(vector, "actionHash"), "\(name): hash")
        let signature = try object(vector, "signature")
        XCTAssertEqual(signed.signature.r, try string(signature, "r"), "\(name): r")
        XCTAssertEqual(signed.signature.s, try string(signature, "s"), "\(name): s")
        XCTAssertEqual(UInt64(signed.signature.v), try uint64(signature, "v"), "\(name): v")
    }

    /// One wallet-signed approval: the action JSON and the digest.
    private func checkUserSigned(_ vector: [String: Any]) throws {
        let name = try string(vector, "name")
        let core = try object(vector, "coreInput")
        let built: UserSignedAction
        switch try string(core, "kind") {
        case "approveAgent":
            built = try approveAgentTypedData(
                agentAddress: string(core, "agentAddress"),
                agentName: string(core, "agentName"),
                nonce: uint64(core, "nonce"),
                network: network(vector))
        case "approveBuilderFee":
            built = try approveBuilderFeeTypedData(
                builderAddress: string(core, "builderAddress"),
                maxFeeRate: string(core, "maxFeeRate"),
                nonce: uint64(core, "nonce"),
                network: network(vector))
        case let other:
            XCTFail("\(name): unknown kind \(other)")
            return
        }
        XCTAssertEqual(
            try jsonValue(built.actionJson), try jsonValue(of: object(vector, "action")),
            "\(name): action")
        XCTAssertEqual(built.digest, try string(vector, "digest"), "\(name): digest")
    }

    // MARK: Vector sets

    func testPythonVectors() throws {
        let file = try vectorFile("trading-vectors.json")
        var key = try agentKey(file)
        defer { key.resetBytes(in: 0 ..< key.count) }
        let l1 = try array(file, "l1")
        let userSigned = try array(file, "userSigned")
        for vector in l1 { try checkL1(vector, key: key) }
        for vector in userSigned { try checkUserSigned(vector) }
        // The generator's counts: a file that lost vectors fails.
        XCTAssertEqual(l1.count, 36)
        XCTAssertEqual(userSigned.count, 12)
    }

    func testHip4L1Vectors() throws {
        let file = try vectorFile("l1-actions.json")
        var key = try agentKey(file)
        defer { key.resetBytes(in: 0 ..< key.count) }
        let vectors = try array(file, "vectors")
        for vector in vectors { try checkL1(vector, key: key) }
        XCTAssertEqual(vectors.count, 42)
    }

    /// `modify` with `alwaysPlace`, from both references: built with the flag, `a: true` last,
    /// signed to the reference. Off (the default), the same text as a call without it.
    func testAlwaysPlaceVectors() throws {
        let python = try vectorFile("trading-vectors.json")
        var key = try agentKey(python)
        defer { key.resetBytes(in: 0 ..< key.count) }
        // Python's HTTP-client requests have no core input and are not binding actions.
        let vectors = try array(python, "alwaysPlace").filter { $0["coreInput"] != nil }
            + array(vectorFile("modify-always-place.json"), "vectors")
        for vector in vectors {
            try checkL1(vector, key: key)
            let core = try object(vector, "coreInput")
            let oid = try uint64(core, "oid")
            let order = try orderInput(object(core, "order"))
            let name = try string(vector, "name")
            let built = try buildModifyAction(oid: oid, order: order, alwaysPlace: true)
            XCTAssertTrue(built.hasSuffix(#","a":true}"#), name)
            let plain = try buildModifyAction(oid: oid, order: order, alwaysPlace: false)
            XCTAssertEqual(try buildModifyAction(oid: oid, order: order), plain)
            XCTAssertEqual(String(built.dropLast(#","a":true}"#.count)) + "}", plain)
        }
        XCTAssertEqual(vectors.count, 8)
    }

    func testHip4UserSignedVectors() throws {
        let vectors = try array(vectorFile("user-signed.json"), "vectors")
        for vector in vectors { try checkUserSigned(vector) }
        XCTAssertEqual(vectors.count, 12)
    }

    /// The web app's USDC withdrawals: the action JSON byte for byte, the digest, and the web
    /// wallet's signature recovering to the account over that digest.
    func testHip4SendToEvmVectors() throws {
        let file = try vectorFile("send-to-evm.json")
        let keys = try XCTUnwrap(file["keys"] as? [String: Any])
        let user = try string(keys, "userAddress").lowercased()
        let vectors = try array(file, "vectors")
        for vector in vectors {
            let name = try string(vector, "name")
            let core = try object(vector, "coreInput")
            let built = try sendUsdcToEvmTypedData(
                amount: string(core, "amount"),
                destinationRecipient: string(core, "destinationRecipient"),
                destinationDomain: uint32(core, "destinationDomain"),
                gasLimit: uint64(core, "gasLimit"),
                nonce: uint64(core, "nonce"),
                network: network(vector))
            XCTAssertEqual(built.actionJson, try string(vector, "actionJson"), "\(name): action")
            XCTAssertEqual(built.digest, try string(vector, "digest"), "\(name): digest")
            XCTAssertEqual(
                try recoverAddress(
                    signature: hexBytes(string(vector, "signatureHex")),
                    messageHash: hexBytes(built.digest)),
                user, "\(name): recovers")
        }
        XCTAssertEqual(vectors.count, 11)
    }

    func testHip4PriceFormat() throws {
        // `stripZeros` in the same file is not part of the binding API.
        let vectors = try array(vectorFile("price-format.json"), "vectors")
        for vector in vectors {
            let price = try string(vector, "price")
            XCTAssertEqual(
                try formatOutcomePrice(price: price), try string(vector, "formatted"),
                "formatOutcomePrice(\(price))")
        }
        XCTAssertEqual(vectors.count, 53)
    }

    // MARK: Keys

    func testBadKeyLengthsThrow() throws {
        let action = try buildSetReferrer(code: "OUTCOME")
        for length in [0, 31, 33, 64] {
            var key = Data(count: length)
            defer { key.resetBytes(in: 0 ..< key.count) }
            for call in ["agentAddress", "signAgentAction"] {
                do {
                    if call == "agentAddress" {
                        _ = try agentAddress(key: key)
                    } else {
                        _ = try signAgentAction(
                            actionJson: action, nonce: 1, network: .mainnet, key: key)
                    }
                    XCTFail("\(call) accepted a \(length)-byte key")
                } catch CoreError.InvalidKey {
                    // Expected.
                } catch {
                    // A CoreError of another kind, or UniFFI's internal error for a panic.
                    XCTFail("\(call), \(length) bytes: \(error)")
                }
            }
        }
    }

    // MARK: Refusals

    func testOversizedActionJsonThrowsInputTooLarge() throws {
        var key = try agentKey(vectorFile("l1-actions.json"))
        defer { key.resetBytes(in: 0 ..< key.count) }
        // A valid action padded with whitespace past the 256 KiB cap: refused before it is read.
        let maxBytes = 256 * 1024
        let padded = try buildSetReferrer(code: "OUTCOME") + String(repeating: " ", count: maxBytes)
        XCTAssertThrowsError(
            try signAgentAction(actionJson: padded, nonce: 1, network: .mainnet, key: key)
        ) { error in
            guard case let CoreError.InputTooLarge(len, max) = error else {
                return XCTFail("\(error)")
            }
            XCTAssertEqual(len, UInt64(padded.utf8.count))
            XCTAssertEqual(max, UInt64(maxBytes))
        }
    }

    func testUnsupportedActionTypeThrows() throws {
        var key = try agentKey(vectorFile("l1-actions.json"))
        defer { key.resetBytes(in: 0 ..< key.count) }
        let withdraw = #"{"type":"withdraw3","destination":"0x0000000000000000000000000000000000000000","amount":"1","time":1}"#
        XCTAssertThrowsError(
            try signAgentAction(actionJson: withdraw, nonce: 1, network: .mainnet, key: key)
        ) { error in
            guard case let CoreError.UnsupportedAction(kind) = error else {
                return XCTFail("\(error)")
            }
            XCTAssertEqual(kind, "withdraw3")
        }
    }

    // MARK: Key slices

    func testKeyDataSliceSignsLikeFreshData() throws {
        let file = try vectorFile("l1-actions.json")
        var fresh = try agentKey(file)
        defer { fresh.resetBytes(in: 0 ..< fresh.count) }
        XCTAssertEqual(fresh.count, 32)

        // The key at bytes 16..<48 of a 64-byte buffer, handed over as a slice of it.
        var buffer = Data(repeating: 0xEE, count: 64)
        defer { buffer.resetBytes(in: 0 ..< buffer.count) }
        buffer.replaceSubrange(16 ..< 48, with: fresh)

        let action = try buildSetReferrer(code: "OUTCOME")
        let expected = try signAgentAction(actionJson: action, nonce: 7, network: .testnet, key: fresh)
        let sliced = try signAgentAction(
            actionJson: action, nonce: 7, network: .testnet, key: buffer[16 ..< 48])
        XCTAssertEqual(sliced, expected)

        let keys = try object(file, "keys")
        XCTAssertEqual(
            try agentAddress(key: buffer[16 ..< 48]),
            try string(keys, "agentAddress").lowercased())

        // The whole buffer is not a key.
        XCTAssertThrowsError(
            try signAgentAction(actionJson: action, nonce: 7, network: .testnet, key: buffer)
        ) { error in
            guard case CoreError.InvalidKey = error else {
                return XCTFail("\(error)")
            }
        }
    }

    // MARK: CryptoProvider (WalletConnect)

    /// WalletConnect's own EIP-191 vector (reown-swift `EIP191VerifierTests`), run the way its
    /// verifier runs a `CryptoProvider`: hash the prefixed message, recover the 64-byte key,
    /// take the last 20 bytes of the key's hash.
    func testCryptoProviderVectors() throws {
        XCTAssertEqual(
            keccak256(data: Data("abc".utf8)),
            try hexBytes("4e03657aea45a94fc7d47ba826c8d667c0d1e6e33a64a036ec44f58fa12d6c45"))
        let signer = "15bca56b6e2728aec2532df9d436bd1600e86688"
        let digest = keccak256(data: Data("\u{19}Ethereum Signed Message:\n7Message".utf8))
        let signature = try hexBytes(
            "66121e60cccc01fbf7fcba694a1e08ac5db35fb4ec6c045bedba7860445b95c0"
                + "21cad2c595f0bf68ff896964c7c02bb2f3a3e9540e8e4595c98b737ce264cc541b")
        let publicKey = try recoverPublicKey(signature: signature, messageHash: digest)
        XCTAssertEqual(publicKey.count, 64)
        XCTAssertEqual(keccak256(data: publicKey).suffix(20), try hexBytes(signer))
        XCTAssertEqual(try recoverAddress(signature: signature, messageHash: digest), "0x" + signer)
        var zeroBased = signature
        zeroBased[64] = 0
        XCTAssertEqual(try recoverPublicKey(signature: zeroBased, messageHash: digest), publicKey)
        // The README's adapter, run as WalletConnect's EIP191Verifier runs it: the prefixed
        // message in, the signer as the last 20 bytes of the key's hash out.
        let provider = ReadmeCryptoProvider()
        let message = Data("\u{19}Ethereum Signed Message:\n7Message".utf8)
        let recovered = try provider.recoverPubKey(
            signature: ReownSignature(
                v: 0, r: [UInt8](signature.prefix(32)), s: [UInt8](signature[32 ..< 64])),
            message: message)
        XCTAssertEqual(provider.keccak256(recovered).suffix(20), try hexBytes(signer))
        var badV = signature
        badV[64] = 2
        for bad in [signature.prefix(64), badV, Data(count: 65)] {
            XCTAssertThrowsError(try recoverPublicKey(signature: Data(bad), messageHash: digest)) { error in
                guard case CoreError.InvalidInput = error else { return XCTFail("\(error)") }
            }
        }
    }
}

/// The shape of reown-swift's `EthereumSignature` (`v` already 0 or 1, as its
/// `init(serialized:)` leaves it).
private struct ReownSignature {
    let v: UInt8
    let r: [UInt8]
    let s: [UInt8]
}

/// The `CryptoProvider` adapter of mobile/README.md, with the same member names and bodies, so
/// the README's code is compiled here (inside it, `keccak256` names the member, hence
/// `OutcomeHip4.keccak256(data:)`).
private struct ReadmeCryptoProvider {
    func recoverPubKey(signature: ReownSignature, message: Data) throws -> Data {
        try recoverPublicKey(
            signature: Data(signature.r + signature.s + [signature.v]),
            messageHash: OutcomeHip4.keccak256(data: message))
    }

    func keccak256(_ data: Data) -> Data {
        OutcomeHip4.keccak256(data: data)
    }
}
