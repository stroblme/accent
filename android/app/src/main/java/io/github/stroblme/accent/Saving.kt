package io.github.stroblme.accent

import io.github.stroblme.accent.ffi.AccentException
import io.github.stroblme.accent.ffi.Etag
import io.github.stroblme.accent.ffi.Note
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * What the note [asked] about becomes once its file is [read] again, [now] being the note in front
 * by then and [typed] what the buffer holds; `null` when another note or a save has landed
 * meanwhile. Dropping is safe: a write it overtook is caught by the next save's etag check.
 */
fun reread(asked: Open, now: Open?, read: Note, typed: CharSequence): Open? {
    if (now == null || now.rel != asked.rel || now.etag != asked.etag) return null
    return when {
        // Only touched: the text is the one already here.
        now.etag != null && now.text == read.text -> now.copy(etag = read.etag)
        // Nothing was typed here, so taking the new text loses nothing.
        now.text != read.text && !now.dirty(typed) ->
            now.copy(text = read.text, etag = read.etag, changedOnDisk = false, theirs = null)
        else -> now.copy(changedOnDisk = true, theirs = read.etag)
    }
}

/** What came of keeping the other copy of a note ([takeTheirs]). */
sealed interface Theirs {
    /** The note holds the copy's text, and the copy is gone. */
    data object Taken : Theirs

    /** The note holds the copy's text, but the copy is still there, for [why]. */
    data class CopyKept(val why: Throwable) : Theirs

    /** Nothing was taken, and nothing removed, for [why]. */
    data class Failed(val why: Throwable) : Theirs
}

/** Take a conflict copy as its note ([adopt]), and only once that is done [remove] the copy. */
fun takeTheirs(adopt: () -> Unit, remove: () -> Unit): Theirs {
    runCatching(adopt).onFailure { return Theirs.Failed(it) }
    return runCatching(remove).fold({ Theirs.Taken }, { Theirs.CopyKept(it) })
}

/** Save against [expected]. If the etag changed but text still equals [last], retry the save. */
fun saveOver(expected: Etag?, last: String, read: () -> Note, save: (Etag?) -> Etag): Etag =
    try {
        save(expected)
    } catch (e: AccentException.ChangedOnDisk) {
        val now = runCatching(read).getOrNull()?.takeIf { it.text == last } ?: throw e
        save(now.etag)
    }

/** What came of a note's write. */
sealed interface Saved {
    /** The vault has the text: written now, or nothing to write. */
    data object Written : Saved

    /** Not written, because the file moved under the note: saving is paused, the banner up. */
    data object Paused : Saved

    /** Not written, for [why], worded as [failure] words it. */
    data class Failed(val why: String) : Saved
}

/**
 * [write] what [typed] holds, and again for as long as it was typed into while a write was out,
 * returning the last outcome: a note closed or swapped once the first write lands would otherwise
 * take the words typed during it away with the buffer.
 */
suspend fun settle(typed: () -> String, write: suspend (String) -> Saved): Saved {
    while (true) {
        val text = typed()
        val saved = write(text)
        if (saved != Saved.Written || typed() == text) return saved
    }
}

/**
 * Autosave: [save] what was typed once the typing has paused for [after] ms, in [scope]. A file's
 * text replacing the buffer ([loaded]) drops the save still waiting, whose words belong to the
 * note the buffer held before, so they never land in the note loaded after them.
 */
class Autosave(
    private val scope: CoroutineScope,
    private val after: Long,
    private val save: suspend (String) -> Unit,
) {
    private var waiting: Job? = null

    /** The buffer holds [text] now, a keystroke dropping the wait the one before it began. */
    fun typed(text: String) {
        waiting?.cancel()
        waiting = scope.launch {
            delay(after)
            save(text)
        }
    }

    /**
     * A file's text is going into the buffer. A save already writing goes on, having read its
     * note before this; one waiting for the write lock is cancelled with it, lock and all.
     */
    fun loaded() {
        waiting?.cancel()
    }
}
