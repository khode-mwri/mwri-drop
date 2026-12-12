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
 */
object MediaStorePublisher {

    private const val TAG = "MediaStorePublisher"
    private const val SUBDIR = "mwri-drop"

    fun publish(context: Context, source: File, displayName: String): Uri? {
        if (!source.exists()) {
            Log.w(TAG, "nothing to publish for $displayName")
            return null
        }

        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            publishViaMediaStore(context, source, displayName)
        } else {
            publishToAppDir(context, source, displayName)
        }
    }

    @RequiresApi(Build.VERSION_CODES.Q)
    private fun publishViaMediaStore(context: Context, source: File, displayName: String): Uri? {
        val resolver = context.contentResolver

        val values = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, displayName)
            put(MediaStore.Downloads.MIME_TYPE, "application/octet-stream")
            put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/$SUBDIR")
            put(MediaStore.Downloads.IS_PENDING, 1)
        }

        val collection = MediaStore.Downloads.EXTERNAL_CONTENT_URI
        val uri = resolver.insert(collection, values)
        if (uri == null) {
            Log.e(TAG, "MediaStore refused to create $displayName")
            return null
        }

        try {
            resolver.openOutputStream(uri)?.use { out ->
                source.inputStream().use { it.copyTo(out, DEFAULT_BUFFER_SIZE) }
            } ?: throw IllegalStateException("no output stream for $uri")

            // Clear IS_PENDING, which is what makes the file visible to other apps.
            val done = ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }
            resolver.update(uri, done, null, null)
            return uri
        } catch (e: Exception) {
            Log.e(TAG, "publishing $displayName failed", e)
            runCatching { resolver.delete(uri, null, null) }
            return null
        }
    }

    private fun publishToAppDir(context: Context, source: File, displayName: String): Uri? {
        val dir = context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: return null
        val target = File(dir, SUBDIR).apply { mkdirs() }.resolve(uniqueName(dir, displayName))
        return runCatching {
            source.copyTo(target, overwrite = false)
            Log.i(TAG, "stored at ${target.absolutePath} (pre-Android-10 fallback)")
            Uri.fromFile(target)
        }.getOrElse {
            Log.e(TAG, "could not store $displayName", it)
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
