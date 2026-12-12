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
     * staging copy is removed.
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

        // Publish each file, then clear the staging area.
        received.forEach { file ->
            MediaStorePublisher.publish(context, File(file.finalPath), file.relPath)
        }
        staging.deleteRecursively()

        Log.i(TAG, "received ${received.size} files")
    }
}
