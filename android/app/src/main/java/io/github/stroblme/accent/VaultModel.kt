package io.github.stroblme.accent

import android.app.Application
import android.util.Log
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.runtime.snapshotFlow
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import io.github.stroblme.accent.ffi.AccentException
import io.github.stroblme.accent.ffi.Backlink
import io.github.stroblme.accent.ffi.Etag
import io.github.stroblme.accent.ffi.Event
import io.github.stroblme.accent.ffi.LinkedFile
import io.github.stroblme.accent.ffi.NoteAlias
import io.github.stroblme.accent.ffi.Order
import io.github.stroblme.accent.ffi.PdfLink
import io.github.stroblme.accent.ffi.Phase
import io.github.stroblme.accent.ffi.Progress
import io.github.stroblme.accent.ffi.TagCount
import io.github.stroblme.accent.ffi.Vault
import io.github.stroblme.accent.ffi.anchorId
import io.github.stroblme.accent.ffi.isAnimated
import io.github.stroblme.accent.ffi.pdfAnchor
import io.github.stroblme.accent.ui.imageKind
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.getAndUpdate
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.File

/** Load note text and reset undo history so undo cannot restore a previous note. */
fun TextFieldState.load(text: String) {
    setTextAndPlaceCursorAtEnd(text)
    undoState.clearHistory()
}

/** [rel] at [path], read for whether it moves. Blocking. */
private fun imageAt(rel: String, path: String) = OpenImage(rel, path, isAnimated(path))

/** Deduplicate [links] by source note in indexed path order. */
fun linkingNotes(links: List<Backlink>): List<String> = links.map { it.srcRelPath }.distinct()

/**
 * Vault state and open note. Blocking core calls use [Dispatchers.IO]; filesystem updates use [rescan].
 */
class VaultModel(app: Application) : AndroidViewModel(app) {
    private val _state = MutableStateFlow(VaultState())
    val state: StateFlow<VaultState> = _state.asStateFlow()

    val recents = Recents(app)
    private val orders = FileOrders(app)
    private val store = TabStore(app)

    /** Hoisted editor buffer shared by rendering, saving, and conflict resolution. */
    val buffer = TextFieldState()

    /** Set and cleared on the main thread, which is where whatever was read for it is published. */
    @Volatile private var vault: Vault? = null

    /**
     * The root [vault] was opened by, as Vaults lists it: a symlinked vault's link, where the
     * state holds the folder it leads to.
     */
    private var openedAs: String? = null

    /** The exit [leave] is holding while the reader answers, if there is one. */
    private var held: (suspend () -> Unit)? = null

    /** One [write] at a time, so each goes out with the etag the one before it recorded. */
    private val writing = Mutex()

    /** The file asked for last: a read for an earlier one that lands later is dropped ([show]). */
    private val shown = Latest()

    /** Switcher names, `null` until first load; ignored notes join when scanned. */
    private val _names = MutableStateFlow<Corpus?>(null)
    val names: StateFlow<Corpus?> = _names.asStateFlow()

    /** The notes in the folders git ignores, as last walked, kept while the index's are reread. */
    @Volatile private var ignored: List<String> = emptyList()
    private val reload = Reload()

    /** Those folders are being walked: the switcher's list may still grow. */
    private val _listing = MutableStateFlow(false)
    val listing: StateFlow<Boolean> = _listing.asStateFlow()

    /** When the tree last caught up with a running walk. */
    private var lastRelist = 0L

    /** Every file's text the buffer takes goes through [loadBuffer], which tells it. */
    private val autosave = Autosave(viewModelScope, SAVE_AFTER_MS) { tell(write(it)) }

    init {
        // Autosave: a pause in the typing, not a queue of them, though not a write already under
        // way ([write]). It runs for as long as the model does rather than for as long as the
        // editor is composed, so leaving the editor inside that second no longer needs a write of
        // its own, and what it is compared against is read when the wait is over: typing a word
        // and taking it back again saves nothing. A note replaced under it (a reload, another
        // note) drops the wait at once ([loadBuffer]), not a frame later when the snapshot says
        // so: a wait ending in that frame wrote the words typed into the note before over the new
        // one.
        viewModelScope.launch {
            snapshotFlow { buffer.text.toString() }.collect { autosave.typed(it) }
        }
        // The foreground service a walk holds ([IndexingService]): started as one starts, its
        // count kept, and stopped as it ends.
        viewModelScope.launch {
            var walking = false
            state.map { s ->
                s.root?.takeIf { s.indexing }?.let { indexingText(File(it).name, s.scanned) }
            }.distinctUntilChanged().collect { text ->
                when {
                    text == null -> IndexingService.stop(app)
                    walking -> IndexingService.update(app, text)
                    else -> IndexingService.start(app, text)
                }
                walking = text != null
            }
        }
    }

    /** [start] has run in this process: a vault closed since stays closed. */
    private var started = false

    /**
     * Open the vault used last, straight onto its tabs, rather than the picker: once per process,
     * on the launcher's start, and only with no vault open.
     */
    fun start() {
        if (started) return
        started = true
        if (_state.value.root != null) return
        recents.list(Recents.Kind.Vaults).firstOrNull(::isVault)?.let { open(it) }
    }

    /**
     * Open [root] asynchronously, leaving the picker immediately and discarding superseded results,
     * onto the tabs it was left with, and then [rel] in it if one is given, as a recent file asks.
     */
    fun open(root: String, rel: String? = null) {
        // The vault open until now, if any: Reopen opens it again from what is written here.
        keepTabs()
        shown.next()
        here = null
        _state.value = VaultState(root = root, opening = true)
        _names.value = null
        ignored = emptyList()
        viewModelScope.launch {
            // Those of its files gone since, by a sync's delete or rename, are left behind.
            val opened = withContext(Dispatchers.IO) {
                runCatching {
                    Vault.open(root).let { v -> v to store.of(v.root()).filter { v.exists(it.rel) } }
                }
            }
            if (!_state.value.waitsFor(root)) {
                opened.onSuccess { release(it.first) }
                return@launch
            }
            opened
                .onSuccess { (v, tabs) ->
                    release(vault)
                    vault = v
                    recents.touch(Recents.Kind.Vaults, root)
                    openedAs = root
                    val at = v.root()
                    val first = rel ?: tabs.firstOrNull()?.rel
                    _state.update {
                        VaultState(
                            root = at, indexing = true, order = orders.of(at), tabs = tabs,
                            restoring = first != null,
                        )
                    }
                    listen()
                    refresh()
                    first?.let { restore(it) }
                }
                .onFailure {
                    // Back to the picker, which says why.
                    _state.value = VaultState()
                    fail("Cannot open this folder", it)
                }
        }
    }

    /** Drain the vault's events for as long as the vault is open. */
    private fun listen() = viewModelScope.launch(Dispatchers.IO) {
        val v = vault ?: return@launch
        try {
            while (isActive && vault === v) {
                // Half a second is short enough that closing the vault is not felt and long
                // enough that a quiet app is not waking up for nothing.
                val batch = runCatching { v.nextEvents(500u) }.getOrElse { return@launch }
                // Applied on the main thread and only while [v] is still open there: the vault
                // may have been closed or replaced while the batch was being waited for.
                if (batch.isNotEmpty()) withContext(Dispatchers.Main) {
                    if (vault === v) apply(v, batch)
                }
            }
        } finally {
            // However the loop ends, nothing will say a walk is over any more. A vault closed or
            // replaced meanwhile has a state of its own.
            withContext(NonCancellable) { publishFor(v) { it.walkOver() } }
        }
    }

    /** Apply [batch], read for [v], on the main thread while [v] is the vault open. */
    private suspend fun apply(v: Vault, batch: List<Event>) {
        var reindexed = false
        var stopped = false
        // How far the batch said the walk had got.
        var seen: Progress? = null
        val touched = mutableSetOf<String>()
        val used = mutableListOf<String>()
        for (event in batch) when (event) {
            is Event.Reconciled -> {
                reindexed = true
                stopped = event.stopped
            }
            is Event.DirsChanged -> touched += event.dirs
            is Event.FileChanged -> onChanged(event.rel)
            is Event.FileRemoved -> touched += parentOf(event.rel)
            is Event.FileRenamed -> {
                touched += parentOf(event.from)
                touched += parentOf(event.to)
            }
            is Event.Conflict -> onConflict(event.original)
            is Event.FilesUsed -> used += event.rels
            // Over, the progress it had made with it, and not paused. Its error, if this vault has
            // not said it already, is an [Event.Error] of its own.
            Event.WalkFailed -> {
                seen = null
                _state.update { it.walkOver() }
            }
            // The same, its reason an [Event.Error] too, and for good: the banner asks to reopen.
            Event.WorkerGone -> {
                seen = null
                _state.update { it.workerGone() }
            }
            is Event.Error -> _state.update { it.copy(message = event.message) }
            is Event.Progress -> seen = event.progress
        }
        // Files that appeared count as used in the switcher, as on the desktop: a sync's, a
        // download's. The revision asks an open Files page to rank them again.
        if (used.isNotEmpty()) {
            recents.touch(Recents.Kind.Notes, used)
            _state.update { it.copy(revision = it.revision + 1) }
        }
        if (reindexed) {
            // The walk is over, so whatever the vault holds is in the index — unless it was
            // stopped, and then the index holds what it had read by then.
            _state.update {
                it.copy(
                    indexing = false,
                    paused = stopped,
                    scanned = 0,
                    phase = null,
                    ready = it.ready || !stopped,
                    revision = it.revision + 1,
                )
            }
            sweep(v)
            // The listing waits on the vault, which may be closed or replaced meanwhile.
            if (!relist(v, _state.value.expanded)) return
            // Stopped while it was still finding the files, a walk writes nothing, so whether
            // there is anything to browse is whatever an earlier walk left behind.
            if (stopped) {
                _state.update { it.copy(ready = it.ready || !it.children[""].isNullOrEmpty()) }
            }
        } else if (touched.isNotEmpty()) {
            relist(v, touched.intersect(_state.value.children.keys))
        } else {
            seen?.let { walking(v, it) }
        }
    }

    /** Publish walk progress and refresh the tree after each indexed batch, for [v]. */
    private suspend fun walking(v: Vault, p: Progress) {
        // Out of [Phase.SCAN] with files behind it is the moment there is something to open, and
        // it is the moment the status line says so.
        val read = p.phase != Phase.SCAN && p.done > 0uL
        _state.update {
            it.copy(
                indexing = true,
                paused = false,
                // Files found are not files read: past the first walk the status line counts the
                // read ones, and the rescan every return starts runs a scan of its own first.
                scanned = if (p.phase == Phase.SCAN && it.ready) 0 else p.done.toLong(),
                phase = p.phase,
                ready = it.ready || read,
            )
        }
        // Nothing has been written yet while the walk is still finding files.
        if (p.phase == Phase.SCAN) return
        val now = System.currentTimeMillis()
        if (now - lastRelist < RELIST_EVERY_MS) return
        lastRelist = now
        if (relist(v, _state.value.expanded)) _state.update { it.copy(revision = it.revision + 1) }
    }

    /** Reload switcher names without cancelling an active load; optionally scan ignored folders. */
    fun loadNames(walkIgnored: Boolean) {
        if (!reload.ask(walkIgnored)) return
        viewModelScope.launch {
            var walk: Boolean? = walkIgnored
            while (walk != null) {
                load(walk)
                walk = reload.next()
            }
        }
    }

    private suspend fun load(walk: Boolean) {
        val v = vault ?: return
        // The ranker's copy is made here too, off the main thread, rather than at the first key.
        fun publish(files: List<String>, missing: List<String>, aliases: List<NoteAlias>) {
            val read = Corpus(files, ignored, missing, aliases).also { it.ranker }
            if (vault === v) _names.value = read
        }
        // Not read, the names already listed stay: an empty switcher would say the vault is.
        val (files, missing, aliases) = withContext(Dispatchers.IO) {
            runCatching { Triple(v.filePaths(false), v.missingNotes(), v.noteAliases()) }
                .onSuccess { (f, m, a) -> publish(f, m, a) }
                .onFailure { logged("Cannot list the notes", it) }
                .getOrNull()
        } ?: return
        if (!walk) return
        _listing.value = true
        try {
            withContext(Dispatchers.IO) {
                val walked = runCatching { v.ignoredNotes(true) }
                    .onFailure { logged("Cannot list the ignored notes", it) }
                    .getOrNull() ?: return@withContext
                if (vault !== v) return@withContext
                ignored = walked
                publish(files, missing, aliases)
            }
        } finally {
            _listing.value = false
        }
    }

    /** List every directory the tree has open again. */
    fun refresh() = viewModelScope.launch {
        vault?.let { relist(it, _state.value.expanded) }
    }

    /**
     * List [dirs] of [v] again and merge them into the tree, unless [v] was closed or replaced
     * while they were read: whether it is still the vault open.
     */
    private suspend fun relist(v: Vault, dirs: Set<String>): Boolean {
        val order = _state.value.order
        val listed = withContext(Dispatchers.IO) {
            dirs.mapNotNull { dir ->
                runCatching { dir to v.listDirSorted(dir, order) }
                    .onFailure { logged("Cannot list \"$dir\"", it) }
                    .getOrNull()
            }
        }
        // A listing in the order the reader just left would put the tree back in it.
        return publishFor(v) {
            if (it.order == order) it.copy(children = it.children + listed) else it
        }
    }

    /**
     * List the tree in [order] from now on, and keep it for this vault. Only the open folders are
     * listed again: a closed one forgets its rows and is listed afresh when it opens.
     */
    fun sortFiles(order: Order) {
        val root = _state.value.root ?: return
        orders.keep(root, order)
        _state.update { s ->
            s.copy(order = order, children = s.children.filterKeys { it in s.expanded })
        }
        refresh()
    }

    /**
     * Apply [f] to the state on the main thread, where vaults are opened and closed, if [v] is
     * still the vault open there: what was read for a vault since closed or replaced changes
     * nothing. Whether it was applied.
     */
    private suspend fun publishFor(v: Vault, f: (VaultState) -> VaultState): Boolean =
        withContext(Dispatchers.Main.immediate) {
            (vault === v).also { if (it) _state.update(f) }
        }

    fun toggle(dir: String) {
        val open = _state.value.expanded
        if (dir in open) {
            _state.update { it.copy(expanded = open - dir) }
        } else {
            _state.update { it.copy(expanded = open + dir) }
            viewModelScope.launch { vault?.let { relist(it, setOf(dir)) } }
        }
    }

    /** Walk the files again: what the app does instead of watching them. */
    fun rescan() = viewModelScope.launch(Dispatchers.IO) {
        val v = vault ?: return@launch
        // A paused vault ignores the rescan, so no walk would come to say it was over. A running
        // walk is reading the vault already, and asked again the core would walk the whole of it
        // once more the moment this one ended. Asked and marked in one step, so two returns in a
        // row ask once.
        val was = _state.getAndUpdate {
            if (it.paused || it.indexing) it else it.copy(indexing = true)
        }
        // Not asked, no walk will say it is over either.
        if (!was.paused && !was.indexing) runCatching { v.rescan() }.onFailure {
            publishFor(v) { s -> s.walkOver() }
            fail("Cannot refresh the vault", it)
        }
        // An open note may have been changed by Syncthing while the app was away, and any open
        // file deleted, which a paused vault's missing walk would otherwise never say.
        _state.value.note?.let { onChanged(it.rel) }
        sweep(v)
    }

    /** Rescan the vault, or resume indexing if it was paused. */
    fun reloadVault() {
        if (!_state.value.paused) {
            rescan()
            return
        }
        resumeIndexing()
        _state.value.note?.let { onChanged(it.rel) }
    }

    /** Request a stop; pause after the active file completes, retaining indexed files. */
    fun stopIndexing() = viewModelScope.launch(Dispatchers.IO) {
        runCatching { vault?.stopIndexing() }
    }

    /** Resume a paused walk and publish its starting state immediately. */
    fun resumeIndexing() = viewModelScope.launch(Dispatchers.IO) {
        val v = vault ?: return@launch
        if (!publishFor(v) { it.copy(indexing = true, paused = false) }) return@launch
        runCatching { v.resumeIndexing() }.onFailure {
            publishFor(v) { s -> s.walkOver() }
            fail("Cannot resume indexing", it)
        }
    }

    // ------------------------------------------------------------------------------ one file

    /**
     * Open a file and pass a search query for one-time highlighting. PDFs ignore the query. [how]
     * says whether it is a tab of its own ([behind]).
     */
    fun openFile(
        rel: String, find: String? = null, at: PdfPlace? = null, back: Back? = null,
        anchor: String? = null, how: Arrival = Arrival.Here,
    ) {
        // Asked for now, not once the buffer is written: a file asked for after this one wins,
        // whichever read ends first.
        val ticket = shown.next()
        // What is in the buffer belongs to the note it was typed into, and the buffer is about to
        // hold another note's text: a write left pending across the swap would put these words in
        // that file.
        leave { bring(rel, ticket, find, at, back, anchor, how) }
    }

    /** Open [rel] as the vault's first file, the page left blank until its read is over. */
    private fun restore(rel: String) {
        val ticket = shown.next()
        leave {
            bring(rel, ticket, how = Arrival.Tab)
            _state.update { it.copy(restoring = false) }
        }
    }

    /**
     * [show] [rel], a tab holding it coming forward as it was left, with its own way back, unless
     * the open says where in the file to go.
     */
    private suspend fun bring(
        rel: String, ticket: Int, find: String? = null, at: PdfPlace? = null, back: Back? = null,
        anchor: String? = null, how: Arrival,
    ) {
        val held = _state.value.tabs.find { it.rel == rel }
            ?: return show(rel, ticket, find, at, back, anchor = anchor, how = how)
        if (find != null || at != null || anchor != null) {
            show(rel, ticket, find, at, held.back, anchor = anchor, how = how)
        } else {
            show(rel, ticket, at = held.at, back = held.back, scroll = held.scroll, how = how)
        }
    }

    /**
     * Put the file in front, whatever the buffer holds: [openFile] once [leave] has written it.
     * Nothing changes unless [ticket] is still the latest request ([shown]) when the file is read.
     */
    private suspend fun show(
        rel: String,
        ticket: Int,
        find: String? = null,
        at: PdfPlace? = null,
        back: Back? = null,
        scroll: Int = 0,
        anchor: String? = null,
        how: Arrival = Arrival.Here,
    ) {
        val v = vault ?: return
        val pdf = rel.endsWith(".pdf", ignoreCase = true)
        val image = imageKind(rel) != null
        val typed = buffer.text.toString()
        val read = withContext(Dispatchers.IO) {
            runCatching {
                when {
                    pdf -> OpenPdf(rel, v.pathOf(rel), at, back = back)
                    image -> imageAt(rel, v.pathOf(rel)).copy(back = back)
                    else -> v.read(rel).let {
                        // Without them the note still opens; the banner waits for the next look.
                        val conflicts = runCatching { v.conflictsOf(rel) }
                            .onFailure { e -> logged("Cannot look for conflict copies", e) }
                            .getOrDefault(emptyList())
                        Open(
                            rel, it.text, it.etag,
                            conflicts = conflicts, find = find, scroll = scroll, back = back,
                            anchor = anchor?.let { name -> anchorId(it.text, name, rel) },
                        )
                    }
                }
            }
        }
        // Asked for something else since, or closed the vault: the read is not wanted, nor is
        // its failure.
        fun current() = shown.holds(ticket) && vault === v
        if (!current()) return
        val doc = read.getOrElse {
            // A tab that cannot be shown goes, so Back gets past it to the next. The front stays.
            retab { s -> s.lost(rel) }
            if (!withContext(Dispatchers.IO) { v.exists(rel) }) {
                return said("\"${rel.substringAfterLast('/')}\" is no longer in this vault")
            }
            return fail(if (pdf || image) "Cannot open this file" else "Cannot read this note", it)
        }
        val swap: suspend () -> Unit = {
            if (current()) {
                recents.touch(Recents.Kind.Notes, rel)
                openedAs?.let { recents.touch(Recents.Kind.Files, vaultFile(it, rel)) }
                // The buffer and the state in one step, so nothing composes a note's name over
                // another note's text.
                if (doc is Open) loadBuffer(doc.text)
                _state.update { it.opened(doc, how, here) }
                // Where it opens is where it is until its screen says otherwise: a switch before
                // then keeps that place rather than its top. The same file again keeps the place
                // its screen said last.
                if (here?.rel != rel) here = Back.File(rel, at, scroll)
                keepTabs()
                viewModelScope.launch(Dispatchers.IO) {
                    runCatching { v.keepOpened(rel) }
                        .onFailure { logged("Cannot keep this file in search", it) }
                }
            }
        }
        // Words typed while the file was read are still waiting out their autosave, which the
        // swap would cancel: written first, as [leave] writes the rest.
        if (buffer.text.toString() != typed) exit(flush(), swap) else swap()
    }

    /**
     * Back: close the document after saving pending edits, for the one it was reached from if any,
     * else its tab ([closeFront]).
     */
    fun close() {
        val ticket = shown.next()
        leave {
            when (val to = _state.value.doc?.back) {
                // [show], not [openFile]: the buffer has been dealt with, and going through
                // [leave] again would ask again about edits the reader has just chosen to drop.
                is Back.File ->
                    show(to.rel, ticket, at = to.at, scroll = to.scroll, how = Arrival.Closing)
                is Back.Pdf -> if (shown.holds(ticket)) {
                    _state.update { it.closed() }
                    here = Back.File(to.pdf.rel, to.pdf.at)
                    keepTabs()
                }
                null -> closeFront(ticket)
            }
        }
    }

    /** Close Tab: the tab in front closes, whatever it was reached from ([closeFront]). */
    fun closeTab() {
        val ticket = shown.next()
        leave { closeFront(ticket) }
    }

    /** Bring the tab used last forward in place of the front, or with none left a blank page. */
    private suspend fun closeFront(ticket: Int) {
        val next = _state.value.tabs.firstOrNull()
        when {
            next != null -> bring(next.rel, ticket, how = Arrival.Closing)
            shown.holds(ticket) -> blanked { it.copy(doc = null) }
        }
    }

    /** Close the tab behind the front that holds [rel]. */
    fun dropTab(rel: String) = retab { s -> s.copy(tabs = s.tabs.filter { it.rel != rel }) }

    /** Close every tab, the front's edits written first. */
    fun closeAll() {
        val ticket = shown.next()
        leave { if (shown.holds(ticket)) blanked { it.copy(doc = null, tabs = emptyList()) } }
    }

    /** A blank page in front for a file Browse opens next, the front's edits written first. */
    fun newTab() {
        val ticket = shown.next()
        leave { if (shown.holds(ticket)) blanked { it.blank(here) } }
    }

    /** Change the front or the tabs with [f], and write them down for the next start ([keepTabs]). */
    private fun retab(f: (VaultState) -> VaultState) {
        _state.update(f)
        keepTabs()
    }

    /**
     * [retab] for a blank page in front, which nobody is reading: a file opened next starts where
     * it opens, not where it was read before.
     */
    private fun blanked(f: (VaultState) -> VaultState) {
        retab(f)
        here = null
    }

    /**
     * Write the open vault's tabs, the front first where the reader is in it. Not while a vault is
     * opening, whose tabs are not read yet: that would write none over them.
     */
    fun keepTabs() {
        val s = _state.value
        val root = s.root ?: return
        if (s.opening) return
        store.keep(root, listOfNotNull(s.frontTab(here)) + s.tabs)
    }

    /**
     * Drop the tabs whose files went while nobody looked, which an unwatched vault never hears of
     * one by one: a sync's delete or rename, found on the app's return or by the walk that has
     * just ended. The front goes too, for the tab used before it, unless it holds edits not yet
     * written ([VaultState.frontGone]).
     */
    private fun sweep(v: Vault) = viewModelScope.launch {
        val gone = dropGone(v)
        val front = _state.value.doc?.rel ?: return@launch
        if (!_state.value.frontGone(gone, buffer.text)) return@launch
        closeTab()
        said("\"${front.substringAfterLast('/')}\" is no longer in this vault")
    }

    /** Close the tabs behind the front whose files are gone, and say which files any tab held. */
    private suspend fun dropGone(v: Vault): Set<String> {
        val s = _state.value
        val held = listOfNotNull(s.doc?.rel) + s.tabs.map { it.rel }
        val gone = withContext(Dispatchers.IO) { held.filterNot { v.exists(it) } }.toSet()
        if (gone.isEmpty() || vault !== v) return emptySet()
        retab { now -> now.copy(tabs = now.tabs.filter { it.rel !in gone }) }
        return gone
    }

    /** Open a PDF highlight's source note and save the PDF position for Back. */
    fun openFromPdf(link: PdfLink, place: PdfPlace) {
        val from = _state.value.doc as? OpenPdf ?: return
        val back = Back.Pdf(from.copy(at = place, finding = false))
        openFile(link.srcRelPath, find = link.alias, back = back)
    }

    /** Last document position for returning from a backlink; kept outside UI state. */
    private var here: Back.File? = null

    /**
     * The screen in front saying where the reader is in [rel]: [at] in a PDF, [scroll] pixels
     * down a note.
     */
    fun reading(rel: String, at: PdfPlace? = null, scroll: Int = 0) {
        here = Back.File(rel, at, scroll)
    }

    /**
     * Open [rel] from the document in front, a note linking to it or an image a note shows, for
     * Back to open that document again where the reader left it.
     */
    fun openFrom(rel: String) = openFile(rel, back = _state.value.doc?.let { backTo(it.rel, here) })

    /** Resolve an embedded image within the vault, including indexed wikilink targets. */
    fun image(rel: String): OpenImage? {
        val v = vault ?: return null
        return runCatching { v.asset(rel)?.let { imageAt(it, v.pathOf(it)) } }.getOrNull()
    }

    /** Current file size and modified time for the Details sheet. */
    suspend fun stat(rel: String): Etag? = withContext(Dispatchers.IO) {
        runCatching { vault?.stat(rel) }.getOrNull()
    }

    /** The notes that link to the document at [rel], once each ([linkingNotes]). */
    suspend fun linkedFrom(rel: String): Result<List<String>> =
        listing("Cannot list the links") { linkingNotes(vault?.backlinks(rel).orEmpty()) }

    /** The files the note at [rel] links to, once each in the order it first names them. */
    suspend fun linksFrom(rel: String): Result<List<LinkedFile>> =
        listing("Cannot list the links") { vault?.linksFrom(rel).orEmpty() }

    /** Every tag in the vault with how many notes carry it, most used first. */
    suspend fun tags(): Result<List<TagCount>> =
        listing("Cannot list the tags") { vault?.tags().orEmpty() }

    /** The notes carrying [tag], by path. */
    suspend fun filesWithTag(tag: String): Result<List<String>> =
        listing("Cannot list the tag's notes") {
            vault?.filesWithTag(tag).orEmpty().map { it.relPath }
        }

    /**
     * A list Browse shows, read off the main thread. A failure is logged as [what], and handed on
     * for the page to say where its rows would be.
     */
    private suspend fun <T> listing(what: String, read: () -> List<T>): Result<List<T>> =
        withContext(Dispatchers.IO) { runCatching(read).onFailure { logged(what, it) } }

    /**
     * Templates with `accent-target:` offered by New from Template…; `null` without a vault, or
     * when they cannot be listed, which is said.
     */
    suspend fun templateTargets(): List<String>? = withContext(Dispatchers.IO) {
        val v = vault ?: return@withContext null
        runCatching { v.templateTargets() }
            .onFailure { fail("Cannot list the templates", it) }
            .getOrNull()
    }

    /**
     * Templates with a dated `accent-target:` for Today's Note, as [templateTargets] lists them.
     * One whose destination cannot be read is left out, not the rest with it.
     */
    suspend fun dailyTemplates(): List<String>? = withContext(Dispatchers.IO) {
        val v = vault ?: return@withContext null
        templateTargets()?.filter { template ->
            runCatching { v.templateRawTarget(template) }
                .onFailure { logged("Cannot read where $template puts its notes", it) }
                .getOrNull()?.contains("{{date") == true
        }
    }

    /** Where the templates are read from, for the reader told there are none to offer. */
    fun templatesDir(): String? = vault?.templatesDir()

    /** The note links into this PDF, which paint as its highlights; `null` if not read. */
    suspend fun pdfLinks(rel: String): List<PdfLink>? = withContext(Dispatchers.IO) {
        runCatching { vault?.pdfLinks(rel).orEmpty() }
            .onFailure { logged("Cannot read the links into this PDF", it) }
            .getOrNull()
    }

    /** Open the vault again, its note written first: a new worker after [Event.WorkerGone]. */
    fun reopen() {
        val root = _state.value.root ?: return
        leave { open(root) }
    }

    /** Close the vault, retain it in recents, and release its state and handle. */
    fun closeVault() {
        shown.next()
        leave {
            keepTabs()
            // After the buffer is written rather than before, because the write goes through the
            // handle: the buffer is the only copy of whatever was typed in the last second.
            release(vault)
            vault = null
            _names.value = null
            ignored = emptyList()
            _state.value = VaultState()
        }
    }

    /** Follow a note link through the index or disk, opening its heading, block or PDF passage. */
    fun openLink(target: String) = viewModelScope.launch {
        val v = vault ?: return@launch
        val ticket = shown.next()
        val name = target.substringBefore('#')
        val found = withContext(Dispatchers.IO) { runCatching { v.follow(name) } }
        // Another file asked for while the link was looked up goes in front instead.
        if (!shown.holds(ticket) || vault !== v) return@launch
        found.onFailure { return@launch fail("Cannot follow this link", it) }
        val at = pdfAnchor(target.substringAfter('#', ""))?.let {
            PdfPlace(it.page.toInt(), selection = it.selection)
        }
        val anchor = target.substringAfter('#', "").ifEmpty { null }
        when (val rel = found.getOrNull()) {
            null -> _state.update { it.copy(message = "No note called \"$name\"") }
            else -> openFile(rel, at = at, anchor = anchor)
        }
    }

    /**
     * Save the buffer, serializing writes; preserve it and show a banner on content conflicts.
     * [force] is Keep mine, written over the version the banner showed ([Open.gate]).
     */
    private suspend fun write(text: String, force: Boolean = false): Saved = writing.withLock {
        val v = vault ?: return@withLock Saved.Written
        val open = _state.value.note ?: return@withLock Saved.Written
        if (!force && !open.dirty(text)) return@withLock Saved.Written
        if (!force && open.wouldLose(text)) return@withLock Saved.Paused
        withContext(NonCancellable) {
            val written = withContext(Dispatchers.IO) {
                runCatching {
                    // Keep mine over a note deleted under it writes it back, as the desktop's
                    // Save over a deleted note does (DESIGN.md, Saving never answers a question).
                    if (force && v.stat(open.rel) == null) {
                        writeBack(v, open.rel, text)
                    } else {
                        saveOver(open.gate(force), open.text, { v.read(open.rel) }) {
                            v.save(open.rel, text, it)
                        }
                    }
                }
            }
            // A save that finds the file gone asks, as a change on disk does, rather than failing
            // at every autosave: the buffer holds the only copy of the note now.
            val failed = written.exceptionOrNull()
            val gone = failed != null && failed !is AccentException.ChangedOnDisk &&
                withContext(Dispatchers.IO) { !v.exists(open.rel) }
            written.fold(
                onSuccess = { etag ->
                    // What was just written is what is on disk, so there is nothing left to
                    // choose between.
                    if (vault === v) _state.update { s ->
                        s.withNote(open.rel) {
                            it.copy(text = text, etag = etag, changedOnDisk = false, theirs = null)
                        }
                    }
                    Saved.Written
                },
                onFailure = { e ->
                    when {
                        e is AccentException.ChangedOnDisk || (gone && !force) -> {
                            val theirs = (e as? AccentException.ChangedOnDisk)?.current
                            if (vault === v) _state.update { s ->
                                s.withNote(open.rel) {
                                    it.copy(changedOnDisk = true, theirs = theirs)
                                }
                            }
                            Saved.Paused
                        }
                        else -> Saved.Failed(logged("Cannot save this note", e))
                    }
                },
            )
        }
    }

    /**
     * Save before an exit can discard the buffer, words typed while it is written included
     * ([settle]); leave paused conflicts for the reader to resolve.
     */
    private suspend fun flush(): Saved = settle({ buffer.text.toString() }) { write(it) }

    /**
     * Take the buffer away — for another note, for none, or with the vault — once [flush] has
     * written it.
     */
    private fun leave(then: suspend () -> Unit) = viewModelScope.launch { exit(flush(), then) }

    /** Exit when [saved]; otherwise hold the exit and ask about edits that cannot be saved. */
    private suspend fun exit(saved: Saved, then: suspend () -> Unit) {
        when (saved) {
            Saved.Written -> then()
            Saved.Paused -> {
                held = then
                _state.update { s -> s.withNote { it.copy(leaving = true) } }
            }
            is Saved.Failed -> {
                held = then
                _state.update { s -> s.withNote { it.copy(unsaved = saved.why) } }
            }
        }
    }

    /**
     * Resolve a pending [exit]: keep edits, discard them, or stay. Failed saves cannot keep edits.
     */
    fun answer(keep: Boolean?) = viewModelScope.launch {
        val then = held ?: return@launch
        held = null
        _state.update { s -> s.withNote { it.copy(leaving = false, unsaved = null) } }
        when (keep) {
            null -> {}
            // Then what was typed while it was written, as any exit writes it ([flush]).
            true -> {
                val kept = write(buffer.text.toString(), force = true)
                exit(if (kept == Saved.Written) flush() else kept, then)
            }
            false -> then()
        }
    }

    /** Keep mine: write the buffer over the version on disk the banner showed. */
    fun overwrite() = viewModelScope.launch {
        when (val saved = write(buffer.text.toString(), force = true)) {
            // Changed again since: the banner stays, now about that version.
            Saved.Paused -> said("This note changed outside Accent again")
            else -> tell(saved)
        }
    }

    /** Say why a write failed, where nothing is waiting on it to ask instead. */
    private fun tell(saved: Saved) {
        if (saved is Saved.Failed) said(saved.why)
    }

    /**
     * Replace the buffer with disk text, discarding local edits without another save attempt. With
     * no file left to read, the edits go and the tab with them, as a file found gone closes it.
     */
    fun reload() {
        val open = _state.value.note ?: return
        val v = vault ?: return
        val ticket = shown.next()
        viewModelScope.launch {
            if (withContext(Dispatchers.IO) { v.exists(open.rel) }) {
                return@launch show(open.rel, ticket, back = open.back)
            }
            if (!shown.holds(ticket) || vault !== v) return@launch
            loadBuffer(open.text)
            // A folder deleted whole takes the tabs behind it too: the one to come forward is one
            // still there.
            dropGone(v)
            closeFront(ticket)
            said("\"${open.rel.substringAfterLast('/')}\" is no longer in this vault")
        }
    }

    /**
     * Write [text] back at [rel], a note deleted under it, its folder made again if that went too.
     * Blocking. A file there again meanwhile is a change on disk, as the desktop finds it, though
     * the look just before the write leaves a moment the desktop's own write does not.
     */
    private fun writeBack(v: Vault, rel: String, text: String): Etag {
        parentOf(rel).takeIf { it.isNotEmpty() }?.let { v.createDir(it) }
        v.stat(rel)?.let { throw AccentException.ChangedOnDisk(it) }
        return v.save(rel, text, null)
    }

    private suspend fun makeNote(v: Vault, rel: String, ticket: Int) {
        val made = withContext(Dispatchers.IO) { runCatching { v.createNote(rel, null) } }
        if (!shown.holds(ticket) || vault !== v) return
        made.onSuccess { leave { bring(rel, ticket, how = Arrival.Tab) } }
            .onFailure { fail("Cannot create this note", it) }
    }

    fun newNote(rel: String) {
        val v = vault ?: return
        val ticket = shown.next()
        viewModelScope.launch { makeNote(v, rel, ticket) }
    }

    /** Create or open the note at [template]'s target, including an existing daily note. */
    fun fromTemplate(template: String) {
        val v = vault ?: return
        val ticket = shown.next()
        viewModelScope.launch {
            val made = withContext(Dispatchers.IO) { runCatching { v.noteFromTemplate(template) } }
            if (!shown.holds(ticket) || vault !== v) return@launch
            made.onSuccess { rel ->
                // The file changed since the list was read; nothing was made.
                if (rel == null) return@onSuccess said("This template has no destination")
                leave { bring(rel, ticket, how = Arrival.Tab) }
            }.onFailure { fail("Cannot create this note", it) }
        }
    }

    /**
     * Create a missing linked note or open it if another writer created it first, a tab of its own
     * as every note Browse makes is.
     */
    fun create(rel: String) {
        val v = vault ?: return
        val ticket = shown.next()
        viewModelScope.launch {
            val exists = withContext(Dispatchers.IO) { v.exists(rel) }
            if (!shown.holds(ticket) || vault !== v) return@launch
            if (exists) leave { bring(rel, ticket, how = Arrival.Tab) } else makeNote(v, rel, ticket)
        }
    }

    // ----------------------------------------------------------------------- sync conflicts

    /**
     * Take the conflict copy as the note and delete it, once [leave] has written what was typed:
     * the text it replaces is what the core keeps as a conflict copy of its own, to be taken back.
     */
    fun keepTheirs(conflict: String) {
        val open = _state.value.note ?: return
        val ticket = shown.next()
        leave {
            val v = vault ?: return@leave
            val taken = withContext(Dispatchers.IO) {
                takeTheirs({ v.adoptConflict(open.rel, conflict) }, { v.delete(conflict) })
            }
            when (taken) {
                is Theirs.Failed -> return@leave fail("Cannot use the other version", taken.why)
                is Theirs.CopyKept -> fail("Other version applied. Cannot remove the conflict copy", taken.why)
                Theirs.Taken -> {}
            }
            show(open.rel, ticket, back = open.back)
            // The index has yet to hear that the copy went, so the banner is told, as on the
            // desktop.
            if (taken == Theirs.Taken) _state.update { s ->
                s.withNote(open.rel) { it.copy(conflicts = it.conflicts - conflict) }
            }
        }
    }

    /** Keep this note as it stands and delete the conflict copy. */
    fun keepMine(conflict: String) = viewModelScope.launch {
        val v = vault ?: return@launch
        val done = withContext(Dispatchers.IO) { runCatching { v.delete(conflict) } }
        done.onSuccess {
            _state.update { s -> s.withNote { it.copy(conflicts = it.conflicts - conflict) } }
        }.onFailure { fail("Cannot remove the conflict copy", it) }
    }

    private fun onConflict(original: String) = _state.update { s ->
        s.withNote(original) { it.copy(conflicts = emptyList()) }
    }.also { _state.value.note?.let { open -> refreshConflicts(open.rel) } }

    private fun refreshConflicts(rel: String) = viewModelScope.launch(Dispatchers.IO) {
        val v = vault ?: return@launch
        // Not read, the banner keeps what it shows.
        val found = runCatching { v.conflictsOf(rel) }
            .onFailure { logged("Cannot look for conflict copies", it) }
            .getOrNull() ?: return@launch
        publishFor(v) { s -> s.withNote(rel) { it.copy(conflicts = found) } }
    }

    // ------------------------------------------------------------------------------- search

    /** Search generation; ignore superseded responses, including errors. */
    private val asked = Latest()

    fun search(query: String) {
        val mine = asked.next()
        viewModelScope.launch(Dispatchers.IO) {
            val v = vault ?: return@launch
            val hits = if (query.isBlank()) Result.success(emptyList())
            else runCatching { v.search(query, 100u, false) }
                .onFailure { logged("Cannot search", it) }
            publishFor(v) { if (!asked.holds(mine)) it else it.answered(query, hits) }
        }
    }

    /** The query has been marked on the page. One-shot, the same way [said] is. */
    fun found() = _state.update { s -> s.withNote { it.copy(find = null) } }

    /** The rendered note has visited the requested heading or block. */
    fun anchored(rel: String, anchor: String) = _state.update { s ->
        s.withNote(rel) { if (it.anchor == anchor) it.copy(anchor = null) else it }
    }

    /** The rendered note has been put back where the reader was ([Open.scroll]). */
    fun placed() = _state.update { s -> s.withNote { it.copy(scroll = 0) } }

    /** Save rendered-note position across an editor visit. */
    fun keepPlace() = _state.update { s ->
        s.withNote { it.copy(scroll = backTo(it.rel, here).scroll) }
    }

    /** Toggle find for the open note or PDF; do nothing with no document open. */
    fun finding(on: Boolean) = _state.update { it.finding(on) }

    /** Toggle printing for the open note or PDF; its screen performs the print. */
    fun printing(on: Boolean) = _state.update { it.printing(on) }

    fun said(message: String?) = _state.update { it.copy(message = message) }

    // ------------------------------------------------------------------------------ helpers

    /** Reload a clean open note after external changes; show a conflict for local edits. */
    private fun onChanged(rel: String) {
        val v = vault ?: return
        val asked = _state.value.note?.takeIf { it.rel == rel } ?: return
        refreshConflicts(rel)
        viewModelScope.launch {
            val read = withContext(Dispatchers.IO) {
                runCatching { v.read(rel) }.onFailure { logged("Cannot read the note again", it) }
            }
            val note = read.getOrNull() ?: return@launch
            if (vault !== v) return@launch
            val now = _state.value.note
            val next = reread(asked, now, note, buffer.text) ?: return@launch
            // The buffer and the state in one step, as a note is opened. The conflicts are
            // refreshed off this thread meanwhile, so they are kept as they now stand.
            if (next.text != now?.text) loadBuffer(next.text)
            _state.update { s -> s.withNote(rel) { next.copy(conflicts = it.conflicts) } }
        }
    }

    /** Put a file's [text] in the buffer, the save of what was typed before it dropped. */
    private fun loadBuffer(text: String) {
        autosave.loaded()
        buffer.load(text)
    }

    /**
     * Release the vault off the UI thread; core drop may wait for indexing and language sessions.
     */
    private fun release(handle: Vault?) {
        val going = handle ?: return
        Thread({ going.close() }, "vault-close").start()
    }

    /** Say why [what] could not be done, and log it. */
    private fun fail(what: String, e: Throwable) = said(logged(what, e))

    /** Log why [what] could not be done; the words [failure] gives it, for whoever says them. */
    private fun logged(what: String, e: Throwable): String =
        failure(what, e).also { Log.w(Native.TAG, it, e) }

    override fun onCleared() {
        keepTabs()
        IndexingService.stop(getApplication())
        release(vault)
        vault = null
    }

    companion object {
        /** How long a pause in the typing is worth a write. The same second the desktop waits. */
        private const val SAVE_AFTER_MS = 1000L

        /** How often the tree catches up with a running walk. Often enough to watch it fill. */
        private const val RELIST_EVERY_MS = 700L

        fun parentOf(rel: String): String = rel.substringBeforeLast('/', "")
    }
}
