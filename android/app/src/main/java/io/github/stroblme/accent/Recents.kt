package io.github.stroblme.accent

import android.content.Context
import android.content.Intent
import android.net.Uri

/** Persist recent vaults, notes, and commands separately from desktop window session state. */
class Recents(private val context: Context) {
    private val prefs = context.getSharedPreferences("recents", Context.MODE_PRIVATE)

    fun list(of: Kind): List<String> =
        prefs.getString(of.key, "").orEmpty().split('\n').filter { it.isNotEmpty() }

    /** Move [value] to the front, keeping the list to [Kind.cap]. */
    fun touch(of: Kind, value: String) = touch(of, listOf(value))

    /** Move [values] to the front in one write, the last of them first ([fronted]). */
    fun touch(of: Kind, values: List<String>) {
        val was = list(of)
        val now = fronted(was, values, of.cap)
        prefs.edit().putString(of.key, now.joinToString("\n")).apply()
        if (of == Kind.Opened) release(was - now.toSet())
    }

    /** Take [value] off the list, as when what it names has gone. */
    fun drop(of: Kind, value: String) {
        prefs.edit().putString(of.key, (list(of) - value).joinToString("\n")).apply()
        if (of == Kind.Opened) release(listOf(value))
    }

    /** Let go of the grants the files that left [Kind.Opened] were kept by ([reopenable]). */
    private fun release(gone: List<String>) = gone.filter { it.startsWith("content:") }.forEach {
        val modes = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
        runCatching { context.contentResolver.releasePersistableUriPermission(Uri.parse(it), modes) }
    }

    /** Return recency ranks for [haystacks] used by the switcher. */
    fun ranks(of: Kind, haystacks: List<String>): List<UInt?> {
        val order = list(of).withIndex().associate { (i, v) -> v to i.toUInt() }
        return haystacks.map { order[it] }
    }

    enum class Kind(val key: String, val cap: Int) {
        /**
         * Vaults and the PDFs opened from other apps in one list, so the welcome screen orders
         * them by when each was last used ([isVault] tells them apart). Kept under the key the
         * vaults alone had.
         */
        Opened("vaults", 10),
        Notes("notes", 50),
        Commands("commands", 20),
    }
}

/** [list] with each of [values] moved to its front in turn, so the last is first, kept to [cap]. */
internal fun fronted(list: List<String>, values: List<String>, cap: Int): List<String> =
    (values.asReversed() + list).distinct().take(cap)

/** Whether an entry of [Recents.Kind.Opened] is a vault, kept by its path, or a file, by its URI. */
internal fun isVault(entry: String): Boolean = entry.startsWith('/')
