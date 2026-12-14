package dev.mwri.mwridrop.saf

import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import android.util.Log
import uniffi.mwri_drop_ffi.FfiException
import uniffi.mwri_drop_ffi.SourceFileProvider

/**
 * A file the user picked through the Storage Access Framework, exposed to the
 * Rust core as a byte range reader.
 *
 * Everything here comes from the content provider: the display name, the size
 * and the bytes. The app never assumes a filesystem path exists, because for
 * `content://` URIs it usually does not — the document may live in Drive, in a
 * zip, or behind a provider that streams it.
 *
 * A provider is allowed to report an *unknown* size (returning null). The core
 * needs a size up front to build the manifest, so such a document is rejected
 * with a clear message rather than being silently mis-sized.
 */
class SafSource(
    private val context: Context,
    val uri: Uri,
    private val documentName: String,
) : SourceFileProvider {

    private val resolver: ContentResolver = context.contentResolver

    /** Size in bytes, resolved once from the provider; -1 when unknown. */
    val resolvedSize: Long = querySize()

    private fun querySize(): Long {
        val projection = arrayOf(OpenableColumns.SIZE, OpenableColumns.DISPLAY_NAME)
        resolver.query(uri, projection, null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) {
                val sizeIndex = cursor.getColumnIndex(OpenableColumns.SIZE)
                if (sizeIndex >= 0 && !cursor.isNull(sizeIndex)) {
                    return cursor.getLong(sizeIndex)
                }
            }
        }
        return -1L
    }

    // The generated UniFFI interface declares these as functions, not
    // properties - matching it exactly is what lets the Kotlin build resolve.
    override fun relPath(): String = documentName

    /**
     * The size the core needs up front.
     *
     * This method is *not* fallible across the FFI boundary — the Rust trait
     * declares `fn size(&self) -> u64`, no `Result` — so a throw here is turned
     * into an unexpected callback error and the core panics; built with
     * `panic = "abort"` that is a process kill, not something the UI can catch.
     *
     * Callers must therefore reject a document whose [resolvedSize] is negative
     * *before* handing it to the core: `TransferEngine.send` does exactly that,
     * and the `require` below only guards a caller that bypasses it. If it ever
     * fires, the check above was skipped — the process is going down either way,
     * but the message at least says why.
     */
    override fun size(): ULong {
        require(resolvedSize >= 0) {
            "provider reports no size for $documentName; choose the file through the system picker instead"
        }
        return resolvedSize.toULong()
    }

    override fun mtimeUnixNanos(): Long? = null

    override fun readRange(offset: ULong, len: ULong): ByteArray {
        val start = offset.toLong()
        val want = len.toInt()
        val out = ByteArray(want)

        try {
            val pfd = resolver.openFileDescriptor(uri, "r")
                ?: throw IllegalStateException("provider returned no file descriptor for $uri")
            pfd.use {
                java.io.FileInputStream(it.fileDescriptor).use { input ->
                    val channel = input.channel
                    channel.position(start)
                    var read = 0
                    while (read < want) {
                        val n = channel.read(java.nio.ByteBuffer.wrap(out, read, want - read))
                        if (n <= 0) {
                            throw IllegalStateException(
                                "short read at offset $start: wanted $want, got $read",
                            )
                        }
                        read += n
                    }
                }
            }
        } catch (e: Exception) {
            Log.e(TAG, "readRange failed for $uri at $start+$want", e)
            throw FfiException.Failure("read failed: ${e.message}")
        }
        return out
    }

    companion object {
        private const val TAG = "SafSource"

        /** Best-effort display name for a picked document. */
        fun displayName(context: Context, uri: Uri): String {
            val projection = arrayOf(OpenableColumns.DISPLAY_NAME)
            context.contentResolver.query(uri, projection, null, null, null)?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (idx >= 0) {
                        cursor.getString(idx)?.let { return it }
                    }
                }
            }
            return uri.lastPathSegment?.substringAfterLast('/') ?: "file"
        }
    }
}
