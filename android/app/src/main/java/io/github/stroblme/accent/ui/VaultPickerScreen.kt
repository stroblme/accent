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
import androidx.compose.foundation.lazy.LazyRow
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
import io.github.stroblme.accent.vaultFileOf
import io.github.stroblme.accent.volumePath
import java.io.File
import java.io.FileNotFoundException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * Use the system picker to name a vault folder, then open its real path, or open a vault from
 * Vaults or a file from Recent files, one from another app through [onFile].
 * All-files access is required for symlinked Syncthing vaults (MOBILE_DESIGN.md, Architecture).
 */
@Composable
fun VaultPickerScreen(model: VaultModel, onFile: (Uri) -> Unit) {
    val context = LocalContext.current
    var granted by remember { mutableStateOf(hasAllFiles()) }
    // Last used first; the entries the vaults' list kept for files before [Recents.Kind.Files] are
    // left out.
    val vaults = remember { model.recents.list(Recents.Kind.Vaults).filter(::isVault) }
    // The files opened in any vault and from other apps, those whose path or grant is gone left out.
    var recent by remember { mutableStateOf(model.recents.list(Recents.Kind.Files)) }
    val files by produceState(emptyList<RecentRow>(), recent) {
        value = withContext(Dispatchers.IO) {
            recent.filter { present(context, it) }.map { rowOf(context, it) }
        }
    }
    val scope = rememberCoroutineScope()

    /**
     * Open a remembered file, in its vault or as one sent by another app, or say why it cannot be,
     * taking it off Recent files only once it has gone for good ([gone]).
     */
    fun reopen(entry: String) = scope.launch {
        val inVault = vaultFileOf(entry)
        val failed = withContext(Dispatchers.IO) {
            if (inVault != null) {
                val (root, rel) = inVault
                val why = FileNotFoundException("$rel is no longer in ${File(root).name}")
                if (File(root, rel).exists()) null else why to true
            } else {
                val uri = Uri.parse(entry)
                // The call [LoosePdfScreen] reads it with, so a file it could open is never dropped.
                runCatching { context.contentResolver.openInputStream(uri)!!.close() }.exceptionOrNull()
                    ?.let { it to gone(context, uri, it) }
            }
        }
        if (failed == null) {
            if (inVault != null) model.open(inVault.first, inVault.second) else onFile(Uri.parse(entry))
            return@launch
        }
        val (why, lost) = failed
        if (lost) {
            model.recents.drop(Recents.Kind.Files, entry)
            recent = model.recents.list(Recents.Kind.Files)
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
        // The margin is each part's own, so the strip of files can run to the screen's edges.
        val margin = Modifier.padding(horizontal = 24.dp)
        Column(
            Modifier.fillMaxSize().padding(padding),
            verticalArrangement = Arrangement.Center,
        ) {
            Column(margin) {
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
            }

            if (vaults.isNotEmpty()) {
                Spacer(Modifier.height(32.dp))
                Caption("Vaults", margin)
                // Measured after the files below, so a long list scrolls rather than pushing
                // them off the screen.
                LazyColumn(margin.weight(1f, fill = false)) {
                    items(vaults, key = { it }) { root ->
                        ListItem(
                            headlineContent = { Text(File(root).name) },
                            supportingContent = {
                                Text(root, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
                            },
                            leadingContent = {
                                Icon(
                                    painterResource(R.drawable.ic_folder),
                                    contentDescription = "Vault",
                                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            },
                            colors = flatRow(),
                            modifier = Modifier.row { model.open(root) },
                        )
                    }
                }
            }

            if (files.isNotEmpty()) {
                Spacer(Modifier.height(24.dp))
                Caption("Recent files", margin)
                LazyRow(contentPadding = PaddingValues(horizontal = 24.dp)) {
                    items(files, key = { it.entry }) { row ->
                        ListItem(
                            headlineContent = {
                                Text(row.name, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            },
                            supportingContent = {
                                Text(row.where, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            },
                            colors = flatRow(),
                            modifier = Modifier.width(FileWidth).row { reopen(row.entry) },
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

/** A recent file's width in its row: about two words of a name, so the next one shows it is there. */
private val FileWidth = 160.dp

/** The muted caption over a list. */
@Composable
private fun Caption(text: String, modifier: Modifier) = Text(
    text,
    modifier,
    style = MaterialTheme.typography.labelMedium,
    color = MaterialTheme.colorScheme.onSurfaceVariant,
)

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

/**
 * Whether the file [entry] of Recent files names is still there to list: its path, or for a file
 * kept by a provider's URI the grant it was kept by.
 */
private fun present(context: Context, entry: String): Boolean {
    vaultFileOf(entry)?.let { (root, rel) -> return File(root, rel).exists() }
    val uri = Uri.parse(entry)
    if (uri.scheme == "file") return File(uri.path.orEmpty()).exists()
    return context.contentResolver.persistedUriPermissions.any { it.uri == uri && it.isReadPermission }
}

/** A file of Recent files: the entry it opens, its name and where it is. */
private class RecentRow(val entry: String, val name: String, val where: String)

/**
 * The row for [entry]: a vault's file by its name and the vault's, a file from another app by its
 * name and the folder it is in. A file kept by its URI is named and placed by its provider, which
 * is a call to the provider.
 */
@Suppress("DEPRECATION")
private fun rowOf(context: Context, entry: String): RecentRow {
    vaultFileOf(entry)?.let { (root, rel) -> return RecentRow(entry, File(rel).name, File(root).name) }
    val uri = Uri.parse(entry)
    val path = uri.path?.takeIf { uri.scheme == "file" }
    if (path != null) return RecentRow(entry, File(path).name, File(path).parentFile?.name.orEmpty())
    val apps = context.packageManager
    val provider = uri.authority?.let { apps.resolveContentProvider(it, 0) }
    return RecentRow(
        entry,
        displayName(context, uri) ?: uri.lastPathSegment.orEmpty(),
        provider?.loadLabel(apps)?.toString() ?: uri.authority.orEmpty(),
    )
}
