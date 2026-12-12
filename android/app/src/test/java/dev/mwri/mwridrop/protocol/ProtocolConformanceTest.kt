package dev.mwri.mwridrop.protocol

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.mwri_drop_ffi.DropClient

/**
 * Wire-format conformance.
 *
 * These vectors are generated once by `tools/gen_vectors.py` and shared with
 * the Rust test suite, so this test and the desktop implementation are
 * checking the *same* bytes against the *same* decoder — the Rust core, reached
 * through UniFFI. There is no second implementation of the protocol in Kotlin,
 * which is the whole point.
 */
class ProtocolConformanceTest {

    private val client = DropClient()

    @Test
    fun everyVectorMatchesTheRustDecoder() {
        assertTrue("no vectors generated", ProtocolVectors.ALL.isNotEmpty())

        for (vector in ProtocolVectors.ALL) {
            val got = client.verifyFrameHex(vector.hex)
            if (vector.expectError != null) {
                assertEquals(
                    "vector ${vector.name} should be rejected with ${vector.expectError}",
                    vector.expectError,
                    got,
                )
            } else {
                assertNull(
                    "vector ${vector.name} should decode, but was rejected with $got",
                    got,
                )
            }
        }
    }

    @Test
    fun vectorsCoverBothAcceptanceAndRejection() {
        val rejects = ProtocolVectors.ALL.count { it.expectError != null }
        val accepts = ProtocolVectors.ALL.size - rejects
        assertTrue("expected rejection vectors", rejects >= 3)
        assertTrue("expected acceptance vectors", accepts >= 2)
    }

    @Test
    fun coreVersionIsReported() {
        assertTrue(client.version().isNotEmpty())
    }

    @Test
    fun qrPayloadRoundTrips() {
        val payload = client.qrPayload("192.168.1.5:47820", "123456")
        assertEquals("mwridrop://192.168.1.5:47820?code=123456", payload)
    }
}
