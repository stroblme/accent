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
        assertTrue(read, "padding-top: 57px;" in read)
        val printed = page("<h1>Title</h1>", Color.Black, Color.White, Color.Blue)
        assertTrue(printed, "padding-top: 0px;" in printed)
    }
}
