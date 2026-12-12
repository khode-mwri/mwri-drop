package dev.mwri.mwridrop.protocol

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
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
 *
 * A JVM unit test cannot load the Android `.so`, so it needs a host build of
 * the same cdylib (CI builds one and points `jna.library.path` at it). When no
 * native library is reachable the tests are **skipped with a reason** rather
 * than passing on empty assertions — a conformance suite that silently checks
 * nothing is worse than one that is absent.
 */
class ProtocolConformanceTest {

    private val client: DropClient? = try {
        DropClient()
    } catch (t: Throwable) {
        System.err.println("mwri-drop: native library unavailable: ${t.javaClass.simpleName}: ${t.message}")
        null
    }

    @Before
    fun requireNativeLibrary() {
        assumeTrue(
            "libmwri_drop_ffi not loadable in this JVM; set MWRI_DROP_NATIVE_DIR to a host build",
            client != null,
        )
    }

    @Test
    fun everyVectorMatchesTheRustDecoder() {
        val c = client!!
        assertTrue("no vectors generated", ProtocolVectors.ALL.isNotEmpty())

        for (vector in ProtocolVectors.ALL) {
            val got = c.verifyFrameHex(vector.hex)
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
        assertTrue(client!!.version().isNotEmpty())
    }

    @Test
    fun qrPayloadRoundTrips() {
        val payload = client!!.qrPayload("192.168.1.5:47820", "123456")
        assertEquals("mwridrop://192.168.1.5:47820?code=123456", payload)
    }
}
