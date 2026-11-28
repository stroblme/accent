package io.github.stroblme.accent

import android.content.ContentResolver
import android.content.ContentUris
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Environment
import android.provider.DocumentsContract
import android.provider.MediaStore
import java.io.File

/**
 * What a PDF opened from another app at [uri] is remembered by, so Recent can open it again: its
 * own path where all-files access reaches it, else [uri] under a grant the sending app let this
 * one keep ([flags] are its intent's), else nothing.
 */
fun reopenable(context: Context, uri: Uri, flags: Int): String? {
    filePath(context, uri)?.let(::File)?.takeIf { it.canRead() }?.let { return Uri.fromFile(it).toString() }
    if (uri.scheme != ContentResolver.SCHEME_CONTENT) return null
    val resolver = context.contentResolver
    if (flags and Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION != 0) runCatching {
        val modes = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
        resolver.takePersistableUriPermission(uri, flags and modes)
    }
    return uri.toString().takeIf { resolver.persistedUriPermissions.any { it.uri == uri && it.isReadPermission } }
}

/**
 * The file on this device that [uri] names, where its form says which one or the system's own
 * providers do: shared storage, Downloads and MediaStore. Any other app's path is not taken.
 */
private fun filePath(context: Context, uri: Uri): String? {
    if (uri.scheme == ContentResolver.SCHEME_FILE) return uri.path
    if (uri.scheme != ContentResolver.SCHEME_CONTENT) return null
    if (uri.authority == MediaStore.AUTHORITY || uri.authority == "downloads") return dataPath(context, uri)
    // By the URI's shape rather than by asking which apps provide documents, which this app may
    // not be let see.
    val id = runCatching { DocumentsContract.getDocumentId(uri) }.getOrNull() ?: return null
    val primary = Environment.getExternalStorageDirectory().absolutePath
    documentPath(uri.authority, id, primary)?.let { return it }
    // Downloads names a file MediaStore holds by the number of its row there.
    if (uri.authority != DOWNLOADS) return null
    val row = id.removePrefix("msf:").takeIf { it != id }?.toLongOrNull() ?: return null
    return dataPath(context, ContentUris.withAppendedId(MediaStore.Files.getContentUri("external"), row))
}

/** The path a provider such as MediaStore keeps in a file's `_data` column, if it gives one. */
@Suppress("DEPRECATION")
private fun dataPath(context: Context, uri: Uri): String? = runCatching {
    val data = MediaStore.MediaColumns.DATA
    context.contentResolver.query(uri, arrayOf(data), null, null, null)?.use { cursor ->
        val at = cursor.getColumnIndex(data)
        if (at >= 0 && cursor.moveToFirst()) cursor.getString(at) else null
    }
}.getOrNull()

/**
 * The path a document's [id] spells out for the provider at [authority]: a volume and the path in
 * it for shared storage ([volumePath]), and Downloads' `raw:` ids. Null for any other.
 */
internal fun documentPath(authority: String?, id: String, primary: String): String? = when (authority) {
    "com.android.externalstorage.documents" -> volumePath(id, primary)
    DOWNLOADS -> id.removePrefix("raw:").takeIf { it != id }
    else -> null
}

/** The documents provider of the system's Downloads. */
private const val DOWNLOADS = "com.android.providers.downloads.documents"

/** The path a `volume:path` document id names, `primary` being shared storage at [primary]. */
internal fun volumePath(id: String, primary: String): String {
    val (volume, rest) = id.split(':', limit = 2).let { it[0] to it.getOrElse(1) { "" } }
    val root = if (volume == "primary") primary else "/storage/$volume"
    return if (rest.isEmpty()) root else "$root/$rest"
}
