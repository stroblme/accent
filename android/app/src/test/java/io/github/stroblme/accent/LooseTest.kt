package io.github.stroblme.accent

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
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
}
