package dev.mwri.mwridrop.transfer

import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Build
import androidx.annotation.RequiresApi
import android.os.Environment
import android.provider.MediaStore
import android.util.Log
import java.io.File

/**
 * Publishes a received file into the user's Downloads folder.
 *
 * On Android 10 and newer this goes through MediaStore with
 * `RELATIVE_PATH = Download/mwri-drop`, which needs no storage permission and
 * keeps the file visible in the Files app.
 *
 * On Android 8 and 9 there is no `MediaStore.Downloads` collection, and the
 * legacy route would require WRITE_EXTERNAL_STORAGE — which this app
 * deliberately does not request. Those versions therefore keep the file in the
 * app's external files directory and say so in the UI. That is a real
 * limitation, written down rather than papered over.
 *
 * Callers pass the core's relative path (`tree/a.txt`), never a bare file name:
 * only the last component can be a `DISPLAY_NAME`, the parents become nested
 * directories. See [splitRelPath].
 */
object MediaStorePublisher {

    private const val TAG = "MediaStorePublisher"
    private const val SUBDIR = "mwri-drop"

    /**
     * Publish one received file.
     *
     * @param relPath the relative path the sender chose; may contain `/`.
     * @return the published URI, or null when nothing was published. Every
     *   failure path returns null rather than throwing, so the caller decides
     *   whether the staging copy may be deleted.
     */
    fun publish(context: Context, source: File, relPath: String): Uri? {
        if (!source.exists()) {
            Log.w(TAG, "nothing to publish for $relPath")
            return null
        }

        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            publishViaMediaStore(context, source, relPath)
        } else {
            publishToAppDir(context, source, relPath)
        }
    }

    /**
     * Split the relative path into `(displayName, subdirectory)`.
     *
     * `MediaStore.Downloads.DISPLAY_NAME` has to be a bare file name: MediaProvider
     * rejects a display name containing `/`, so `tree/a.txt` cannot be used as
     * one. The last component becomes the display name and the parents become a
     * nested directory under `Download/mwri-drop`, which keeps the structure the
     * sender chose.
     *
     * Returns null when nothing legal is left — an empty path, `.` or `..` —
     * which the caller treats as "did not publish".
     */
    private fun splitRelPath(relPath: String): Pair<String, String>? {
        // `.` and `..` are dropped rather than honoured: this is a display path,
        // not something to resolve against the filesystem.
        val parts = relPath.split('/').filter { it.isNotEmpty() && it != "." && it != ".." }
        val leaf = parts.lastOrNull() ?: return null
        return leaf to parts.dropLast(1).joinToString("/")
    }

    private fun relativePathFor(subdir: String): String =
        if (subdir.isEmpty()) {
            "${Environment.DIRECTORY_DOWNLOADS}/$SUBDIR"
        } else {
            "${Environment.DIRECTORY_DOWNLOADS}/$SUBDIR/$subdir"
        }

    @RequiresApi(Build.VERSION_CODES.Q)
    private fun publishViaMediaStore(context: Context, source: File, relPath: String): Uri? {
        val split = splitRelPath(relPath)
        if (split == null) {
            Log.e(TAG, "refusing to publish \"$relPath\": it has no usable file name")
            return null
        }
        val (displayName, subdir) = split

        val resolver = context.contentResolver

        val values = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, displayName)
            put(MediaStore.Downloads.MIME_TYPE, "application/octet-stream")
            put(MediaStore.Downloads.RELATIVE_PATH, relativePathFor(subdir))
            put(MediaStore.Downloads.IS_PENDING, 1)
        }

        val collection = MediaStore.Downloads.EXTERNAL_CONTENT_URI

        // `insert` is inside the try on purpose: MediaProvider signals a rejected
        // display name or relative path by throwing, and a rejection has to come
        // back as "not published" — not as a dead transfer after the bytes have
        // already arrived.
        var created: Uri? = null
        try {
            val uri = resolver.insert(collection, values)
                ?: throw IllegalStateException("MediaStore refused to create $displayName")
            created = uri

            resolver.openOutputStream(uri)?.use { out ->
                source.inputStream().use { it.copyTo(out, DEFAULT_BUFFER_SIZE) }
            } ?: throw IllegalStateException("no output stream for $uri")

            // Clear IS_PENDING, which is what makes the file visible to other apps.
            val done = ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }
            resolver.update(uri, done, null, null)
            return uri
        } catch (e: Exception) {
            Log.e(TAG, "publishing $relPath failed", e)
            created?.let { runCatching { resolver.delete(it, null, null) } }
            return null
        }
    }

    private fun publishToAppDir(context: Context, source: File, relPath: String): Uri? {
        val split = splitRelPath(relPath) ?: return null
        val (displayName, subdir) = split
        val root = context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: return null
        val dir = File(root, if (subdir.isEmpty()) SUBDIR else "$SUBDIR/$subdir")
            .apply { mkdirs() }
        val target = File(dir, uniqueName(dir, displayName))
        return runCatching {
            source.copyTo(target, overwrite = false)
            Log.i(TAG, "stored at ${target.absolutePath} (pre-Android-10 fallback)")
            Uri.fromFile(target)
        }.getOrElse {
            Log.e(TAG, "could not store $relPath", it)
            null
        }
    }

    /** Never overwrite: append a counter before the extension. */
    private fun uniqueName(dir: File, name: String): String {
        if (!File(dir, name).exists()) return name
        val dot = name.lastIndexOf('.')
        val stem = if (dot > 0) name.substring(0, dot) else name
        val ext = if (dot > 0) name.substring(dot) else ""
        var i = 1
        while (true) {
            val candidate = "$stem ($i)$ext"
            if (!File(dir, candidate).exists()) return candidate
            i++
        }
    }
}
