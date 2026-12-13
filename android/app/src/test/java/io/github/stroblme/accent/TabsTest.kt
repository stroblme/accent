package io.github.stroblme.accent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** What makes a tab, what Back closes, and how the tabs are written down (MOBILE_DESIGN.md, Tabs). */
class TabsTest {
    private val a = Tab("a.md", scroll = 640)
    private val b = Tab("Papers/b.pdf", at = PdfPlace(4, 120f, 2f, -300f))
    private val c = Tab("c.md")

    @Test
    fun `a file opened from Browse is a tab of its own`() {
        assertEquals(listOf(a, c), behind(listOf(c), a, "d.md", Arrival.Tab))
        assertEquals("over a blank page", listOf(c), behind(listOf(c), null, "d.md", Arrival.Tab))
    }

    @Test
    fun `a link followed from the front takes its place`() {
        assertEquals(listOf(c), behind(listOf(c), a, "d.md", Arrival.Here))
    }

    @Test
    fun `a file a tab holds comes forward and the front goes behind`() {
        assertEquals(listOf(a, c), behind(listOf(b, c), a, b.rel, Arrival.Here))
        assertEquals(listOf(a, c), behind(listOf(b, c), a, b.rel, Arrival.Tab))
    }

    @Test
    fun `back drops the front even for a file a tab holds`() {
        assertEquals(listOf(c), behind(listOf(b, c), a, b.rel, Arrival.Closing))
    }

    @Test
    fun `the front opened again stays where it is`() {
        assertEquals(listOf(c), behind(listOf(c), a, a.rel, Arrival.Tab))
    }

    @Test
    fun `past the limit the tab used longest ago closes`() {
        val tabs = (1 until MAX_TABS).map { Tab("$it.md") }
        val after = behind(tabs, a, "new.md", Arrival.Tab)
        assertEquals(MAX_TABS - 1, after.size)
        assertEquals(listOf(a) + tabs.dropLast(1), after)
    }

    @Test
    fun `the front leaves as a tab where the reader is in it`() {
        val back = Back.File("from.md", scroll = 80)
        val state = VaultState(doc = Open("a.md", back = back), tabs = listOf(c))
        val opened = state.opened(Open("d.md"), Arrival.Tab, Back.File("a.md", scroll = 640))
        assertEquals(listOf(Tab("a.md", scroll = 640, back = back), c), opened.tabs)
        assertEquals(2, state.tabCount)

        val elsewhere = state.opened(Open("d.md"), Arrival.Tab, Back.File("other.md", scroll = 9))
        assertEquals("a place said of another file", Tab("a.md", back = back), elsewhere.tabs[0])
    }

    @Test
    fun `a new tab is a blank page with the front behind it`() {
        val state = VaultState(doc = Open("a.md"), tabs = listOf(c)).blank(null)
        assertNull(state.doc)
        assertEquals(listOf(Tab("a.md"), c), state.tabs)
        assertEquals(2, state.tabCount)
    }

    @Test
    fun `back to a highlight's PDF takes it off the tabs`() {
        val pdf = OpenPdf(b.rel, "/vault/${b.rel}", b.at)
        val state = VaultState(doc = Open("a.md", back = Back.Pdf(pdf)), tabs = listOf(b, c))
        assertEquals(listOf(c), state.closed().tabs)
    }

    @Test
    fun `a file that cannot be shown leaves no tab and no way back to it`() {
        val note = Open("a.md", back = Back.File(c.rel, scroll = 80))
        val state = VaultState(doc = note, tabs = listOf(b, c)).lost(c.rel)
        assertEquals(listOf(b), state.tabs)
        assertNull("the next Back closes the tab", state.doc?.back)
        val other = VaultState(doc = note, tabs = listOf(b, c)).lost(b.rel)
        assertEquals("a way back elsewhere stays", note, other.doc)
    }

    @Test
    fun `the front goes with its file unless it holds edits not yet written`() {
        val state = VaultState(doc = Open("a.md", text = "saved"), tabs = listOf(c))
        assertTrue(state.frontGone(setOf("a.md"), "saved"))
        assertFalse("typed edits keep it", state.frontGone(setOf("a.md"), "saved, then typed"))
        assertFalse("its file is still there", state.frontGone(setOf(c.rel), "saved"))
        val pdf = VaultState(doc = OpenPdf(b.rel, "/vault/${b.rel}"))
        assertTrue("a PDF has no edits to keep", pdf.frontGone(setOf(b.rel), ""))
    }

    @Test
    fun `tabs are written down and read back`() {
        val selected = b.copy(at = b.at?.copy(selection = listOf(1u, 2u)))
        val tabs = listOf(a, selected, c.copy(back = Back.File("x.md")))
        // Neither the passage selected nor the way back is kept.
        assertEquals(listOf(a, b, c), decodeTabs(encodeTabs(tabs)))
        assertEquals(listOf(a), decodeTabs("not a tab\n" + encodeTabs(listOf(a)) + "\nx\t1\t\t\t\t0"))
        assertEquals(emptyList<Tab>(), decodeTabs(""))
    }
}
