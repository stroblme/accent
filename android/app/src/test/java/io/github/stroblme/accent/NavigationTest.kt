package io.github.stroblme.accent

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.ui.unit.IntSize
import io.github.stroblme.accent.ffi.Comment
import io.github.stroblme.accent.ffi.LinkTarget
import io.github.stroblme.accent.ffi.PageSize
import io.github.stroblme.accent.ffi.PdfLink
import io.github.stroblme.accent.ffi.PdfLinkBox
import io.github.stroblme.accent.ffi.Point
import io.github.stroblme.accent.ffi.Rect
import io.github.stroblme.accent.ui.Mark
import io.github.stroblme.accent.ui.Pagination
import io.github.stroblme.accent.ui.commentsAt
import io.github.stroblme.accent.ui.hit
import io.github.stroblme.accent.ui.markAt
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** PDF jump, page hit-test, and link coordinates across zoom levels. */
class NavigationTest {
    /** Five A4 pages with 8 px gaps at 1080 px fit width. */
    private val pages = Pagination(List(5) { PageSize(595f, 842f) }, gap = 8f)
    private val width = 1080

    /** A jump keeps the destination page fixed and scales its offset with zoom. */
    @Test
    fun `a jump lands in the same place whatever the zoom`() {
        val (row, into) = pages.to(2, 100f, width, 1f)
        assertEquals(2, row)
        // 100 pt at 1080/595 px per point.
        assertEquals(182f, into.toFloat(), 1f)

        val (deep, deepInto) = pages.to(2, 100f, width, 8f)
        assertEquals(2, deep)
        assertEquals(1452f, deepInto.toFloat(), 2f)
    }

    @Test
    fun `a bookmark at the top of a page lands at the top of its row`() {
        assertEquals(0, pages.to(0, 0f, width, 1f).first)
        assertEquals(0, pages.to(0, 0f, width, 1f).second)
    }

    /**
     * The column keeps a bar's height of room above its first page and its position names the
     * pixel where that room ends, which is where a jump lands and a place is kept.
     */
    @Test
    fun `the room above the first page lies between the screen's top and the position`() {
        val room = 150f
        assertEquals(-room, pages.above(LazyListState(), width, 1f, room), 0f)
        assertEquals(0 to 0, pages.scrolled(-room, width, 1f, room))
        // No more room than there is: a pull past it stops at the top.
        assertEquals(0 to 0, pages.scrolled(-2 * room, width, 1f, room))
        val list = LazyListState(firstVisibleItemIndex = 2, firstVisibleItemScrollOffset = 182)
        assertEquals(2 to 182, pages.scrolled(pages.above(list, width, 1f, room), width, 1f, room))
        val (page, top) = pages.here(list, width, 1f)
        assertEquals(2 to 182, pages.to(page, top, width, 1f))
    }

    /** Back restores a paper position even after zoom changes at the destination. */
    @Test
    fun `a place left at one zoom is found again at another`() {
        val (page, top) = pages.place(pages.top(2, width, 1f) + 182f, width, 1f)
        assertEquals(2, page)
        assertEquals(100f, top, 1f)

        val (row, into) = pages.to(page, top, width, 8f)
        assertEquals(2, row)
        // The column counts whole pixels, and half of one at fit width is four at 8×.
        assertEquals(1452f, into.toFloat(), 5f)
    }

    /** A destination past its page end falls through to the following page. */
    @Test
    fun `a destination past the end of a page falls onto the next`() {
        assertEquals(1, pages.to(0, 900f, width, 1f).first)
    }

    /** Undo pan and scroll to map a screen tap into the page column. */
    @Test
    fun `a tap on a page comes back in the page's own points`() {
        val land = pages.on(540f, 764f, width, 1f)!!
        assertEquals(0, land.page)
        // Half the width of the column is half the width of the paper, whatever the zoom.
        assertEquals(297.5f, land.point.x, 0.01f)
        assertEquals(420.91f, land.point.y, 0.01f)
        assertEquals(1080f / 595f, land.scale, 0.001f)
    }

    /** Gaps and space past the last page hit no page. */
    @Test
    fun `a tap that missed every page is on none of them`() {
        val row = pages.top(1, width, 1f)
        assertNull(pages.on(540f, row - 4f, width, 1f))
        assertNull(pages.on(540f, pages.top(4, width, 1f) + 99_000f, width, 1f))
        assertNull(pages.on(540f, -1f, width, 1f))
    }

    /** The same paper point maps to the same page coordinates at every zoom. */
    @Test
    fun `the same point on the paper reads the same at any zoom`() {
        for (zoom in listOf(1f, 8f)) {
            val scale = width * zoom / 595f
            val y = pages.top(2, width, zoom) + 100f * scale
            val land = pages.on(297.5f * scale, y, width, zoom)!!
            assertEquals(2, land.page)
            assertEquals(297.5f, land.point.x, 0.05f)
            assertEquals(100f, land.point.y, 0.05f)
        }
    }

    /** Overlay placement reverses the tap mapping from page to screen. */
    @Test
    fun `a point on the paper goes to the screen and back`() {
        for (zoom in listOf(1f, 8f)) {
            val above = pages.top(2, width, zoom) + 37f
            val panX = -(width * (zoom - 1f)) / 3
            val at = pages.screen(2, 120f, 300f, above, panX, width, zoom)
            val land = pages.on(at.x - panX, at.y + above, width, zoom)!!
            assertEquals(2, land.page)
            assertEquals(120f, land.point.x, 0.05f)
            assertEquals(300f, land.point.y, 0.05f)
        }
    }

    private fun link(left: Float, top: Float, right: Float, bottom: Float, to: LinkTarget) =
        PdfLinkBox(Rect(left, top, right, bottom), to)

    @Test
    fun `a tap inside a link follows it`() {
        val links = listOf(link(100f, 200f, 300f, 220f, LinkTarget.Page(4u, 50f)))
        assertEquals(links[0], hit(links, Point(200f, 210f), slop = 0f))
    }

    /** A link is usually one line of text, and a fingertip is taller than one line. */
    @Test
    fun `a tap just off a thin link still follows it`() {
        val links = listOf(link(100f, 200f, 300f, 210f, LinkTarget.Uri("https://example.org")))
        assertNull(hit(links, Point(200f, 216f), slop = 0f))
        assertEquals(links[0], hit(links, Point(200f, 216f), slop = 8f))
    }

    @Test
    fun `a tap on the page and nothing else follows nothing`() {
        val links = listOf(link(100f, 200f, 300f, 220f, LinkTarget.Uri("https://example.org")))
        assertNull(hit(links, Point(400f, 210f), slop = 8f))
        assertNull(hit(links, Point(200f, 400f), slop = 8f))
        assertNull(hit(emptyList(), Point(200f, 210f), slop = 8f))
    }

    /** `/Link` boxes may overlap; the later annotation is the one drawn over the other. */
    @Test
    fun `the link on top wins where two overlap`() {
        val under = link(100f, 200f, 300f, 220f, LinkTarget.Page(1u, null))
        val over = link(150f, 200f, 250f, 220f, LinkTarget.Page(2u, null))
        assertEquals(over, hit(listOf(under, over), Point(200f, 210f), slop = 0f))
    }

    private val screen = IntSize(1080, 2000)

    @Test
    fun `a passage already in view is left where it is`() {
        val rect = Rect(100f, 300f, 200f, 312f)
        assertNull(pages.reveal(0, rect, above = 0f, panX = 0f, screen, 1f, clear = 150f))
    }

    /** Centre a jump vertically in the space below the toolbar. */
    @Test
    fun `a passage further down is brought to the middle`() {
        val rect = Rect(100f, 400f, 200f, 412f)
        val to = pages.reveal(3, rect, above = 0f, panX = 0f, screen, 1f, clear = 150f)!!
        val middle = pages.top(3, width, 1f) + 406f * (1080f / 595f)
        assertEquals((150f + 2000f) / 2, middle - to.above, 1f)
        assertEquals(0f, to.panX, 0f)
    }

    /** Pan an offscreen passage to centre at 4× without changing scroll. */
    @Test
    fun `a passage off to the side is panned to it`() {
        val scale = 4 * 1080f / 595f
        val above = pages.top(1, width, 4f) + 400f * scale - 1000f
        val rect = Rect(400f, 400f, 440f, 412f)
        val to = pages.reveal(1, rect, above, panX = 0f, screen, 4f, clear = 0f)!!
        assertEquals(540f - 420f * scale, to.panX, 1f)
        assertEquals(above, to.above, 0f)
    }

    private fun mark(src: String, vararg quads: Rect) =
        Mark(quads.toList(), PdfLink(src, 0L, 0u, listOf(0u, 0u, 0u, 5u), null))

    /** Hit either line of a highlight; when highlights overlap, open the first indexed note. */
    @Test
    fun `a tap on a highlight finds its note, the first where two overlap`() {
        val a = mark("A.md", Rect(100f, 200f, 300f, 210f), Rect(100f, 212f, 180f, 222f))
        val b = mark("B.md", Rect(150f, 200f, 250f, 210f))
        assertEquals(a, markAt(listOf(a, b), Point(200f, 205f), slop = 0f))
        assertEquals(a, markAt(listOf(a, b), Point(120f, 220f), slop = 0f))
        assertEquals(b, markAt(listOf(b, a), Point(200f, 205f), slop = 0f))
        assertNull(markAt(listOf(a, b), Point(200f, 240f), slop = 8f))
    }

    /** Show every tapped comment in page order, matching desktop behaviour. */
    @Test
    fun `a tap on comments finds every one under it`() {
        val note = Comment(listOf(Rect(150f, 60f, 170f, 80f)), "Is this right?", "Grace")
        val marked = Comment(listOf(Rect(100f, 64f, 300f, 76f)), "check this", null)
        val both = listOf(note, marked)
        assertEquals(both, commentsAt(both, Point(160f, 70f), slop = 0f))
        assertEquals(listOf(marked), commentsAt(both, Point(250f, 70f), slop = 0f))
        assertEquals(listOf(marked), commentsAt(both, Point(250f, 80f), slop = 8f))
        assertEquals(emptyList<Comment>(), commentsAt(both, Point(250f, 120f), slop = 8f))
    }
}
