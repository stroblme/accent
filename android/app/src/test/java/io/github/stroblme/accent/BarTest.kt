package io.github.stroblme.accent

import androidx.compose.ui.graphics.Color
import io.github.stroblme.accent.ui.page
import org.junit.Assert.assertTrue
import org.junit.Test

/** A note's page starts below the bar laid over it; WebView layout needs device coverage. */
class BarTest {
    /** Padding rather than a margin, which the first heading's own margin would collapse into. */
    @Test
    fun `a note starts below its bar and paper starts at the top`() {
        val read = page("<h1>Title</h1>", Color.Black, Color.White, Color.Blue, top = 57)
        assertTrue(read, "96px; padding-top: 57px;" in read)
        val printed = page("<h1>Title</h1>", Color.Black, Color.White, Color.Blue)
        assertTrue(printed, "96px; padding-top: 0px;" in printed)
    }

    /** A link to a heading lands where the text starts, below the bar. */
    @Test
    fun `a jump to a heading lands below the bar`() {
        val read = page("<h1 id=\"title\">Title</h1>", Color.Black, Color.White, Color.Blue, top = 57)
        assertTrue(read, "scroll-padding-top: 57px;" in read)
    }
}
