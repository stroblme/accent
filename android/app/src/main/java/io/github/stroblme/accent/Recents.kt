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
        if (of.grants) release(was - now.toSet())
    }

    /** Take [value] off the list, as when what it names has gone. */
    fun drop(of: Kind, value: String) {
        prefs.edit().putString(of.key, (list(of) - value).joinToString("\n")).apply()
        if (of.grants) release(listOf(value))
    }

    /**
     * Let go of the grants the files that left a list were kept by ([reopenable]), unless the
     * other list still holds them: a file opened again since the move is in both.
     */
    private fun release(gone: List<String>) {
        val kept = list(Kind.Vaults) + list(Kind.Files)
        val modes = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
        gone.filter { it.startsWith("content:") && it !in kept }.forEach {
            runCatching { context.contentResolver.releasePersistableUriPermission(Uri.parse(it), modes) }
        }
    }

    /** Return recency ranks for [haystacks] used by the switcher. */
    fun ranks(of: Kind, haystacks: List<String>): List<UInt?> {
        val order = list(of).withIndex().associate { (i, v) -> v to i.toUInt() }
        return haystacks.map { order[it] }
    }

    /** [grants] says whether its entries may hold a grant to let go of once they leave. */
    enum class Kind(val key: String, val cap: Int, val grants: Boolean = false) {
        /**
         * The vaults, by their paths. The PDFs opened from other apps were listed here too until
         * they moved to [Files], so an entry that is not a vault ([isVault]) is an old one of
         * theirs, skipped and let go once it leaves.
         */
        Vaults("vaults", 10, grants = true),

        /**
         * The files opened in any vault ([vaultFile]) and the PDFs opened from other apps, by
         * their URIs, in one list, so the welcome screen orders them by when each was last used.
         */
        Files("files", 10, grants = true),
        Notes("notes", 50),
        Commands("commands", 20),
    }
}

/** [list] with each of [values] moved to its front in turn, so the last is first, kept to [cap]. */
internal fun fronted(list: List<String>, values: List<String>, cap: Int): List<String> =
    (values.asReversed() + list).distinct().take(cap)

/** Whether an entry of [Recents.Kind.Vaults] is a vault, kept by its path, or an old file's URI. */
internal fun isVault(entry: String): Boolean = entry.startsWith('/')

/** The entry of [Recents.Kind.Files] for [rel] in the vault opened as [root]. */
internal fun vaultFile(root: String, rel: String): String = "$root\t$rel"

/**
 * The vault root and path in it an entry of [Recents.Kind.Files] names, or `null` for a file
 * opened from another app, which is kept by its URI.
 */
internal fun vaultFileOf(entry: String): Pair<String, String>? =
    entry.takeIf { it.startsWith('/') }?.split('\t', limit = 2)?.takeIf { it.size == 2 }
        ?.let { (root, rel) -> root to rel }
