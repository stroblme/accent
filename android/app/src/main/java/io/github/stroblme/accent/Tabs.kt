package io.github.stroblme.accent

import android.content.Context

/**
 * A file open behind the one in front, where the reader left it: a PDF at [at], a note [scroll]
 * pixels down. What Back from it returns to ([back]) is kept for as long as the app runs.
 */
data class Tab(val rel: String, val at: PdfPlace? = null, val scroll: Int = 0, val back: Back? = null)

/** How a file comes to the front, which says what becomes of the one there ([behind]). */
enum class Arrival {
    /** Opened from Browse or the start screen: a tab of its own, the front kept behind it. */
    Tab,

    /** Followed from inside the document in front, a link or a highlight: in the front's place. */
    Here,

    /** Back, or Close Tab: the front closes, and this comes in its place. */
    Closing,
}

/** The most tabs a vault keeps, the front among them; past it the one used longest ago closes. */
const val MAX_TABS = 20

/**
 * The tabs behind [rel] once it comes to the front over [front] by [how], the one used last first.
 * A tab holding [rel] already comes forward, the front going behind it, however it was asked for,
 * unless the front is closing.
 */
fun behind(tabs: List<Tab>, front: Tab?, rel: String, how: Arrival): List<Tab> {
    if (front?.rel == rel) return tabs
    val rest = tabs.filter { it.rel != rel }
    val kept = when (how) {
        Arrival.Tab -> true
        Arrival.Here -> rest.size < tabs.size
        Arrival.Closing -> false
    }
    return (listOfNotNull(front?.takeIf { kept }) + rest).take(MAX_TABS - 1)
}

/**
 * [tabs] one to a line: the path, a PDF's page, top, zoom and pan, and a note's scroll, split by
 * tab characters, the place left empty for a note. `toString`, so a comma locale writes no `1,5`.
 */
fun encodeTabs(tabs: List<Tab>): String = tabs.joinToString("\n") { tab ->
    val at = tab.at
    listOf(tab.rel, at?.page, at?.top, at?.zoom, at?.panX, tab.scroll)
        .joinToString("\t") { it?.toString().orEmpty() }
}

/** The tabs [encodeTabs] wrote, a line it did not write skipped. */
fun decodeTabs(text: String): List<Tab> = text.lines().mapNotNull { line ->
    val field = line.split('\t')
    val scroll = field.getOrNull(5)?.toIntOrNull()
    if (field.size != 6 || field[0].isEmpty() || scroll == null) return@mapNotNull null
    if (field[1].isEmpty()) return@mapNotNull Tab(field[0], scroll = scroll)
    val page = field[1].toIntOrNull() ?: return@mapNotNull null
    val (top, zoom, panX) = field.subList(2, 5).map { it.toFloatOrNull() ?: return@mapNotNull null }
    Tab(field[0], PdfPlace(page, top, zoom, panX), scroll)
}.take(MAX_TABS)

/** Each vault's tabs by its root, kept on the phone, as [FileOrders] keeps its sort. */
class TabStore(context: Context) {
    private val prefs = context.getSharedPreferences("tabs", Context.MODE_PRIVATE)

    /** The tabs [root] was left with, the front first. */
    fun of(root: String): List<Tab> = decodeTabs(prefs.getString(root, null).orEmpty())

    fun keep(root: String, tabs: List<Tab>) {
        prefs.edit().putString(root, encodeTabs(tabs)).apply()
    }
}
