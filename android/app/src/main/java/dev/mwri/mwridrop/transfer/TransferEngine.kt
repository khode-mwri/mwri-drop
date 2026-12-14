package dev.mwri.mwridrop.transfer

import android.content.Context
import android.util.Log
import dev.mwri.mwridrop.saf.SafSource
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.mwri_drop_ffi.DropClient
import uniffi.mwri_drop_ffi.ProgressListener
import uniffi.mwri_drop_ffi.ProgressUpdate
import java.io.File

/**
 * The only place the app talks to the Rust core.
 *
 * Everything protocol-shaped — framing, chunking, hashing, resume, path
 * sanitising — happens inside `mwri_drop_ffi`; this file only translates
 * Android concepts (SAF documents, MediaStore, app storage) into the core's
 * terms and back.
 */
object TransferEngine {

    private const val TAG = "TransferEngine"

    private val client: DropClient by lazy { DropClient() }

    fun version(): String = client.version()

    fun qrAscii(payload: String): String? =
        runCatching { client.qrAscii(payload) }.getOrNull()

    fun qrPayload(address: String, code: String): String? =
        runCatching { client.qrPayload(address, code) }.getOrNull()

    /** Discover receivers. Blocking; already called off the main thread. */
    fun discover(timeoutMs: Long = 4000): List<String> =
        runCatching { client.discover(timeoutMs.toULong()) }.getOrElse {
            Log.w(TAG, "discovery failed: ${it.message}")
            emptyList()
        }

    /**
     * Send SAF documents to a receiver.
     *
     * @param onProgress `(bytesDone, bytesTotal)` on a background thread.
     */
    suspend fun send(
        context: Context,
        address: String,
        code: String,
        uriStrings: List<String>,
        onProgress: (Long, Long) -> Unit,
    ) = withContext(Dispatchers.IO) {
        val sources = uriStrings.map { raw ->
            val uri = android.net.Uri.parse(raw)
            val name = SafSource.displayName(context, uri)
            SafSource(context, uri, name)
        }

        // `SourceFileProvider::size` is a *non-fallible* method on the Rust side
        // (`fn size(&self) -> u64`), so a Kotlin throw is reported to the core as
        // an unexpected callback error and the core panics; with `panic = "abort"`
        // that is a process kill, not an exception the UI could catch. Anything
        // the provider cannot size is therefore rejected here, before a single
        // provider crosses the FFI boundary.
        //
        // The same check exists inside [SafSource.size] as a defensive `require`.
        // It is written twice on purpose: this copy is the one that makes the
        // failure legible, and that copy is the one that stops a future caller
        // who bypasses this path from aborting the process.
        val unsized = sources.filter { it.resolvedSize < 0 }.map { it.relPath() }
        if (unsized.isNotEmpty()) {
            throw IllegalStateException(
                "cannot send ${unsized.joinToString(", ")}: this device reports no size " +
                    "for those files, and the transfer needs the size up front. " +
                    "Open them through the system file picker instead.",
            )
        }

        val listener = object : ProgressListener {
            override fun onProgress(update: ProgressUpdate) {
                onProgress(update.bytesDone.toLong(), update.bytesTotal.toLong())
            }
        }

        try {
            val summary = client.send(
                address = address,
                code = code,
                files = sources,
                streams = 4u.toUShort(),
                listener = listener,
            )
            Log.i(TAG, "sent ${summary.bytes} bytes in ${summary.files.size} files")
        } catch (e: Exception) {
            Log.e(TAG, "send failed", e)
            throw e
        }
    }

    /**
     * Receive one transfer, then publish the result into MediaStore.
     *
     * The core writes into an app-owned directory so that atomic rename and
     * the sidecar resume manifest work on a real filesystem; MediaStore has no
     * rename. Files are then inserted into `Downloads/mwri-drop` and the
     * staging copy is removed — but only once *every* file is safely published,
     * because until then the staging copy is the only copy that exists.
     */
    suspend fun receive(
        context: Context,
        port: Int,
        code: String,
        onProgress: (Long, Long) -> Unit,
    ) = withContext(Dispatchers.IO) {
        val staging = File(context.filesDir, "incoming").apply {
            deleteRecursively()
            mkdirs()
        }

        val listener = object : ProgressListener {
            override fun onProgress(update: ProgressUpdate) {
                onProgress(update.bytesDone.toLong(), update.bytesTotal.toLong())
            }
        }

        val received = try {
            client.receive(
                port = port.toUShort(),
                outDir = staging.absolutePath,
                code = code,
                streams = 4u.toUShort(),
                autoAccept = true,
                listener = listener,
            )
        } catch (e: Exception) {
            Log.e(TAG, "receive failed", e)
            throw e
        }

        // Publish each file. A publish that returns null means nothing was
        // written to Downloads, and the staging copy is all the user has.
        val failed = received.mapNotNull { file ->
            val published = MediaStorePublisher.publish(
                context,
                File(file.finalPath),
                file.relPath,
            )
            if (published == null) file.relPath else null
        }

        if (failed.isNotEmpty()) {
            throw IllegalStateException(
                "received ${received.size} file(s), but ${failed.size} could not be " +
                    "published to Downloads: ${failed.joinToString(", ")}. The received " +
                    "copies are kept in ${staging.absolutePath} and are cleared at the " +
                    "start of the next transfer.",
            )
        }

        // Everything is visible in Downloads, so the staging copy can go.
        staging.deleteRecursively()

        Log.i(TAG, "received ${received.size} files")
    }
}
