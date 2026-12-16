package io.github.stroblme.accent.ui

import android.graphics.Rect as AndroidRect
import androidx.compose.animation.core.Animatable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.isSpecified
import androidx.compose.ui.geometry.lerp
import androidx.compose.ui.unit.Density
import io.github.stroblme.accent.PdfModel
import io.github.stroblme.accent.ffi.Glyph
import io.github.stroblme.accent.ffi.Point
import io.github.stroblme.accent.ffi.Rect
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlin.math.abs

/*
 * The text on a PDF's pages, as a selection sees it: runs of glyphs in the order pdfium reads
 * them, which is also the order the core's selection links count in. Plain arithmetic over the
 * core's glyphs, so it is tested without a device, and the [TextSelection] a reader makes on it.
 */

/** Selection endpoint at [glyph] on [page]. */
internal data class Caret(val page: Int, val glyph: Int) : Comparable<Caret> {
    override fun compareTo(other: Caret) = compareValuesBy(this, other, Caret::page, Caret::glyph)
}

/** Glyph run from [from] through [to], in document order. */
internal data class Selection(val from: Caret, val to: Caret) {
    companion object {
        /** Order two selection endpoints into a glyph run. */
        fun between(a: Caret, b: Caret) = if (a <= b) Selection(a, b) else Selection(b, a)
    }
}

/** Selected glyphs, boxes, and text on one page, from [start] up to [end]. */
internal data class Piece(
    val page: Int,
    val start: Int,
    val end: Int,
    val boxes: List<Rect>,
    val text: String,
)

/** Return selected glyphs per page, or `null` while a spanned page has no glyph data. */
internal fun Selection.pieces(glyphs: Map<Int, List<Glyph>>): List<Piece>? {
    val out = mutableListOf<Piece>()
    for (page in from.page..to.page) {
        val on = glyphs[page] ?: return null
        val lo = if (page == from.page) from.glyph else 0
        val hi = minOf(if (page == to.page) to.glyph else on.lastIndex, on.lastIndex)
        if (lo > hi) continue
        val picked = on.subList(lo, hi + 1)
        out += Piece(
            page,
            lo,
            hi + 1,
            // A glyph with no box of its own — a space between words — would paint as a dot.
            picked.map { it.rect }.filter { it.right > it.left && it.bottom > it.top },
            picked.joinToString("") { it.ch },
        )
    }
    return out
}

/** Smallest box containing both rectangles. */
internal fun Rect.union(other: Rect) = Rect(
    minOf(left, other.left),
    minOf(top, other.top),
    maxOf(right, other.right),
    maxOf(bottom, other.bottom),
)

/** Find match and its page-local box. */
internal data class Hit(val page: Int, val box: Rect)

/** Find matches in page order and current index [at], if selected. */
internal data class Found(val hits: List<Hit> = emptyList(), val at: Int? = null) {
    /** Add page matches in order while preserving the current match as earlier pages arrive. */
    fun plus(page: Int, boxes: List<Rect>): Found {
        if (boxes.isEmpty()) return this
        val i = hits.indexOfFirst { it.page > page }.let { if (it < 0) hits.size else it }
        val added = boxes.map { Hit(page, it) }
        val kept = at?.let { if (it >= i) it + added.size else it }
        return Found(hits.subList(0, i) + added + hits.subList(i, hits.size), kept)
    }

    /** First match on or after [page]. */
    fun from(page: Int): Int? = hits.indexOfFirst { it.page >= page }.takeIf { it >= 0 }

    /** Step forward or backward through matches, wrapping at document ends. */
    fun step(forward: Boolean): Found {
        if (hits.isEmpty()) return this
        val n = hits.size
        val next = when (val now = at) {
            null -> if (forward) 0 else n - 1
            else -> if (forward) (now + 1) % n else (now + n - 1) % n
        }
        return copy(at = next)
    }

    /**
     * Format match progress, leaving it blank during an unfinished empty search and showing "None"
     * when [done].
     */
    fun count(done: Boolean): String = when {
        hits.isEmpty() -> if (done) "None" else ""
        at == null -> "${hits.size}"
        else -> "${at + 1}/${hits.size}"
    }
}

/**
 * Find the glyph containing a point, or the nearest glyph on its line; return `null` for no text.
 */
internal fun nearest(glyphs: List<Glyph>, at: Point): Int? {
    var best: Int? = null
    var bestDistance = Float.MAX_VALUE
    for ((i, glyph) in glyphs.withIndex()) {
        val r = glyph.rect
        if (at.x in r.left..r.right && at.y in r.top..r.bottom) return i
        // Distance to the box, nothing along an axis the point already lies within.
        val dx = maxOf(r.left - at.x, 0f, at.x - r.right)
        val dy = maxOf(r.top - at.y, 0f, at.y - r.bottom)
        val distance = dx * dx + dy * dy
        if (distance < bestDistance) {
            bestDistance = distance
            best = i
        }
    }
    return best
}

/**
 * Where a loupe magnifies for the end at glyph [at] under a finger [x] across the page, both in
 * points, as the platform's text magnifier does (`Editor.obtainMagnifierShowCoordinates`): the
 * middle of the end's line, at the finger's x kept within the line, and nothing once the finger is
 * more than [reach] past it. A space is taken at the glyph before it, having no box of its own.
 */
internal fun loupeAt(glyphs: List<Glyph>, at: Int, x: Float, reach: Float): Point? {
    fun boxed(i: Int) = glyphs[i].rect.let { it.right > it.left && it.bottom > it.top }
    val end = (minOf(at, glyphs.lastIndex) downTo 0).firstOrNull(::boxed) ?: return null
    val box = glyphs[end].rect
    // The line runs on either side while the boxes share its height, past the spaces between.
    fun onLine(i: Int) = !boxed(i) || glyphs[i].rect.run { top < box.bottom && box.top < bottom }
    var lo = end
    var hi = end
    while (lo > 0 && onLine(lo - 1)) lo--
    while (hi < glyphs.lastIndex && onLine(hi + 1)) hi++
    val line = (lo..hi).filter(::boxed).map { glyphs[it].rect }
    val kept = x.coerceIn(line.minOf { it.left }, line.maxOf { it.right })
    if (abs(x - kept) > reach) return null
    return Point(kept, (box.top + box.bottom) / 2)
}

/**
 * Whether the loupe, last asked to be at [was], slides to [to] rather than going straight there:
 * onto another line, as the platform's text magnifier does (`Editor.MagnifierMotionAnimator`),
 * but not as it comes up or along a line, where it keeps to the finger.
 */
internal fun slides(was: Offset, to: Offset) = was.isSpecified && to.isSpecified && was.y != to.y

/**
 * Where a loupe sliding from [from] onto [to] is once it has gone [done] of the way: on the
 * straight line toward where the end is now, so it follows the finger along the new line meanwhile.
 */
internal fun slid(from: Offset, to: Offset, done: Float): Offset =
    if (from.isSpecified && to.isSpecified) lerp(from, to, done) else to

/** Select the alphanumeric word around glyph [at], or that glyph alone. */
internal fun wordAt(glyphs: List<Glyph>, at: Int): IntRange {
    fun letter(i: Int) = glyphs[i].ch.firstOrNull()?.isLetterOrDigit() == true
    if (!letter(at)) return at..at
    var lo = at
    var hi = at
    while (lo > 0 && letter(lo - 1)) lo--
    while (hi < glyphs.lastIndex && letter(hi + 1)) hi++
    return lo..hi
}

/** Extend the pressed word toward [caret] without dropping the original word. */
internal fun Selection.grownTo(caret: Caret): Selection = when {
    caret < from -> Selection(caret, to)
    caret > to -> Selection(from, caret)
    else -> this
}

/** Join selected text with a line break at each page boundary. */
internal fun List<Piece>.text(): String = joinToString("\n") { it.text }

/**
 * The text a reader selects on [doc]'s pages, with the menu and the loupe over it. All of it is
 * snapshot state, since the tap and the gestures over the pages capture the holder once and read
 * it again at every event.
 */
@Stable
internal class TextSelection(
    private val doc: PdfModel,
    private val scope: CoroutineScope,
    private val density: Density,
) {
    /** The glyphs of the pages a selection has needed, read once each. */
    val glyphs = mutableStateMapOf<Int, List<Glyph>>()
    var selection by mutableStateOf<Selection?>(null)
    val chosen by derivedStateOf { selection?.pieces(glyphs).orEmpty() }

    /** Pages whose glyphs are on their way, so a drag over one asks for them once. */
    private val asked = mutableSetOf<Int>()

    /** The word a long press made, which the drag after it grows from. */
    var word by mutableStateOf<Selection?>(null)

    /** Show the menu for a user selection, but delay it for a linked selection until touched. */
    var menu by mutableStateOf(false)

    /** A finger is on a handle or still growing a long press's word. */
    var dragging by mutableStateOf(false)

    /** Where the loupe magnifies in the pages' box while a finger drags an end, else nothing. */
    var loupe by mutableStateOf(Offset.Unspecified)

    /** Where the loupe last began sliding onto a line the end moved to, and how far it has got. */
    var slideFrom by mutableStateOf(Offset.Unspecified)
    val sliding = Animatable(1f)

    /** Read a page's glyphs if they are not here and not on their way. */
    private fun need(page: Int) {
        if (page in glyphs || !asked.add(page)) return
        scope.launch { glyphs[page] = doc.glyphs(page) }
    }

    fun select(to: Selection) {
        for (page in to.from.page..to.to.page) need(page)
        selection = to
    }

    /** Where a point that [land]ed on the pages falls in the text: the glyph nearest it there. */
    fun caretAt(land: Landing): Caret? {
        val on = glyphs[land.page] ?: return null.also { need(land.page) }
        return nearest(on, land.point)?.let { Caret(land.page, it) }
    }

    /** A long press that [land]ed on the pages: the word under it, once its glyphs are here. */
    fun press(land: Landing) {
        scope.launch {
            val on = glyphs[land.page] ?: doc.glyphs(land.page).also { glyphs[land.page] = it }
            val glyph = nearest(on, land.point) ?: return@launch
            val range = wordAt(on, glyph)
            word = Selection(Caret(land.page, range.first), Caret(land.page, range.last))
                .also { select(it) }
            menu = true
        }
    }

    /** Where the loupe magnifies for an end dragged to [caret] under a finger at [x]. */
    fun loupeFor(caret: Caret, x: Float, view: Viewport): Offset {
        val on = glyphs[caret.page] ?: return Offset.Unspecified
        val width = view.size.width
        val page = doc.sizes.getOrNull(caret.page) ?: return Offset.Unspecified
        val scale = width * view.zoom / page.width
        val reach = with(density) { LOUPE.width.toPx() } / 2 / scale
        val at = loupeAt(on, caret.glyph, (x - view.panX) / scale, reach)
            ?: return Offset.Unspecified
        return view.screen(caret.page, at.x, at.y, view.above())
    }

    /** Screen positions of selection handles, unavailable during a live pinch. */
    fun anchors(view: Viewport): Pair<Offset, Offset>? {
        if (view.live != 1f) return null
        val first = chosen.firstOrNull { it.boxes.isNotEmpty() } ?: return null
        val last = chosen.lastOrNull { it.boxes.isNotEmpty() } ?: return null
        val (a, b) = first.boxes.first() to last.boxes.last()
        val above = view.above()
        return view.screen(first.page, a.left, a.bottom, above) to
            view.screen(last.page, b.right, b.bottom, above)
    }

    /** Return the stationary endpoint when a handle is pressed, preferring the nearer handle. */
    fun heldAt(at: Offset, view: Viewport): Caret? {
        val (start, end) = anchors(view) ?: return null
        val now = selection ?: return null
        val r = with(density) { HANDLE.toPx() }
        val reach = with(density) { HANDLE_REACH.toPx() }
        val toStart = (at - (start + Offset(-r, r))).getDistance()
        val toEnd = (at - (end + Offset(r, r))).getDistance()
        return when {
            minOf(toStart, toEnd) > reach -> null
            toStart < toEnd -> now.to
            else -> now.from
        }
    }

    /**
     * The window rectangle the menu keeps clear of: what is on screen of the selection, below a
     * bar [clear] pixels high, in the pages' box at [origin] in the window.
     */
    fun menuAround(view: Viewport, origin: Offset, clear: Float): AndroidRect? {
        if (view.live != 1f) return null
        val above = view.above()
        var box: Rect? = null
        for (piece in chosen) for (glyph in piece.boxes) {
            val a = view.screen(piece.page, glyph.left, glyph.top, above)
            val b = view.screen(piece.page, glyph.right, glyph.bottom, above)
            val onScreen = Rect(a.x, a.y, b.x, b.y)
            box = box?.union(onScreen) ?: onScreen
        }
        val on = box ?: return null
        val left = maxOf(on.left, 0f)
        val top = maxOf(on.top, clear)
        val right = minOf(on.right, view.size.width.toFloat())
        val bottom = minOf(on.bottom, view.size.height.toFloat())
        if (left >= right || top >= bottom) return null
        return AndroidRect(
            (origin.x + left).toInt(),
            (origin.y + top).toInt(),
            (origin.x + right).toInt(),
            (origin.y + bottom).toInt(),
        )
    }

    /** [clip] the selection's text and let it go, as a copy from a text view does. */
    fun copyText(clip: (String) -> Unit) {
        chosen.text().takeIf { it.isNotEmpty() }?.let(clip)
        selection = null
    }

    /**
     * [clip] one selection link per page, naming the document [linkName], and clear the selection;
     * note links create highlights.
     */
    fun copyLinks(linkName: String, clip: (String) -> Unit) {
        val pieces = chosen
        selection = null
        scope.launch {
            val links = pieces.mapNotNull { doc.link(linkName, it.page, it.start, it.end) }
            if (links.isNotEmpty()) clip(links.joinToString("\n"))
        }
    }
}
