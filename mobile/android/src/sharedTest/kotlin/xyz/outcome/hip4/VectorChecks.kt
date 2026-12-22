// The generated Kotlin API, run against both reference vector sets (the Hyperliquid Python
// SDK's and `@outcome.xyz/hip4` 1.4.0's, including the web app's USDC withdrawal), on the JVM
// (host library) and on an Android device.
//
// The vector files are collected by the `collectVectors` Gradle task; nothing here is a
// hand-copied expected value. The agent key is the throwaway test key the vector files name.
// Never fund it.
//
// Only the org.json API that Android's built-in copy shares with the JVM artefact is used,
// and values are read by type (never `getString` or `getBoolean`, which coerce on Android).

package xyz.outcome.hip4

import java.math.BigDecimal
import java.math.BigInteger
import java.nio.ByteBuffer
import org.json.JSONArray
import org.json.JSONObject
import org.json.JSONTokener
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail

object VectorChecks {
    /** The generators' counts: Python l1 + userSigned, hip4 l1, userSigned, prices, sendToEvm. */
    const val PYTHON_L1 = 36
    const val PYTHON_USER_SIGNED = 12
    const val HIP4_L1 = 42
    const val HIP4_USER_SIGNED = 12
    const val HIP4_PRICES = 53
    const val HIP4_SEND_TO_EVM = 11
    /** `modify` with `alwaysPlace`: Python's core-built ones (4) and hip4's (4). */
    const val ALWAYS_PLACE = 8
    const val TOTAL =
        PYTHON_L1 + PYTHON_USER_SIGNED + HIP4_L1 + HIP4_USER_SIGNED + HIP4_PRICES + HIP4_SEND_TO_EVM + ALWAYS_PLACE

    /**
     * Every vector of the six files, read through [read] (a file name to its text). Returns
     * the number of vectors checked; a file with another count than its generator's fails.
     */
    fun runAll(read: (String) -> String): Int {
        var total = 0

        val python = JSONObject(read("trading-vectors.json"))
        val pythonL1 = objects(python, "l1")
        val pythonUserSigned = objects(python, "userSigned")
        withAgentKey(python) { key -> pythonL1.forEach { checkL1(it, key) } }
        pythonUserSigned.forEach { checkUserSigned(it) }
        assertEquals("trading-vectors.json l1", PYTHON_L1, pythonL1.size)
        assertEquals("trading-vectors.json userSigned", PYTHON_USER_SIGNED, pythonUserSigned.size)
        total += pythonL1.size + pythonUserSigned.size

        val hip4 = JSONObject(read("l1-actions.json"))
        val hip4L1 = objects(hip4, "vectors")
        withAgentKey(hip4) { key -> hip4L1.forEach { checkL1(it, key) } }
        assertEquals("l1-actions.json", HIP4_L1, hip4L1.size)
        total += hip4L1.size

        val userSigned = objects(JSONObject(read("user-signed.json")), "vectors")
        userSigned.forEach { checkUserSigned(it) }
        assertEquals("user-signed.json", HIP4_USER_SIGNED, userSigned.size)
        total += userSigned.size

        // `stripZeros` in the same file is not part of the binding API.
        val prices = objects(JSONObject(read("price-format.json")), "vectors")
        for (vector in prices) {
            val price = string(vector, "price")
            assertEquals("formatOutcomePrice($price)", string(vector, "formatted"), formatOutcomePrice(price))
        }
        assertEquals("price-format.json", HIP4_PRICES, prices.size)
        total += prices.size

        // The web app's USDC withdrawals: the action JSON byte for byte, the digest, and the
        // web wallet's signature recovering to the account over that digest.
        val sendToEvmFile = JSONObject(read("send-to-evm.json"))
        val user = string(obj(sendToEvmFile, "keys"), "userAddress").lowercase()
        val sendToEvm = objects(sendToEvmFile, "vectors")
        for (vector in sendToEvm) {
            val name = string(vector, "name")
            val core = obj(vector, "coreInput")
            val built = sendUsdcToEvmTypedData(
                string(core, "amount"),
                string(core, "destinationRecipient"),
                uint32(core, "destinationDomain"),
                uint64(core, "gasLimit"),
                uint64(core, "nonce"),
                network(vector),
            )
            assertEquals("$name: action", string(vector, "actionJson"), built.actionJson)
            assertEquals("$name: digest", string(vector, "digest"), built.digest)
            val signature = bytes(string(vector, "signatureHex").removePrefix("0x"))
            val digest = bytes(built.digest.removePrefix("0x"))
            assertEquals("$name: recovers", user, recoverAddress(signature, digest))
        }
        assertEquals("send-to-evm.json", HIP4_SEND_TO_EVM, sendToEvm.size)
        total += sendToEvm.size

        // `modify` with `alwaysPlace`: built with the flag, `a: true` last; signed to the
        // reference. Python's HTTP-client requests have no core input and are not binding actions.
        val alwaysPlaceFile = JSONObject(read("modify-always-place.json"))
        val alwaysPlace = objects(python, "alwaysPlace").filter { it.has("coreInput") } +
            objects(alwaysPlaceFile, "vectors")
        withAgentKey(python) { key -> alwaysPlace.forEach { checkL1(it, key) } }
        for (vector in alwaysPlace) {
            val core = obj(vector, "coreInput")
            val order = orderInput(obj(core, "order"))
            val oid = uint64(core, "oid")
            val built = buildModifyAction(oid, order, alwaysPlace = true)
            assertTrue("${string(vector, "name")}: a last", built.endsWith(",\"a\":true}"))
            // Off, the default: the same text as a call without the argument, and no `a`.
            val plain = buildModifyAction(oid, order, alwaysPlace = false)
            assertEquals(buildModifyAction(oid, order), plain)
            assertEquals(built.removeSuffix(",\"a\":true}") + "}", plain)
        }
        assertEquals("alwaysPlace vectors", ALWAYS_PLACE, alwaysPlace.size)
        total += alwaysPlace.size

        return total
    }

    // Keys

    /** Keys of 0, 31, 33 and 64 bytes are refused with InvalidKey by both key-taking calls. */
    fun badKeyLengthsThrow() {
        val action = buildSetReferrer("OUTCOME")
        for (length in listOf(0, 31, 33, 64)) {
            for (call in listOf("agentAddress", "signAgentAction")) {
                val key = ByteBuffer.allocateDirect(length)
                try {
                    if (call == "agentAddress") {
                        agentAddress(key)
                    } else {
                        signAgentAction(action, 1uL, Network.MAINNET, key)
                    }
                    fail("$call accepted a $length-byte key")
                } catch (expected: CoreException.InvalidKey) {
                    // Expected.
                } catch (other: CoreException) {
                    fail("$call, $length bytes: $other")
                } catch (panic: InternalException) {
                    // UniFFI's error for a panic caught in Rust.
                    fail("$call, $length bytes: $panic")
                } finally {
                    wipe(key)
                }
            }
        }
    }

    /** The key at bytes 8..40 of a 48-byte direct buffer signs like a fresh 32-byte buffer. */
    fun keyBufferWithOffsetSignsLikeFreshBuffer(read: (String) -> String) {
        val file = JSONObject(read("l1-actions.json"))
        val action = buildSetReferrer("OUTCOME")
        val expected = withAgentKey(file) { signAgentAction(action, 7uL, Network.TESTNET, it) }

        val bytes = agentKeyBytes(file)
        val buffer = ByteBuffer.allocateDirect(48)
        try {
            for (i in 0 until 48) buffer.put(i, 0xEE.toByte())
            for (i in bytes.indices) buffer.put(8 + i, bytes[i])
            bytes.fill(0)

            // Through Buffer: ByteBuffer's covariant position/limit/clear (Java 9) are not on every Android release.
            val view: java.nio.Buffer = buffer
            view.position(8)
            view.limit(40)
            assertEquals(expected, signAgentAction(action, 7uL, Network.TESTNET, buffer))
            // Rust borrows [position, limit) and leaves both as they were.
            assertEquals(8, buffer.position())
            assertEquals(40, buffer.limit())
            assertEquals(
                string(obj(file, "keys"), "agentAddress").lowercase(),
                agentAddress(buffer),
            )

            // The whole buffer is not a key.
            view.clear()
            try {
                signAgentAction(action, 7uL, Network.TESTNET, buffer)
                fail("a 48-byte buffer was taken as a key")
            } catch (expectedRefusal: CoreException.InvalidKey) {
                // Expected.
            }
        } finally {
            bytes.fill(0)
            wipe(buffer)
        }
    }

    /**
     * A heap buffer (`ByteBuffer.wrap`) is refused before Rust is called: UniFFI 0.33.0
     * documents IllegalArgumentException. Signing it the same as a direct buffer would also be
     * acceptable; a different signature never is.
     */
    fun heapBufferIsRefused(read: (String) -> String) {
        val file = JSONObject(read("l1-actions.json"))
        val action = buildSetReferrer("OUTCOME")
        val expected = withAgentKey(file) { signAgentAction(action, 7uL, Network.TESTNET, it) }

        val bytes = agentKeyBytes(file)
        val heap = ByteBuffer.wrap(bytes)
        try {
            val signed = signAgentAction(action, 7uL, Network.TESTNET, heap)
            assertEquals("a heap buffer signed, and differently", expected, signed)
        } catch (refused: IllegalArgumentException) {
            assertTrue(refused.message.orEmpty(), refused.message.orEmpty().contains("direct ByteBuffer"))
        } finally {
            bytes.fill(0)
        }
    }

    // Refusals

    /** A valid action padded past the 256 KiB cap is refused with InputTooLarge. */
    fun oversizedActionJsonThrowsInputTooLarge(read: (String) -> String) {
        val file = JSONObject(read("l1-actions.json"))
        val maxBytes = 256 * 1024
        val padded = buildSetReferrer("OUTCOME") + " ".repeat(maxBytes)
        withAgentKey(file) { key ->
            try {
                signAgentAction(padded, 1uL, Network.MAINNET, key)
                fail("an oversized action was signed")
            } catch (refused: CoreException.InputTooLarge) {
                assertEquals(padded.toByteArray(Charsets.UTF_8).size.toULong(), refused.len)
                assertEquals(maxBytes.toULong(), refused.max)
            }
        }
    }

    /** An action type the core does not sign is refused with its kind. */
    fun unsupportedActionTypeThrows(read: (String) -> String) {
        val file = JSONObject(read("l1-actions.json"))
        val withdraw =
            """{"type":"withdraw3","destination":"0x0000000000000000000000000000000000000000","amount":"1","time":1}"""
        withAgentKey(file) { key ->
            try {
                signAgentAction(withdraw, 1uL, Network.MAINNET, key)
                fail("withdraw3 was signed")
            } catch (refused: CoreException.UnsupportedAction) {
                assertEquals("withdraw3", refused.kind)
            }
        }
    }

    // Checks

    /** One agent-signed vector: build the action, compare it, sign the built text, compare. */
    private fun checkL1(vector: JSONObject, key: ByteBuffer) {
        val name = string(vector, "name")
        val built = build(obj(vector, "coreInput"))
        assertJsonEquals("$name: action", obj(vector, "action"), JSONTokener(built).nextValue())

        val signed = signAgentAction(built, uint64(vector, "nonce"), network(vector), key)
        assertEquals("$name: hash", string(vector, "actionHash"), signed.actionHash)
        val signature = obj(vector, "signature")
        assertEquals("$name: r", string(signature, "r"), signed.signature.r)
        assertEquals("$name: s", string(signature, "s"), signed.signature.s)
        assertEquals("$name: v", uint64(signature, "v"), signed.signature.v.toULong())
    }

    /** One wallet-signed approval: the action JSON and the digest. */
    private fun checkUserSigned(vector: JSONObject) {
        val name = string(vector, "name")
        val core = obj(vector, "coreInput")
        val built = when (val kind = string(core, "kind")) {
            "approveAgent" -> approveAgentTypedData(
                string(core, "agentAddress"),
                string(core, "agentName"),
                uint64(core, "nonce"),
                network(vector),
            )
            "approveBuilderFee" -> approveBuilderFeeTypedData(
                string(core, "builderAddress"),
                string(core, "maxFeeRate"),
                uint64(core, "nonce"),
                network(vector),
            )
            else -> throw AssertionError("$name: unknown kind $kind")
        }
        assertJsonEquals("$name: action", obj(vector, "action"), JSONTokener(built.actionJson).nextValue())
        assertEquals("$name: digest", string(vector, "digest"), built.digest)
    }

    // Inputs

    /** The action JSON the binding builds from a vector's `coreInput`. */
    private fun build(core: JSONObject): String = when (val kind = string(core, "kind")) {
        "order" -> buildOrderActionWithBuilder(
            objects(core, "orders").map(::orderInput),
            if (core.has("builder") && !core.isNull("builder")) builderInput(obj(core, "builder")) else null,
        )
        "cancel" -> buildCancelAction(
            objects(core, "cancels").map { CancelInput(uint64(it, "asset"), uint64(it, "oid")) },
        )
        "modify" -> if (core.has("alwaysPlace")) {
            // Written only as `true`; absent means off.
            assertTrue("alwaysPlace is true", bool(core, "alwaysPlace"))
            buildModifyAction(uint64(core, "oid"), orderInput(obj(core, "order")), alwaysPlace = true)
        } else {
            buildModifyAction(uint64(core, "oid"), orderInput(obj(core, "order")))
        }
        "setReferrer" -> buildSetReferrer(string(core, "code"))
        "agentSetAbstraction" -> buildAgentSetAbstraction(
            when (val abstraction = string(core, "abstraction")) {
                "i" -> AccountAbstraction.DISABLED
                "u" -> AccountAbstraction.UNIFIED_ACCOUNT
                "p" -> AccountAbstraction.PORTFOLIO_MARGIN
                else -> throw AssertionError("unknown abstraction $abstraction")
            },
        )
        else -> throw AssertionError("unknown kind $kind")
    }

    /** One order of a `coreInput`, its price formatted first as the app does. */
    private fun orderInput(order: JSONObject) = OrderInput(
        asset = uint64(order, "asset"),
        isBuy = bool(order, "isBuy"),
        price = formatOutcomePrice(string(order, "price")),
        size = string(order, "size"),
        reduceOnly = bool(order, "reduceOnly"),
        tif = when (val tif = string(order, "tif")) {
            "Gtc" -> TimeInForce.GTC
            "Alo" -> TimeInForce.ALO
            "Ioc" -> TimeInForce.IOC
            "FrontendMarket" -> TimeInForce.FRONTEND_MARKET
            else -> throw AssertionError("unknown tif $tif")
        },
        cloid = if (order.has("cloid") && !order.isNull("cloid")) string(order, "cloid") else null,
    )

    private fun builderInput(builder: JSONObject) = BuilderInput(
        address = string(builder, "address"),
        fee = uint32(builder, "fee"),
        subBuilders = objects(builder, "subBuilders").map {
            SubBuilderInput(string(it, "address"), uint32(it, "share"))
        },
    )

    private fun network(vector: JSONObject) = if (bool(vector, "isMainnet")) Network.MAINNET else Network.TESTNET

    // CryptoProvider (WalletConnect)

    /**
     * WalletConnect's own EIP-191 vector (reown-swift `EIP191VerifierTests`): the prefixed
     * message is hashed, the 64-byte key recovered, and its hash's last 20 bytes are the signer.
     * Also: `v` 0/1 equals 27/28, and malformed signatures throw `InvalidInput`.
     */
    fun cryptoProviderVectors() {
        assertEquals(
            "4e03657aea45a94fc7d47ba826c8d667c0d1e6e33a64a036ec44f58fa12d6c45",
            hex(keccak256("abc".toByteArray())),
        )
        val signer = "15bca56b6e2728aec2532df9d436bd1600e86688"
        val digest = keccak256("\u0019Ethereum Signed Message:\n7Message".toByteArray())
        val signature = bytes(
            "66121e60cccc01fbf7fcba694a1e08ac5db35fb4ec6c045bedba7860445b95c0" +
                "21cad2c595f0bf68ff896964c7c02bb2f3a3e9540e8e4595c98b737ce264cc541b",
        )
        val publicKey = recoverPublicKey(signature, digest)
        assertEquals(64, publicKey.size)
        assertEquals(signer, hex(keccak256(publicKey).copyOfRange(12, 32)))
        assertEquals("0x$signer", recoverAddress(signature, digest))
        val zeroBased = signature.copyOf().also { it[64] = 0 }
        assertTrue(publicKey.contentEquals(recoverPublicKey(zeroBased, digest)))
        for (bad in listOf(signature.copyOf(64), signature.copyOf().also { it[64] = 2 }, ByteArray(65))) {
            try {
                recoverPublicKey(bad, digest)
                fail("a malformed signature was accepted")
            } catch (expected: CoreException.InvalidInput) {
                // Expected.
            }
        }
    }

    private fun bytes(text: String) = ByteArray(text.length / 2) { i -> text.substring(2 * i, 2 * i + 2).toInt(16).toByte() }

    private fun hex(bytes: ByteArray) = bytes.joinToString("") { "%02x".format(it.toInt() and 0xff) }

    // Keys

    private fun agentKeyBytes(file: JSONObject): ByteArray {
        val text = string(obj(file, "keys"), "agentPrivateKey").removePrefix("0x")
        require(text.length == 64) { "agentPrivateKey is not 32 bytes" }
        return ByteArray(32) { i -> text.substring(2 * i, 2 * i + 2).toInt(16).toByte() }
    }

    /**
     * Runs [block] with the file's agent key in a fresh direct buffer, then wipes the buffer.
     * The wipe after the call also keeps the buffer reachable until the call has returned.
     */
    private fun <T> withAgentKey(file: JSONObject, block: (ByteBuffer) -> T): T {
        val bytes = agentKeyBytes(file)
        val key = ByteBuffer.allocateDirect(32)
        try {
            for (i in bytes.indices) key.put(i, bytes[i])
            bytes.fill(0)
            return block(key)
        } finally {
            bytes.fill(0)
            wipe(key)
        }
    }

    private fun wipe(buffer: ByteBuffer) {
        for (i in 0 until buffer.capacity()) buffer.put(i, 0)
    }

    // Field readers (typed: a wrong type fails instead of being coerced)

    private fun field(o: JSONObject, key: String): Any {
        if (!o.has(key)) throw AssertionError("$key is missing")
        return o.get(key)
    }

    private fun string(o: JSONObject, key: String): String =
        field(o, key) as? String ?: throw AssertionError("$key is not a string")

    private fun bool(o: JSONObject, key: String): Boolean =
        field(o, key) as? Boolean ?: throw AssertionError("$key is not a bool")

    private fun obj(o: JSONObject, key: String): JSONObject =
        field(o, key) as? JSONObject ?: throw AssertionError("$key is not an object")

    private fun objects(o: JSONObject, key: String): List<JSONObject> {
        val array = field(o, key) as? JSONArray ?: throw AssertionError("$key is not an array")
        return (0 until array.length()).map {
            array.get(it) as? JSONObject ?: throw AssertionError("$key[$it] is not an object")
        }
    }

    /** An integer field; a fractional, negative or too-large number fails. */
    private fun uint64(o: JSONObject, key: String): ULong {
        val value = when (val raw = field(o, key)) {
            is Int -> BigInteger.valueOf(raw.toLong())
            is Long -> BigInteger.valueOf(raw)
            is BigInteger -> raw
            else -> throw AssertionError("$key is not an integer: $raw")
        }
        if (value.signum() < 0 || value.bitLength() > 64) throw AssertionError("$key is out of range: $value")
        return value.toString().toULong()
    }

    private fun uint32(o: JSONObject, key: String): UInt {
        val value = uint64(o, key)
        if (value > UInt.MAX_VALUE.toULong()) throw AssertionError("$key is out of range: $value")
        return value.toUInt()
    }

    // JSON comparison, ignoring key order. Strings and booleans compare exactly, numbers by
    // value. The exact wire bytes are pinned by the hash and signature checks.

    private fun assertJsonEquals(what: String, expected: Any?, actual: Any?) {
        if (!jsonEquals(expected, actual)) {
            throw AssertionError("$what:\nexpected $expected\nactual   $actual")
        }
    }

    private fun jsonEquals(a: Any?, b: Any?): Boolean = when {
        a is JSONObject && b is JSONObject -> {
            val keysA = a.keys().asSequence().toSet()
            val keysB = b.keys().asSequence().toSet()
            keysA == keysB && keysA.all { jsonEquals(a.get(it), b.get(it)) }
        }
        a is JSONArray && b is JSONArray ->
            a.length() == b.length() && (0 until a.length()).all { jsonEquals(a.get(it), b.get(it)) }
        a is Number && b is Number -> BigDecimal(a.toString()).compareTo(BigDecimal(b.toString())) == 0
        a is String && b is String -> a == b
        a is Boolean && b is Boolean -> a == b
        else -> a == JSONObject.NULL && b == JSONObject.NULL
    }
}
