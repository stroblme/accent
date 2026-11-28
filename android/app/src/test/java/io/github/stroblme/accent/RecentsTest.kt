package io.github.stroblme.accent

import org.junit.Assert.assertEquals
import org.junit.Test

/** Files that appeared together count as used in their order, as the desktop's `files_used` does. */
class RecentsTest {
    @Test
    fun `the last file of a batch is the most recent`() {
        assertEquals(
            listOf("c.md", "b.md", "a.md", "old.md"),
            fronted(listOf("a.md", "old.md"), listOf("a.md", "b.md", "c.md"), 50),
        )
    }

    @Test
    fun `a batch keeps the list to its cap`() {
        assertEquals(listOf("new.md", "a.md"), fronted(listOf("a.md", "b.md"), listOf("new.md"), 2))
    }

    /** The welcome screen's Recent: vaults and files in one list, last used first, to one cap. */
    @Test
    fun `vaults and files share one list in the order they were used`() {
        val vault = "/storage/emulated/0/Notes"
        val file = "file:///storage/emulated/0/Download/paper.pdf"
        val kept = "content://com.google.android.apps.docs.storage/document/acc%3D1%3Bdoc%3D2"
        val opened = fronted(fronted(listOf(vault), listOf(file), 10), listOf(kept), 10)
        assertEquals(listOf(kept, file, vault), opened)
        assertEquals(listOf(vault, kept), fronted(opened, listOf(vault), 2))
        assertEquals(listOf(true, false, false), listOf(vault, file, kept).map(::isVault))
    }
}
