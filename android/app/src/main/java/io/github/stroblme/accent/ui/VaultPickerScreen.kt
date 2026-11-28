package io.github.stroblme.accent.ui

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import io.github.stroblme.accent.R
import io.github.stroblme.accent.Recents
import io.github.stroblme.accent.VaultModel
import io.github.stroblme.accent.failure
import io.github.stroblme.accent.isVault
import io.github.stroblme.accent.volumePath
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * Use the system picker to name a vault folder, then open its real path, or open a vault or a
 * file from Recent, a file through [onFile].
 * All-files access is required for symlinked Syncthing vaults (MOBILE_DESIGN.md, Architecture).
 */
@Composable
fun VaultPickerScreen(model: VaultModel, onFile: (Uri) -> Unit) {
    val context = LocalContext.current
    var granted by remember { mutableStateOf(hasAllFiles()) }
    // Vaults and the files other apps opened, last used first.
    var recent by remember { mutableStateOf(model.recents.list(Recents.Kind.Opened)) }
    val rows by produceState(recent.map { rowOf(context, it, asked = false) }, recent) {
        value = withContext(Dispatchers.IO) { recent.map { rowOf(context, it, asked = true) } }
    }
    val scope = rememberCoroutineScope()

    /**
     * Open a remembered file, or say why it cannot be, taking it off Recent only once it has gone
     * for good ([gone]).
     */
    fun reopen(entry: String) = scope.launch {
        val uri = Uri.parse(entry)
        val failed = withContext(Dispatchers.IO) {
            // The call [LoosePdfScreen] reads it with, so a file it could open is never dropped.
            runCatching { context.contentResolver.openInputStream(uri)!!.close() }.exceptionOrNull()
                ?.let { it to gone(context, uri, it) }
        }
        val (why, lost) = failed ?: return@launch onFile(uri)
        if (lost) {
            model.recents.drop(Recents.Kind.Opened, entry)
            recent = model.recents.list(Recents.Kind.Opened)
        }
        model.said(failure("Cannot open this file", why))
    }

    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        uri?.let { model.open(pathOf(it)) }
    }

    // A folder that could not be opened comes back here, and this is where it says why.
    val snackbar = remember { SnackbarHostState() }
    val message = model.state.collectAsState().value.message
    message?.let {
        LaunchedEffect(it) {
            snackbar.showSnackbar(it)
            model.said(null)
        }
    }

    Scaffold(snackbarHost = { SnackbarHost(snackbar) }) { padding ->
        Column(
            Modifier.fillMaxSize().padding(padding).padding(horizontal = 24.dp),
            verticalArrangement = Arrangement.Center,
        ) {
            Text("Accent", style = MaterialTheme.typography.headlineSmall)
            Spacer(Modifier.height(8.dp))
            Text(
                "Choose your notes folder.",
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(24.dp))

            if (!granted) {
                Text(
                    "Accent needs access to all files to read and edit your notes. " +
                        "Accent does not upload your notes.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Spacer(Modifier.height(12.dp))
                FilledTonalButton(onClick = {
                    context.startActivity(Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION))
                }) { Text("Allow access") }
                Spacer(Modifier.height(24.dp))
            }

            Button(onClick = { pick.launch(null) }, enabled = true) { Text("Choose folder") }

            if (rows.isNotEmpty()) {
                Spacer(Modifier.height(32.dp))
                Text("Recent", style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
                LazyColumn {
                    items(rows, key = { it.entry }) { row ->
                        ListItem(
                            headlineContent = { Text(row.name) },
                            supportingContent = {
                                Text(row.where, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
                            },
                            leadingContent = {
                                Icon(
                                    painterResource(if (row.vault) R.drawable.ic_folder else R.drawable.ic_file),
                                    contentDescription = if (row.vault) "Vault" else "File",
                                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            },
                            colors = flatRow(),
                            modifier = Modifier.row {
                                if (row.vault) model.open(row.entry) else reopen(row.entry)
                            },
                        )
                    }
                }
            }
        }
    }
    // Answered in Settings, in another activity: this screen only learns of it on the way back.
    LifecycleResumeEffect(Unit) {
        granted = hasAllFiles()
        onPauseOrDispose {}
    }
}

private fun hasAllFiles(): Boolean =
    Build.VERSION.SDK_INT < Build.VERSION_CODES.R || Environment.isExternalStorageManager()

/** Resolve a tree URI document ID to a shared-storage or removable-volume path. */
private fun pathOf(uri: Uri): String = volumePath(
    android.provider.DocumentsContract.getTreeDocumentId(uri),
    Environment.getExternalStorageDirectory().absolutePath,
)

/**
 * Whether a remembered file at [uri] that failed to open with [why] has gone for good: its path
 * is no longer there, or the grant it was kept by has been taken back. A read that failed for any
 * other reason, a provider that is offline among them, leaves it listed.
 */
private fun gone(context: Context, uri: Uri, why: Throwable): Boolean {
    if (uri.scheme == "file") return !File(uri.path.orEmpty()).exists()
    if (why is SecurityException) return true
    return context.contentResolver.persistedUriPermissions.none { it.uri == uri && it.isReadPermission }
}

/** A row of Recent: the entry it opens, whether that is a vault, its name and where it is. */
private class RecentRow(val entry: String, val vault: Boolean, val name: String, val where: String)

/**
 * The row for [entry]: a vault by its folder's name and path, a file by its name and the folder
 * it is in. A file kept by its URI is named by its provider and placed by the provider's own name
 * once they are [asked], which is a call to the provider, and by its URI until then.
 */
@Suppress("DEPRECATION")
private fun rowOf(context: Context, entry: String, asked: Boolean): RecentRow {
    if (isVault(entry)) return RecentRow(entry, vault = true, File(entry).name, entry)
    val uri = Uri.parse(entry)
    val path = uri.path?.takeIf { uri.scheme == "file" }
    if (path != null) return RecentRow(entry, vault = false, File(path).name, File(path).parent.orEmpty())
    val apps = context.packageManager
    val name = if (asked) displayName(context, uri) else null
    val provider = if (asked) uri.authority?.let { apps.resolveContentProvider(it, 0) } else null
    return RecentRow(
        entry,
        vault = false,
        name ?: uri.lastPathSegment.orEmpty(),
        provider?.loadLabel(apps)?.toString() ?: uri.authority.orEmpty(),
    )
}
