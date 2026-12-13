package io.github.stroblme.accent.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectable
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.stroblme.accent.Arrival
import io.github.stroblme.accent.Doc
import io.github.stroblme.accent.Open
import io.github.stroblme.accent.R
import io.github.stroblme.accent.Tab
import io.github.stroblme.accent.VaultModel

/**
 * The tabs as plain rows, the one in [front] and those behind it ([tabs]) by when each was last
 * used: a tap brings one forward, ✕ or a swipe sideways closes it (MOBILE_DESIGN.md, Tabs). A file
 * at the root of the vault called [vault] has the vault's name for its folder.
 */
@Composable
fun TabsScreen(
    model: VaultModel,
    vault: String,
    front: Doc?,
    tabs: List<Tab>,
    onNewTab: () -> Unit,
    onClose: () -> Unit,
) {
    val rows = listOfNotNull(front?.rel) + tabs.map { it.rel }
    // Closing the front waits on its edits being written, and edits that cannot be asks first.
    val holding = (front as? Open)?.let { it.leaving || it.unsaved != null } == true
    PullDownPanel(onClose) {
        ScreenBar("Tabs")
        // From the foot up, as Files lists the recent files: the front nearest the thumb, the
        // one used before it just above.
        LazyColumn(Modifier.weight(1f), reverseLayout = true) {
            items(rows, key = { it }) { rel ->
                val inFront = rel == front?.rel
                // The front closes as Close Tab does, the tab used before it coming forward.
                val close = { if (inFront) model.closeTab() else model.dropTab(rel) }
                val swipe = rememberSwipeToDismissBoxState()
                // A close held by those edits puts its row back once answered, if the tab is
                // still open: swiped away, it would otherwise stay a gap in the list.
                if (inFront) LaunchedEffect(holding) { if (!holding) swipe.reset() }
                SwipeToDismissBox(swipe, backgroundContent = {}, onDismiss = { close() }) {
                    TabRow(
                        rel,
                        VaultModel.parentOf(rel).ifEmpty { vault },
                        inFront,
                        onPick = {
                            if (!inFront) model.openFile(rel, how = Arrival.Tab)
                            onClose()
                        },
                        onClose = close,
                    )
                }
            }
        }
        // Each a word: they act on every tab, not on one of the rows above them.
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            TextButton(onClick = {
                model.closeAll()
                onClose()
            }) { Text("Close All") }
            TextButton(onClick = onNewTab) { Text("New Tab") }
        }
    }
}

/**
 * A tab by its file's whole name, its [folder] under it so every row has two lines, the front's in
 * the accent. Each row is a tab to accessibility services, the front the one selected.
 */
@Composable
private fun TabRow(
    rel: String,
    folder: String,
    inFront: Boolean,
    onPick: () -> Unit,
    onClose: () -> Unit,
) {
    ListItem(
        headlineContent = {
            Text(
                rel.substringAfterLast('/'),
                color = if (inFront) MaterialTheme.colorScheme.primary else Color.Unspecified,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        },
        supportingContent = { Text(folder, maxLines = 1, overflow = TextOverflow.MiddleEllipsis) },
        trailingContent = {
            IconButton(onClick = onClose) {
                Icon(painterResource(R.drawable.ic_close), contentDescription = "Close tab")
            }
        },
        colors = flatRow(),
        modifier = Modifier.selectable(selected = inFront, role = Role.Tab, onClick = onPick),
    )
}
