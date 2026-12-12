package io.github.stroblme.accent.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.stroblme.accent.Corpus
import io.github.stroblme.accent.R
import io.github.stroblme.accent.Recents
import io.github.stroblme.accent.Sorts
import io.github.stroblme.accent.VaultModel
import io.github.stroblme.accent.failure
import io.github.stroblme.accent.ffi.FileKind
import io.github.stroblme.accent.ffi.FileRow
import io.github.stroblme.accent.ffi.LinkedFile
import io.github.stroblme.accent.ffi.Order
import io.github.stroblme.accent.ffi.SearchHit
import io.github.stroblme.accent.ffi.Sort
import io.github.stroblme.accent.ffi.TagCount
import io.github.stroblme.accent.ffi.fuzzyRank
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

/** Search, file, tag, link and command pages, in chip order. */
private enum class Mode { Search, Files, Tags, Links, Command }

/**
 * Browse search results, files, tags, links, and commands. The field filters each page;
 * search hits pass their query to the opened note for highlighting.
 */
@Composable
fun BrowseScreen(
    model: VaultModel,
    /** The vault's root, whose name heads the tree. */
    root: String,
    children: Map<String, List<FileRow>>,
    expanded: Set<String>,
    /** What [children] are sorted by ([VaultState.order]). */
    order: Order,
    results: List<SearchHit>,
    /** The query [results] answer ([VaultState.searched]). */
    searched: String,
    /** Why [searched] could not be searched ([VaultState.searchFailed]). */
    searchFailed: String?,
    /** Bumped as the index takes in more files ([VaultState.revision]). */
    revision: Int,
    /** The walk is running, or was stopped, which is what [readingLine] says. */
    indexing: Boolean,
    paused: Boolean,
    front: String?,
    /** Whether [front] is a note, whose links go both ways: the files it links to too. */
    note: Boolean,
    openTag: String?,
    /** A saved search's query the panel opens on, on the Search page. */
    openQuery: String?,
    /** Whether a note or a PDF is in front, which is what Find and Print… act on. */
    printable: Boolean,
    onOpen: (rel: String, find: String?) -> Unit,
    onClose: () -> Unit,
) {
    // Only what applies to the document in front: Find and Print… want a note or a PDF, Close
    // Tab a document.
    val palette = Commands.filter {
        (it !== Find || printable) && (it !== CloseTab || front != null)
    } + listOfNotNull(Print.takeIf { printable })
    val pager = rememberPagerState(if (openTag != null) Mode.Tags.ordinal else 0) { Mode.entries.size }
    val scope = rememberCoroutineScope()
    // Which page the pager is nearest, which is what the field means and which chip is lit: both
    // follow the surface across, rather than waiting for it to land.
    val mode = Mode.entries[pager.currentPage]
    var query by remember { mutableStateOf(openQuery.orEmpty()) }
    // The ranking and the page and query it was ranked for, as places in [palette] or in [files].
    // Two pages are composed at once while one is being dragged in, and a file row drawn from a
    // command's place is a row that says the wrong thing.
    var ranked by remember { mutableStateOf(Ranked(Mode.Search, "", emptyList())) }
    // What the Files page's places are places in.
    var files by remember { mutableStateOf(Corpus()) }
    // What the Tags and Links pages list, asked for as the panel opens and as a tag is opened:
    // null until it has arrived, so a page still asking does not say there is nothing, and one
    // that could not be read says why instead.
    var tags by remember { mutableStateOf<Result<List<TagCount>>?>(null) }
    var tag by remember { mutableStateOf<TagCount?>(null) }
    var tagged by remember { mutableStateOf<Result<List<String>>?>(null) }
    var linked by remember { mutableStateOf<Result<List<String>>?>(null) }
    // A note's links going out rather than coming in, as the arrow on the Links page turns them.
    // The panel opens on the links coming in, as the desktop's window does: nothing keeps it.
    var outgoing by remember { mutableStateOf(false) }
    val out = outgoing && note
    var linkedOut by remember { mutableStateOf<Result<List<LinkedFile>>?>(null) }
    val outFiles = remember(linkedOut) { linkedOut?.getOrNull()?.map { it.relPath } }
    val unwritten = remember(linkedOut) {
        linkedOut?.getOrNull().orEmpty().filter { it.missing }.map { it.relPath }.toSet()
    }
    // The template command asking which template, and the ones it offers, listed in the
    // commands' place until one is picked.
    var picking by remember { mutableStateOf<Pair<Command, List<String>>?>(null) }
    // Their ranking, with the list its places are places in: the tags and a tag's notes share a
    // page, and a place drawn against the other list is a row naming the wrong thing.
    var listing by remember { mutableStateOf<Pair<List<*>, List<Int>>?>(null) }
    fun placesIn(list: List<*>?) = listing?.takeIf { it.first === list }?.second.orEmpty()
    val focus = remember { FocusRequester() }

    LaunchedEffect(Unit) {
        val all = model.tags()
        tags = all
        // By its count from the same list, so its heading reads as one opened here would; a tag
        // the index does not have yet, typed and not saved, has no notes to list.
        if (openTag != null) {
            tag = all.getOrNull()?.find { it.name == openTag } ?: TagCount(openTag, 0)
        }
    }
    LaunchedEffect(front) { linked = front?.let { model.linkedFrom(it) } }
    LaunchedEffect(front, out) {
        linkedOut = null
        linkedOut = front?.takeIf { out }?.let { model.linksFrom(it) }
    }
    LaunchedEffect(tag) {
        tagged = null
        tagged = tag?.let { model.filesWithTag(it.name) }
    }

    // Asked again as the walk reads more files, so a note it reaches while the query is up turns
    // up without the query being typed again.
    LaunchedEffect(query, mode, revision) { if (mode == Mode.Search) model.search(query) }

    // The switcher's names, read by the model as the page opens and again as the walk moves on.
    // Never waited for here: a keystroke or a batch restarting this page's effects cannot cut a
    // load short, and the rows already ranked stay up until the next ranking replaces them. The
    // folders git ignores are walked once a session, the first time the page is reached.
    val corpus by model.names.collectAsState()
    // Files is still growing while those folders are walked: said as a walk of the index says it.
    val growing by model.listing.collectAsState()
    val reading = indexing || (growing && mode == Mode.Files)
    var walked by remember { mutableStateOf(false) }
    LaunchedEffect(mode, revision) {
        if (mode != Mode.Files) return@LaunchedEffect
        model.loadNames(walkIgnored = !walked)
        walked = true
    }

    LaunchedEffect(query, mode, tags, tag, tagged, linked, out, outFiles, picking, corpus) {
        if (mode == Mode.Search) return@LaunchedEffect
        val choosing = mode == Mode.Command && picking != null
        if (mode == Mode.Tags || mode == Mode.Links || choosing) {
            val list = when {
                mode == Mode.Links -> if (out) outFiles else linked?.getOrNull()
                choosing -> picking?.second
                tag != null -> tagged?.getOrNull()
                else -> tags?.getOrNull()
            } ?: return@LaunchedEffect
            val names = list.map { if (it is TagCount) it.name else it as String }
            listing = list to withContext(Dispatchers.Default) { listed(query, names, ::fuzzy) }
            return@LaunchedEffect
        }
        val read = if (mode == Mode.Command) null else corpus ?: return@LaunchedEffect
        ranked = Ranked(mode, query, withContext(Dispatchers.Default) {
            val recent = model.recents.list(Recents.Kind.Notes)
            when {
                read == null -> {
                    val labels = palette.map { it.label }
                    val ranks = model.recents.ranks(Recents.Kind.Commands, labels)
                    fuzzyRank(query, labels, ranks).map { it.toInt() }
                }
                query.isBlank() -> recent.mapNotNull { read.find(it) }.take(50)
                // On the core's side, where the names already are: the query crosses, not them.
                else -> read.ranker.rank(query, recent).map { it.toInt() }
            }
        })
        // With the places it holds, in the same frame.
        if (read != null) files = read
    }

    // Reaching for a chip is reaching for the keyboard. Opening the screen is not: Search lands on
    // the tree, and a keyboard over it would be half the screen spent on nothing. This one waits
    // for the page to settle — half the screen taken away mid-swipe is taken away from a gesture
    // that has not finished.
    //
    // Only on the two pages the query is the point of: Tags and Links land on a list to read,
    // as Search lands on the tree, and the field is there for the reader who wants to narrow it.
    val landed = Mode.entries[pager.settledPage]
    LaunchedEffect(landed) {
        if (landed == Mode.Files || landed == Mode.Command) focus.requestFocus()
    }

    // Back from a tag is the list of tags, before it is the way out of the panel; and from the
    // templates, the commands.
    BackHandler(enabled = mode == Mode.Tags && tag != null) { tag = null }
    BackHandler(enabled = mode == Mode.Command && picking != null) { picking = null }

    // The chip of the page in front is kept on screen: five do not fit across a phone, and a row
    // scrolled away from the lit one no longer says which page this is.
    val chips = remember { Mode.entries.map { BringIntoViewRequester() } }
    LaunchedEffect(mode) { chips[mode.ordinal].bringIntoView() }

    // A query the page has no answer to yet. The bar for it waits a moment, since most answers
    // are in before it would have been seen, and one flashing at every keystroke says nothing.
    val asking = query.isNotBlank() && when (mode) {
        Mode.Search -> searched != query
        Mode.Files -> ranked.mode != mode || ranked.query != query
        else -> false
    }
    var slow by remember { mutableStateOf(false) }
    LaunchedEffect(asking) {
        slow = false
        if (!asking) return@LaunchedEffect
        delay(SLOW_MS)
        slow = true
    }
    val line = readingLine(paused)

    PullDownPanel(onClose) {
        ScreenBar("Browse")
        // Over every page, since every list here is drawn from the index: what is not read yet is
        // in none of them. A running walk says so with the start screen's bar alone, and a
        // stopped one, which has no bar, in words.
        line?.let { Status(it) }
        if (reading || slow) {
            LinearProgressIndicator(
                Modifier.fillMaxWidth().padding(start = Gutter, end = Gutter, bottom = 8.dp),
            )
        }
        HorizontalPager(state = pager, modifier = Modifier.weight(1f).fillMaxWidth()) { page ->
            val tab = Mode.entries[page]
            val rows = if (ranked.mode == tab) ranked.rows else emptyList()
            // Answered, and with nothing in it. Search's answer is the core's, the rest are ranked
            // here.
            val none = query.isNotBlank() && when (tab) {
                Mode.Search -> searched == query && results.isEmpty()
                Mode.Files -> ranked.mode == tab && ranked.query == query && rows.isEmpty()
                else -> false
            }
            if (tab == Mode.Tags) {
                val open = tag
                val all = tags?.getOrNull()
                val failed = tags.failed("Cannot list the tags")
                when {
                    open != null -> Notes(
                        heading = tagHeading(open),
                        notes = tagged?.getOrNull(),
                        rows = placesIn(tagged?.getOrNull()),
                        instead = tagged.failed("Cannot list the tag's notes"),
                        onBack = { tag = null },
                    ) { onOpen(it, null) }
                    failed != null -> Quiet(failed)
                    all?.isEmpty() == true -> Quiet("No tags. Add a #tag to a note.")
                    all != null -> Tags(all, placesIn(all)) {
                        tag = it
                        query = ""
                    }
                }
                return@HorizontalPager
            }
            val (asking, picks) = picking ?: (null to null)
            if (tab == Mode.Command && asking != null && picks != null) {
                val heading = asking.label.removeSuffix("…")
                Notes(heading, picks, placesIn(picks), onBack = { picking = null }) {
                    model.fromTemplate(it)
                    onClose()
                }
                return@HorizontalPager
            }
            if (tab == Mode.Links) {
                val to = front
                if (to == null) {
                    Quiet("Open a vault file to see its links.")
                    return@HorizontalPager
                }
                val links = if (out) outFiles else linked?.getOrNull()
                // Under the heading rather than in its place, so the arrow turning the links
                // round is there however few there are.
                val instead = (if (out) linkedOut else linked).failed("Cannot list the links")
                    ?: when {
                        links?.isEmpty() != true -> null
                        out -> "This note links to no file yet."
                        else -> "No notes link to this file yet."
                    }
                Notes(
                    heading = if (out) "Links from ${title(to)}" else "Links to ${title(to)}",
                    notes = links,
                    rows = placesIn(links),
                    instead = instead,
                    action = if (note) ({ Turn(out) { outgoing = !out } }) else null,
                    unwritten = if (out) unwritten else emptySet(),
                ) {
                    // Made as the switcher makes a note not created yet, and opened with Back
                    // to here as every other row is.
                    when {
                        out && it in unwritten -> model.create(it)
                        else -> model.openFrom(it)
                    }
                    onClose()
                }
                return@HorizontalPager
            }
            LazyColumn(Modifier.fillMaxSize(), reverseLayout = tab != Mode.Search) {
                when {
                    none -> item {
                        val failed = searchFailed?.takeIf { tab == Mode.Search }
                        Quiet(failed ?: nothingFound(indexing || growing, paused))
                    }
                    tab == Mode.Command -> items(rows, key = { it }) { i ->
                        val command = palette[i]
                        ListItem(
                            headlineContent = {
                                Text(command.label, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            },
                            colors = flatRow(),
                            modifier = Modifier.row {
                                model.recents.touch(Recents.Kind.Commands, command.label)
                                if (command === NewFromTemplate || command === TodaysNote) {
                                    scope.launch {
                                        val offered = pickable(command, model, onClose)
                                        picking = offered?.let { command to it }
                                    }
                                    query = ""
                                } else {
                                    command.run(model)
                                    onClose()
                                }
                            },
                        )
                    }
                    tab == Mode.Files -> items(rows, key = { it }) { i ->
                        val row = files.row(i)
                        ListItem(
                            headlineContent = {
                                Text(row.name, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            },
                            supportingContent = {
                                Text(row.rel, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
                            },
                            // At the row's end, what the note is not: the name alone reads as a
                            // file that is there, in the index.
                            trailingContent = when {
                                row.unwritten -> "Not created"
                                row.ignored -> "Ignored"
                                else -> null
                            }?.let { label ->
                                {
                                    Text(
                                        label,
                                        style = MaterialTheme.typography.labelMedium,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            },
                            colors = flatRow(),
                            modifier = Modifier.row {
                                if (row.unwritten) {
                                    model.create(row.rel)
                                    onClose()
                                } else {
                                    onOpen(row.rel, null)
                                }
                            },
                        )
                    }
                    query.isBlank() -> {
                        // The root's own path, which none of its rows has.
                        item(key = "") { VaultRow(File(root).name, order, model::sortFiles) }
                        rows(children, expanded, "", 0, model, onOpen)
                    }
                    // A file answers with one hit per occurrence, so the path alone is not a key:
                    // where in the file the hit sits is what tells two rows of one note apart.
                    else -> items(results, key = { "${it.relPath}:${it.at?.start}" }) { hit ->
                        ListItem(
                            headlineContent = { Text(hit.title ?: File(hit.relPath).name) },
                            // A query of qualifiers alone lists files, with no line to quote.
                            supportingContent = hit.snippet.takeIf { it.isNotEmpty() }?.let {
                                { Text(it, maxLines = 2, overflow = TextOverflow.Ellipsis) }
                            },
                            colors = flatRow(),
                            modifier = Modifier.row { onOpen(hit.relPath, marked(hit.snippet)) },
                        )
                    }
                }
            }
        }
        Row(
            Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = Gutter),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            for (choice in Mode.entries) {
                FilterChip(
                    modifier = Modifier.bringIntoViewRequester(chips[choice.ordinal]),
                    selected = mode == choice,
                    // The tap travels the same distance the thumb would have dragged, at the
                    // sideways token; a swipe settles on its own velocity, as a thrown page should.
                    onClick = {
                        scope.launch {
                            pager.animateScrollToPage(choice.ordinal, animationSpec = stepping())
                        }
                    },
                    label = { Text(choice.name) },
                )
            }
        }
        Field(
            value = query,
            onValue = { query = it },
            placeholder = when (mode) {
                Mode.Search -> "Search"
                Mode.Files -> "Find a file"
                Mode.Tags -> tag?.let { "Filter #${it.name}" } ?: "Find a tag"
                Mode.Links -> "Filter links"
                Mode.Command -> if (picking != null) "Find a template" else "Run a command"
            },
            modifier = Modifier.focusRequester(focus),
        )
    }
}

/**
 * The vault's name over its tree, as the desktop's Files pane has it, and at its end a chip naming
 * the order the tree is listed in, which opens the orders. The name gives way to the chip: a
 * ListItem measures its end first.
 */
@Composable
private fun VaultRow(name: String, order: Order, onSort: (Order) -> Unit) {
    var open by remember { mutableStateOf(false) }
    ListItem(
        headlineContent = {
            Text(
                name,
                style = MaterialTheme.typography.titleMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        },
        trailingContent = {
            Box {
                val (full, short) = named(order.sort)
                AssistChip(
                    onClick = { open = true },
                    label = { Text("$short ▾", maxLines = 1, softWrap = false) },
                    modifier = Modifier.semantics { contentDescription = "Sort files: $full" },
                )
                DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
                    for (sort in Sorts) {
                        DropdownMenuItem(
                            text = { Text(named(sort).first) },
                            leadingIcon = {
                                RadioButton(selected = sort == order.sort, onClick = null)
                            },
                            onClick = {
                                open = false
                                onSort(order.copy(sort = sort))
                            },
                        )
                    }
                    HorizontalDivider()
                    DropdownMenuItem(
                        text = { Text("Folders Among Files") },
                        leadingIcon = {
                            Checkbox(checked = order.foldersAmongFiles, onCheckedChange = null)
                        },
                        onClick = {
                            open = false
                            onSort(order.copy(foldersAmongFiles = !order.foldersAmongFiles))
                        },
                    )
                }
            }
        },
        colors = flatRow(),
    )
}

/** What the sort menu calls [sort], in the desktop's words, and the chip's shorter name for it. */
private fun named(sort: Sort): Pair<String, String> = when (sort) {
    Sort.NAME_ASC -> "File Name (A to Z)" to "Name A–Z"
    Sort.NAME_DESC -> "File Name (Z to A)" to "Name Z–A"
    Sort.MODIFIED_NEW -> "Modified Time (New to Old)" to "Modified New–Old"
    Sort.MODIFIED_OLD -> "Modified Time (Old to New)" to "Modified Old–New"
    // Not offered here ([Sorts]), and named as the desktop names them all the same.
    Sort.CREATED_NEW -> "Created Time (New to Old)" to "Created New–Old"
    Sort.CREATED_OLD -> "Created Time (Old to New)" to "Created Old–New"
}

/** Show tags by use count or query rank, with counts at the row end. */
@Composable
private fun Tags(tags: List<TagCount>, rows: List<Int>, onOpen: (TagCount) -> Unit) {
    LazyColumn(Modifier.fillMaxSize(), reverseLayout = true) {
        items(rows, key = { it }) { i ->
            val tag = tags[i]
            ListItem(
                headlineContent = {
                    Text("#${tag.name}", maxLines = 1, overflow = TextOverflow.Ellipsis)
                },
                trailingContent = {
                    Text(
                        "${tag.count}",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                },
                colors = flatRow(),
                modifier = Modifier.row { onOpen(tag) },
            )
        }
    }
}

/**
 * Show notes under [heading], with [notes] null while loading, [instead] saying why there are
 * none to show, [onBack] for navigation, [action] at the heading's end, and the [unwritten] ones,
 * nothing in the vault yet, marked as the desktop marks a link to nothing.
 */
@Composable
private fun Notes(
    heading: String,
    notes: List<String>?,
    rows: List<Int>,
    instead: String? = null,
    onBack: (() -> Unit)? = null,
    action: (@Composable () -> Unit)? = null,
    unwritten: Set<String> = emptySet(),
    onOpen: (String) -> Unit,
) {
    LazyColumn(Modifier.fillMaxSize()) {
        item(key = "heading") {
            val accent = MaterialTheme.colorScheme.primary
            ListItem(
                headlineContent = {
                    Text(
                        heading,
                        style = MaterialTheme.typography.titleMedium,
                        color = if (onBack == null) Color.Unspecified else accent,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                },
                leadingContent = onBack?.let { { Text("‹", color = accent) } },
                trailingContent = action,
                colors = flatRow(),
                modifier = onBack?.let { Modifier.row(it) } ?: Modifier,
            )
        }
        if (instead != null) item { Quiet(instead) }
        if (notes != null) items(rows, key = { notes[it] }) { i ->
            val rel = notes[i]
            val folder = VaultModel.parentOf(rel)
            ListItem(
                headlineContent = {
                    Text(
                        title(rel),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = if (rel in unwritten) {
                            Modifier.hinted(LocalContentColor.current)
                        } else {
                            Modifier
                        },
                    )
                },
                supportingContent = if (folder.isEmpty()) null else ({
                    Text(folder, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
                }),
                colors = flatRow(),
                modifier = Modifier.row { onOpen(rel) },
            )
        }
    }
}

/**
 * The arrow at the end of the Links heading: which way the links listed go, in to the note
 * ([out] false) or out of it, the desktop's ↙ and ↗; a tap turns it round.
 */
@Composable
private fun Turn(out: Boolean, onTurn: () -> Unit) {
    val next = if (out) "Show incoming links" else "Show outgoing links"
    TextButton(onClick = onTurn, modifier = Modifier.semantics { contentDescription = next }) {
        Text(if (out) "↗" else "↙")
    }
}

/**
 * Underline text in [ink] as the desktop's editor marks a link nothing answers to: a hairline at a
 * quarter of the text's colour, which `TextDecoration` cannot draw, its line being the text's own.
 */
private fun Modifier.hinted(ink: Color): Modifier = drawWithContent {
    drawContent()
    val y = size.height - 1.dp.toPx()
    drawLine(ink.copy(alpha = 0.25f), Offset(0f, y), Offset(size.width, y), 1.dp.toPx())
}

/** A ranking, and the page and the query it was ranked for. */
private data class Ranked(val mode: Mode, val query: String, val rows: List<Int>)

/** How long a query goes unanswered before the bar says it is still being looked for. */
private const val SLOW_MS = 200L

/** Status shown while indexing is paused with incomplete results. */
internal fun readingLine(paused: Boolean): String? =
    if (paused) "Indexing paused. Results may be incomplete." else null

/** What a query that matched nothing says: nothing yet, while the walk is running or stopped. */
internal fun nothingFound(indexing: Boolean, paused: Boolean): String = when {
    indexing -> "No results yet. Indexing is in progress."
    paused -> "No results in indexed files."
    else -> "No results."
}

/** A line over the lists about all of them, in the muted colour. */
@Composable
private fun Status(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.labelMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(start = Gutter, end = Gutter, bottom = 8.dp),
    )
}

/** Why a list could not be read, as [what] could not be done; `null` while it is read or coming. */
private fun Result<*>?.failed(what: String): String? =
    this?.exceptionOrNull()?.let { failure(what, it) }

/** What a page says in place of rows it does not have. */
@Composable
private fun Quiet(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(horizontal = Gutter, vertical = 16.dp),
    )
}

/** A tag opened, over its notes: which one, and how many carry it. */
internal fun tagHeading(tag: TagCount): String = "#${tag.name} · ${tag.count}"

/** A file as a row or a heading names it: a note by its name alone, as its bar does. */
internal fun title(rel: String): String = rel.substringAfterLast('/').removeSuffix(".md")

/**
 * Use list order for empty [query]; otherwise use [rank] with stable ties.
 * Avoid [fuzzy] for empty queries because it caps long lists.
 */
internal fun listed(query: String, names: List<String>, rank: (String, List<String>) -> List<Int>) =
    if (query.isBlank()) names.indices.toList() else rank(query, names)

/** The switcher's ranking with no recency, as a list page ranks its names. */
private fun fuzzy(query: String, names: List<String>): List<Int> =
    fuzzyRank(query, names, emptyList()).map { it.toInt() }

/** One directory's children, and recursively those of any that are open. */
private fun LazyListScope.rows(
    children: Map<String, List<FileRow>>,
    expanded: Set<String>,
    dir: String,
    depth: Int,
    model: VaultModel,
    onOpen: (rel: String, find: String?) -> Unit,
) {
    val here = children[dir].orEmpty()
    for (row in here) {
        item(key = row.relPath) {
            val open = row.relPath in expanded
            val name = File(row.relPath).name
            val mark = markOf(row)
            val muted = MaterialTheme.colorScheme.onSurfaceVariant
            ListItem(
                headlineContent = {
                    Text(
                        name,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        fontWeight = if (row.kind == FileKind.DIR) FontWeight.Medium else null,
                        // Dimmed as the desktop's tree dims them, search reaching none of them.
                        color = if (mark == RowMark.None) Color.Unspecified else muted,
                    )
                },
                leadingContent = {
                    if (mark == RowMark.Dangling) {
                        MarkIcon(R.drawable.ic_link_off, "Link to a missing file")
                    } else {
                        Text(
                            when {
                                row.kind == FileKind.DIR && open -> "▾"
                                row.kind == FileKind.DIR -> "▸"
                                row.kind == FileKind.PDF -> "◆"
                                else -> "·"
                            },
                            color = muted,
                        )
                    }
                },
                trailingContent = if (mark == RowMark.Alias) {
                    { MarkIcon(R.drawable.ic_link, "Link") }
                } else {
                    null
                },
                colors = flatRow(),
                modifier = Modifier
                    .padding(start = (depth * 12).dp)
                    .row {
                        when {
                            mark == RowMark.Dangling ->
                                model.said("Cannot open $name: the file it links to is missing")
                            row.kind == FileKind.DIR -> model.toggle(row.relPath)
                            else -> onOpen(row.relPath, null)
                        }
                    },
            )
        }
        if (row.kind == FileKind.DIR && row.relPath in expanded) {
            rows(children, expanded, row.relPath, depth + 1, model, onOpen)
        }
    }
}

/** How the tree marks a row beside its kind, as the desktop's does (DESIGN.md, Files). */
internal enum class RowMark {
    None,
    /** A symlink whose file is missing, which nothing opens. */
    Dangling,
    /** A second path to a file another row holds, which opens that file. */
    Alias,
    /** A row the index does not hold, such as a file in a folder git ignores, dimmed alone. */
    Unindexed,
}

internal fun markOf(row: FileRow): RowMark = when {
    row.dangling -> RowMark.Dangling
    row.alias -> RowMark.Alias
    row.id == 0L -> RowMark.Unindexed
    else -> RowMark.None
}

/** A row's mark, at the size of the glyphs beside it and in their muted colour. */
@Composable
private fun MarkIcon(icon: Int, description: String) = Icon(
    painterResource(icon),
    contentDescription = description,
    modifier = Modifier.size(16.dp),
    tint = MaterialTheme.colorScheme.onSurfaceVariant,
)

/** What the palette can do here. Everything a phone has no place for is simply not in the list. */
class Command(val label: String, val run: (VaultModel) -> Unit)

/**
 * Offer templates for New from Template… and dated targets for Today's Note.
 * A selection creates or opens its note ([VaultModel.fromTemplate]).
 */
val NewFromTemplate = Command("New from Template…") {}
val TodaysNote = Command("Today's Note") {}

/** Return templates offered by [command], or null when no choice is needed. */
private suspend fun pickable(command: Command, model: VaultModel, onClose: () -> Unit): List<String>? {
    val today = command === TodaysNote
    val found = (if (today) model.dailyTemplates() else model.templateTargets()) ?: return null
    val dir = model.templatesDir()
    when {
        found.isEmpty() && today -> model.said(
            "No template has a dated destination. Add accent-target: Daily/{{date}}.md to one in $dir",
        )
        found.isEmpty() -> model.said(
            "No template has a destination. Add accent-target: to one in $dir",
        )
        today && found.size == 1 -> model.fromTemplate(found.single())
        else -> return found
    }
    onClose()
    return null
}

/** Open find for the front note or PDF, searching within that document. */
val Find = Command("Find") { it.finding(true) }

/** Close the tab in front, the one used before it coming forward. */
val CloseTab = Command("Close Tab") { it.closeTab() }

val Commands = listOf(
    Command("New Note") { it.newNote(newName()) },
    NewFromTemplate,
    TodaysNote,
    Find,
    Command("Reload Vault") { it.reloadVault() },
    CloseTab,
    Command("Close Vault") { it.closeVault() },
)

/** Offer system Print… for the front document; it also supports Save as PDF. */
val Print = Command("Print…") { it.printing(true) }

private fun newName(): String {
    val stamp = java.text.SimpleDateFormat("yyyy-MM-dd HHmm", java.util.Locale.US)
        .format(java.util.Date())
    return "Untitled $stamp.md"
}

/**
 * The text a search row marks, which the page's own find marks again on opening it: the query
 * folds case, accents and line breaks, so the note's own spelling of its text is what the page
 * holds. Null for a row that marks none, a title's hit or a file a qualifier listed, which opens
 * at its top.
 */
private fun marked(snippet: String): String? =
    snippet.substringAfter('«', "").substringBefore('»', "").takeIf { it.isNotEmpty() }
