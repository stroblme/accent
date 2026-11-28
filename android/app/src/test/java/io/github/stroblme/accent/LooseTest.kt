package io.github.stroblme.accent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** A PDF from another app is remembered by the path its document id spells out, where one does. */
class LooseTest {
    private val primary = "/storage/emulated/0"

    @Test
    fun `shared storage and a removable volume name their path`() {
        val storage = "com.android.externalstorage.documents"
        assertEquals("$primary/Download/a.pdf", documentPath(storage, "primary:Download/a.pdf", primary))
        assertEquals("/storage/1A2B-3C4D/Papers/b.pdf", documentPath(storage, "1A2B-3C4D:Papers/b.pdf", primary))
        assertEquals(primary, volumePath("primary:", primary))
    }

    /** Downloads spells a path out only in a `raw:` id; its other ids are rows to look up. */
    @Test
    fun `downloads names a path only in a raw id`() {
        val downloads = "com.android.providers.downloads.documents"
        assertEquals("$primary/Download/c.pdf", documentPath(downloads, "raw:$primary/Download/c.pdf", primary))
        assertNull(documentPath(downloads, "msf:42", primary))
        assertNull(documentPath(downloads, "1234", primary))
        assertNull(documentPath("com.google.android.apps.docs.storage", "acc=1;doc=2", primary))
    }

    /**
     * A file manager's own URI spells its file's path out in a few shapes, its decoded segments
     * here: each is a place to look, and the file there must still match.
     */
    @Test
    fun `a provider's own uri offers the paths it spells out`() {
        val file = "$primary/Download/My Paper.pdf"
        // A `root-path` provider, from the file system's root.
        assertTrue(file in candidates(listOf("root", "storage", "emulated", "0", "Download", "My Paper.pdf"), primary))
        // An `external-path` provider, from shared storage's root.
        assertTrue(file in candidates(listOf("external_files", "Download", "My Paper.pdf"), primary))
        // A whole `file://` URI or path in one segment, encoded again inside it.
        assertTrue(file in candidates(listOf("1", "file:///storage/emulated/0/Download/My%20Paper.pdf"), primary))
        assertTrue(file in candidates(listOf("/storage/emulated/0/Download/My Paper.pdf"), primary))
        // A volume deeper in, past the provider's own segments.
        val card = "/storage/1A2B-3C4D/Papers/b.pdf"
        assertTrue(card in candidates(listOf("files", "volume", "storage", "1A2B-3C4D", "Papers", "b.pdf"), primary))
    }

    /** No path is made up from a file's name alone. */
    @Test
    fun `a name alone offers no other folder`() {
        val offered = candidates(listOf("attachment", "42", "x.pdf"), primary)
        assertFalse(offered.toString(), offered.any { it.endsWith("/Download/x.pdf") })
        assertEquals(emptyList<String>(), candidates(listOf("x.pdf"), primary))
    }
}
