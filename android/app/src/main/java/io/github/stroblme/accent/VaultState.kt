package io.github.stroblme.accent

import io.github.stroblme.accent.ffi.AccentException
import io.github.stroblme.accent.ffi.Etag
import io.github.stroblme.accent.ffi.Event
import io.github.stroblme.accent.ffi.FileRow
import io.github.stroblme.accent.ffi.NoteAlias
import io.github.stroblme.accent.ffi.Order
import io.github.stroblme.accent.ffi.Phase
import io.github.stroblme.accent.ffi.Ranker
import io.github.stroblme.accent.ffi.SearchHit
import io.github.stroblme.accent.ffi.Sort
import java.util.concurrent.atomic.AtomicInteger

/** The document in front of the reader: a note, a PDF or an image, one at a time. */
sealed interface Doc {
    val rel: String

    /** What closing it goes back to. Anything else opened lets it go. */
    val back: Back? get() = null
}

/** What the note in front of the reader is, and what the vault has to say about it. */
data class Open(
    override val rel: String,
    /** Last text read or saved on disk. Compare with [VaultModel.buffer] to detect edits. */
    val text: String = "",
    val etag: Etag? = null,
    /** Somebody else wrote the file while it was open and dirty: autosave has stopped. */
    val changedOnDisk: Boolean = false,
    /** The version on disk [changedOnDisk] is about, which Keep mine writes over ([gate]). */
    val theirs: Etag? = null,
    /** Conflict copies Syncthing left beside it. */
    val conflicts: List<String> = emptyList(),
    /** Search query to highlight once when the opened note appears ([found]). */
    val find: String? = null,
    /** Rendered heading or block ID to visit once when the page appears ([VaultModel.anchored]). */
    val anchor: String? = null,
    /** One-time scroll position for Back or return from editing ([VaultModel.placed]). */
    val scroll: Int = 0,
    /** Whether this note's find bar is open ([VaultModel.finding]). */
    val finding: Boolean = false,
    /** Print… was picked for the note, and its screen has yet to hand it to the print system. */
    val printing: Boolean = false,
    /** Pending exit over unsaved edits after a save conflict ([VaultModel.answer]). */
    val leaving: Boolean = false,
    /** Pending exit after a failed save, with its reason ([VaultModel.answer]). */
    val unsaved: String? = null,
    override val back: Back? = null,
) : Doc {
    /** Whether [typed] holds anything the vault does not have: what a write would put there. */
    fun dirty(typed: CharSequence): Boolean = typed.toString() != text

    /** Whether leaving would lose [typed] edits while saving is paused. */
    fun wouldLose(typed: CharSequence): Boolean = changedOnDisk && dirty(typed)

    /**
     * The etag a write is gated on: the one read or written last, or for Keep mine ([force]) the
     * version the banner showed, so a change made since is refused rather than written over.
     */
    fun gate(force: Boolean): Etag? = if (force) theirs ?: etag else etag
}

/** Open PDF path, starting position, find state, and pending print request. */
data class OpenPdf(
    override val rel: String,
    val path: String,
    val at: PdfPlace? = null,
    val finding: Boolean = false,
    val printing: Boolean = false,
    override val back: Back? = null,
) : Doc

/** Open image path and animation flag. Animated images cannot be recoloured or inverted. */
data class OpenImage(
    override val rel: String,
    val path: String,
    val animated: Boolean,
    override val back: Back? = null,
) : Doc

/** The document a note was reached from, which Back from the note returns to. */
sealed interface Back {
    /** A PDF, by a tap on a highlight the note's link paints, kept where the reader was in it. */
    data class Pdf(val pdf: OpenPdf) : Back

    /** Reopen a backlink source at its last PDF or note position; images open fitted. */
    data class File(val rel: String, val at: PdfPlace? = null, val scroll: Int = 0) : Back
}

/** PDF page, offset, zoom, pan, or selected passage for an internal link. */
data class PdfPlace(
    val page: Int,
    val top: Float = 0f,
    val zoom: Float = 1f,
    val panX: Float = 0f,
    val selection: List<UInt>? = null,
)

data class VaultState(
    val root: String? = null,
    /** Vault [root] is opening; show loading immediately while the core initializes. */
    val opening: Boolean = false,
    /** The file the vault opened on is still being read, so its page waits for it blank. */
    val restoring: Boolean = false,
    val indexing: Boolean = false,
    /** Index walk paused by the reader; only resume or reopening starts another walk. */
    val paused: Boolean = false,
    /** Files the walk has been through so far, for as long as one is running. */
    val scanned: Long = 0,
    /** Index phase. During [Phase.SCAN], no files are available to browse. */
    val phase: Phase? = null,
    /** Latch once indexed files are available; retain during rescans. */
    val ready: Boolean = false,
    /**
     * Revision incremented as indexing publishes batches or finishes, triggering list refreshes.
     */
    val revision: Int = 0,
    /** The directories whose children have been listed, so the tree redraws in place. */
    val children: Map<String, List<FileRow>> = emptyMap(),
    val expanded: Set<String> = setOf(""),
    /** What [children] are sorted by ([FileOrders]). */
    val order: Order = Order(Sort.NAME_ASC, false),
    val results: List<SearchHit> = emptyList(),
    /** Query for [results], retained while the next search runs. */
    val searched: String = "",
    /** Why [searched] could not be searched, said where [results] would say nothing matched. */
    val searchFailed: String? = null,
    val doc: Doc? = null,
    /** The files open behind [doc], the one used last first ([behind]). */
    val tabs: List<Tab> = emptyList(),
    val message: String? = null,
    /** The vault's worker is gone ([Event.WorkerGone]): nothing reads the vault until it reopens. */
    val gone: Boolean = false,
) {
    /** The note in front, if a note is. */
    val note: Open? get() = doc as? Open

    /** [f] applied to the note in front, if it is [rel] when that is given; anything else stays. */
    fun withNote(rel: String? = null, f: (Open) -> Open): VaultState {
        val now = note?.takeIf { rel == null || it.rel == rel } ?: return this
        return copy(doc = f(now))
    }

    /** Find opened or closed on the note or PDF in front; an image has none. */
    fun finding(on: Boolean): VaultState = copy(
        doc = when (doc) {
            is Open -> doc.copy(finding = on)
            is OpenPdf -> doc.copy(finding = on)
            else -> doc
        },
    )

    /** Print asked for, or handed over, on the note or PDF in front; an image has none. */
    fun printing(on: Boolean): VaultState = copy(
        doc = when (doc) {
            is Open -> doc.copy(printing = on)
            is OpenPdf -> doc.copy(printing = on)
            else -> doc
        },
    )

    /** How many tabs are open, the one in front among them. */
    val tabCount: Int get() = tabs.size + if (doc == null) 0 else 1

    /** The document in front as a tab, at [here] if that is where the reader is in it. */
    fun frontTab(here: Back.File?): Tab? = doc?.let { d ->
        val place = backTo(d.rel, here)
        Tab(d.rel, place.at, place.scroll, d.back)
    }

    /** [doc] brought to the front by [how], the one it replaces read at [here] ([behind]). */
    fun opened(doc: Doc, how: Arrival, here: Back.File?): VaultState =
        copy(doc = doc, tabs = behind(tabs, frontTab(here), doc.rel, how))

    /** A blank page in front, for a new tab, the document there kept as the tab used last. */
    fun blank(here: Back.File?): VaultState =
        copy(doc = null, tabs = (listOfNotNull(frontTab(here)) + tabs).take(MAX_TABS - 1))

    /**
     * [rel] could not be shown: no tab holds it any more, and Back from the front no longer tries
     * to go to it, so the next Back gets past it.
     */
    fun lost(rel: String): VaultState {
        val front = doc
        val to = (front?.back as? Back.File)?.rel
        return copy(
            tabs = tabs.filter { it.rel != rel },
            doc = when {
                to != rel -> front
                front is Open -> front.copy(back = null)
                front is OpenPdf -> front.copy(back = null)
                front is OpenImage -> front.copy(back = null)
                else -> front
            },
        )
    }

    /**
     * Whether the front goes with its file, found [gone] by a rescan: not while [typed] holds edits
     * the vault does not have, which a close would lose.
     */
    fun frontGone(gone: Set<String>, typed: CharSequence): Boolean =
        doc?.rel in gone && note?.dirty(typed) != true

    /**
     * The document in front closed: back to the PDF the note was reached from, which no tab holds
     * any more, else nothing.
     */
    fun closed(): VaultState {
        val pdf = (note?.back as? Back.Pdf)?.pdf ?: return copy(doc = null)
        return copy(doc = pdf, tabs = tabs.filter { it.rel != pdf.rel })
    }

    /** [query] searched: [hits], or why there are none to show. */
    fun answered(query: String, hits: Result<List<SearchHit>>): VaultState = copy(
        results = hits.getOrDefault(emptyList()),
        searched = query,
        searchFailed = hits.exceptionOrNull()?.let { failure("Cannot search", it) },
    )

    /** Whether the still-opening vault for [picked] is still wanted. */
    fun waitsFor(picked: String): Boolean = opening && root == picked

    /** Clear indexing state after failure or interrupted event reading; retain indexed files. */
    fun walkOver(): VaultState = copy(indexing = false, paused = false, scanned = 0, phase = null)

    /** The walk over for good, said until the vault is opened again. */
    fun workerGone(): VaultState = walkOver().copy(gone = true)
}

/** Switcher names in tie-break order: indexed, ignored, missing linked, then aliases. */
class Corpus(
    files: List<String> = emptyList(),
    ignored: List<String> = emptyList(),
    missing: List<String> = emptyList(),
    aliases: List<NoteAlias> = emptyList(),
) {
    /** The ignored notes the index does not hold already, as the desktop joins them: once. */
    private val unindexed = ignored - files.toSet()

    /** What the ranking reads. */
    val names = files + unindexed + missing + aliases.map { it.name }

    /** Core-ranked switcher names loaded off the main thread on first use. */
    val ranker: Ranker by lazy { Ranker(names) }

    private val indexed = files.size
    private val written = indexed + unindexed.size
    private val paths = written + missing.size
    private val notes = aliases.map { it.relPath }

    /** The row the [i]th of [names] stands for. */
    fun row(i: Int): Row = when {
        i < indexed -> Row(names[i].substringAfterLast('/'), names[i])
        i < written -> Row(names[i].substringAfterLast('/'), names[i], ignored = true)
        i < paths -> Row(names[i].substringAfterLast('/'), names[i], unwritten = true)
        else -> Row(names[i], notes[i - paths])
    }

    /** Where [rel] is among the paths, if it is: how a recent note finds its row. */
    fun find(rel: String): Int? = names.subList(0, paths).indexOf(rel).takeIf { it >= 0 }

    /** Switcher row label and target [rel]; create [unwritten] notes when picked. */
    data class Row(
        val name: String,
        val rel: String,
        val unwritten: Boolean = false,
        val ignored: Boolean = false,
    )
}

/** Coalesce requests during a name load into one follow-up load instead of restarting it. */
class Reload {
    private var running = false

    /** Asked for again while running, and whether with the ignored folders walked. */
    private var again: Boolean? = null

    /** A load is asked for, [walk] saying whether it walks the ignored folders: start it now? */
    fun ask(walk: Boolean): Boolean {
        if (!running) {
            running = true
            return true
        }
        again = again == true || walk
        return false
    }

    /** A load has ended: another to run after it, and whether it walks; null for none. */
    fun next(): Boolean? = again.also {
        again = null
        running = it != null
    }
}

/** Tickets for requests of which only the latest counts: an answer to an earlier one is dropped. */
class Latest {
    private val asked = AtomicInteger()

    /** A request, superseding every one before it. */
    fun next(): Int = asked.incrementAndGet()

    /** Whether [ticket]'s request is still the latest. */
    fun holds(ticket: Int): Boolean = asked.get() == ticket
}

/** [what] could not be done, with the core's reason when it gave one. */
fun failure(what: String, e: Throwable): String {
    val why = (e as? AccentException.Failed)?.reason ?: e.message
    return if (why.isNullOrBlank()) what else "$what: $why"
}

/** Return to [rel] at [here] only if that position belongs to the same document. */
fun backTo(rel: String, here: Back.File?): Back.File =
    here?.takeIf { it.rel == rel } ?: Back.File(rel)
