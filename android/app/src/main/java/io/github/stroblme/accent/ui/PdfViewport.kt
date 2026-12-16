package io.github.stroblme.accent.ui

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.MutableFloatState
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.Stable
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.unit.IntSize
import io.github.stroblme.accent.PdfPlace
import io.github.stroblme.accent.ffi.Rect

/**
 * Where a PDF's column of pages is on screen: the screen's size, the zoom, the pan, a pinch the
 * fingers have not lifted yet, and the jumps Back retraces, worked out by the zoom-aware
 * [Pagination]. All of it is snapshot state, since the tap and the gestures over the pages capture
 * the holder once and read it again at every event.
 */
@Stable
internal class Viewport(
    private val pages: Pagination,
    private val list: LazyListState,
    /** The room the column keeps above its first page, the bar's height. */
    private val room: State<Float>,
    size: MutableState<IntSize>,
    zoom: MutableFloatState,
    panX: MutableFloatState,
    live: MutableFloatState,
    pivot: MutableState<Offset>,
    shift: MutableState<Offset>,
) {
    /** The pages' box on screen. */
    var size by size
    var zoom by zoom

    /** How far the pages are pushed sideways: 0 at fit width, negative once they are wider. */
    var panX by panX

    /** How much further apart the fingers have got since the pinch began; 1 while none is on. */
    var live by live

    /** Where they were between them when it began, and how far they have moved since. */
    var pivot by pivot
    var shift by shift

    /** Back stack of page positions in points, independent of zoom. */
    val back = mutableStateListOf<Pair<Int, Float>>()

    /** How much of the document is above the top of the screen, in pixels ([Pagination.above]). */
    fun above(): Float = pages.above(list, size.width, zoom, room.value)

    /** The page, and the points down it, at the column's position ([Pagination.here]). */
    fun here(): Pair<Int, Float> = pages.here(list, size.width, zoom)

    /** Where the reader is: [here], the zoom and the pan. */
    fun place(): PdfPlace = here().let { (page, top) -> PdfPlace(page, top, zoom, panX) }

    /** Where a point on the screen falls on the pages, or null in the gap between two. */
    fun land(at: Offset): Landing? = pages.on(at.x - panX, at.y + above(), size.width, zoom)

    /** Where point [x], [y] of page [index] is on screen, [above] pixels of it scrolled away. */
    fun screen(index: Int, x: Float, y: Float, above: Float): Offset =
        pages.screen(index, x, y, above, panX, size.width, zoom)

    /**
     * Scroll [top] points down page [index] to where the room above the first page ends, a bar's
     * height down the screen and so below the bar, using zoom-aware [Pagination].
     */
    fun goTo(index: Int, top: Float) {
        val (row, into) = pages.to(index, top, size.width, zoom)
        list.requestScrollToItem(row, into)
    }

    /**
     * Perform [goTo] and record the previous position for Back; ordinary scrolling adds no history.
     */
    fun jump(index: Int, top: Float) {
        back += here()
        goTo(index, top)
    }

    /** Back: to where the last jump left from. */
    fun retrace() {
        val (page, top) = back.removeAt(back.lastIndex)
        goTo(page, top)
    }

    /**
     * Bring [rect] on page [index] below a bar [clear] pixels high if needed; [jumped] records Back
     * history.
     */
    fun show(index: Int, rect: Rect, clear: Float, jumped: Boolean = false) {
        val above = above()
        val to = pages.reveal(index, rect, above, panX, size, zoom, clear) ?: return
        if (jumped) back += here()
        panX = to.panX
        val (row, into) = pages.scrolled(to.above, size.width, zoom, room.value)
        list.requestScrollToItem(row, into)
    }

    /** One finger moved by [pan]: the column scrolls and the pages slide, both at once. */
    fun drag(pan: Offset) {
        list.dispatchRawDelta(-pan.y)
        slide(pan.x)
    }

    /** The pages pushed [dx] sideways, as far as they are wider than the screen. */
    fun slide(dx: Float) {
        panX = holdXAt(panX + dx, size.width, zoom)
    }

    /**
     * Two fingers moved by [pan] about [centroid] and spread by [step]: the layer below carries all
     * of it until they are lifted, from where they were before the event that [began] the pinch.
     */
    fun pinch(centroid: Offset, pan: Offset, step: Float, maxZoom: Float, began: Boolean) {
        if (began) pivot = centroid - pan
        live = (live * step).coerceIn(MIN_ZOOM / zoom, maxZoom / zoom)
        shift += pan
    }

    /** Take what the fingers did to the layer and lay the column out that way. */
    fun commit(maxZoom: Float) {
        val to = pages.released(above(), panX, pivot, shift, live, size.width, zoom, maxZoom)
        zoom = to.zoom
        panX = to.panX
        val (page, into) = pages.scrolled(to.above, size.width, zoom, room.value)
        list.requestScrollToItem(page, into)
        live = 1f
        shift = Offset.Zero
    }
}

/**
 * The [Viewport] over [pages]. The screen's size, the zoom, the pan and a pinch are remembered
 * here, apart from the holder: they stay as they are for another document, while the holder, and
 * the jumps back it keeps, go with the document's [pages].
 */
@Composable
internal fun rememberViewport(
    pages: Pagination,
    list: LazyListState,
    room: State<Float>,
): Viewport {
    val size = remember { mutableStateOf(IntSize.Zero) }
    val zoom = remember { mutableFloatStateOf(1f) }
    val panX = remember { mutableFloatStateOf(0f) }
    val live = remember { mutableFloatStateOf(1f) }
    val pivot = remember { mutableStateOf(Offset.Zero) }
    val shift = remember { mutableStateOf(Offset.Zero) }
    return remember(pages) { Viewport(pages, list, room, size, zoom, panX, live, pivot, shift) }
}
