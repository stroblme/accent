package io.github.stroblme.accent

import android.content.ContentResolver
import android.content.ContentUris
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Environment
import android.provider.DocumentsContract
import android.provider.MediaStore
import android.provider.OpenableColumns
import java.io.File
import java.net.URI

/**
 * What a PDF opened from another app at [uri] is remembered by, so Recent can open it again: its
 * own path where all-files access reaches it, else [uri] under a grant the sending app let this
 * one keep ([flags] are its intent's), else a path spelled out inside [uri] whose file is the one
 * the sending app names ([matchedPath]), else nothing.
 */
fun reopenable(context: Context, uri: Uri, flags: Int): String? {
    filePath(context, uri)?.let(::File)?.takeIf { it.canRead() }?.let { return Uri.fromFile(it).toString() }
    if (uri.scheme != ContentResolver.SCHEME_CONTENT) return null
    val resolver = context.contentResolver
    if (flags and Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION != 0) runCatching {
        val modes = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
        resolver.takePersistableUriPermission(uri, flags and modes)
    }
    if (resolver.persistedUriPermissions.any { it.uri == uri && it.isReadPermission }) return uri.toString()
    return matchedPath(context, uri)?.let { Uri.fromFile(it).toString() }
}

/**
 * The file at one of the paths a provider's own [uri] spells out ([candidates]) that all-files
 * access reads and whose name and size are the ones the provider gives. A name alone is not
 * enough: a provider that keeps its file's size to itself has none taken.
 */
private fun matchedPath(context: Context, uri: Uri): File? {
    val (name, size) = runCatching {
        val columns = arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        context.contentResolver.query(uri, columns, null, null, null)?.use { cursor ->
            val named = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            val sized = cursor.getColumnIndex(OpenableColumns.SIZE)
            if (named < 0 || sized < 0 || !cursor.moveToFirst() || cursor.isNull(sized)) null
            else cursor.getString(named) to cursor.getLong(sized)
        }
    }.getOrNull() ?: return null
    val primary = Environment.getExternalStorageDirectory().absolutePath
    return candidates(uri.pathSegments, primary).map(::File)
        .firstOrNull { it.isFile && it.canRead() && it.name == name && it.length() == size }
}

/**
 * The paths a provider's own URI may spell out in its [segments], decoded: a segment that is a
 * whole `file://` URI or path, the rest from a `storage` segment on, and the rest after the
 * first segment from the root of the file system or of shared storage at [primary], the roots a
 * file provider's `root-path` and `external-path` name. Each is only a place to look.
 */
internal fun candidates(segments: List<String>, primary: String): List<String> {
    val whole = segments.mapNotNull { segment ->
        when {
            segment.startsWith("file://") -> runCatching { URI(segment).path }.getOrNull()
                ?: segment.removePrefix("file://")
            segment.startsWith("/") -> segment
            else -> null
        }
    }
    val storage = segments.indexOf("storage").takeIf { it >= 0 }
        ?.let { "/" + segments.drop(it).joinToString("/") }
    val rest = segments.drop(1).joinToString("/").takeIf { segments.size > 1 }
    return (whole + listOfNotNull(storage, rest?.let { "/$it" }, rest?.let { "$primary/$it" })).distinct()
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
