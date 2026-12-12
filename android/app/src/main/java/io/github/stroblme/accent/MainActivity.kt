package io.github.stroblme.accent

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.collectAsState
import androidx.lifecycle.lifecycleScope
import io.github.stroblme.accent.ui.AccentTheme
import io.github.stroblme.accent.ui.HomeScreen
import io.github.stroblme.accent.ui.LoosePdfScreen
import io.github.stroblme.accent.ui.VaultPickerScreen
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch

/** Launcher starts a vault editor; a `VIEW` intent starts a standalone PDF viewer. */
class MainActivity : ComponentActivity() {
    private val model: VaultModel by viewModels()

    /**
     * PDF selected by a `VIEW` intent or picked from the welcome screen's Recent. Activity state
     * lets [onNewIntent] update it outside composition.
     */
    private var loose by mutableStateOf<Uri?>(null)

    /** [loose] came from Recent, which Back returns to; one another app sent is left for it. */
    private var picked by mutableStateOf(false)

    /** The grants [loose]'s intent carried, which Recent may keep it by ([reopenable]). */
    private var grants = 0

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        loose = intent.pdfUri()
        grants = intent.flags
        // Before anything is drawn, so the picker does not flash up on the way to the vault.
        if (loose == null) model.start()
        setContent {
            AccentTheme {
                val state by model.state.collectAsState()
                val pdf = loose
                when {
                    pdf != null -> {
                        BackHandler(enabled = picked) { loose = null }
                        LoosePdfScreen(uri = pdf, onOpened = { keep(pdf) })
                    }
                    state.root == null -> VaultPickerScreen(model) {
                        loose = it
                        picked = true
                        grants = 0
                    }
                    else -> HomeScreen(model)
                }
            }
        }
    }

    /** List [uri] in Recent if it can be opened again, off the main thread: its provider is asked. */
    private fun keep(uri: Uri) {
        val flags = grants
        lifecycleScope.launch(Dispatchers.IO) {
            reopenable(applicationContext, uri, flags)?.let { model.recents.touch(Recents.Kind.Files, it) }
        }
    }

    /**
     * Apply a new `VIEW` intent for its PDF, and the launcher's for the vault; other intents, the
     * indexing notification's among them, retain the current screen.
     */
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        // The launcher reaches a task another app's PDF started this way. That PDF has no way
        // back of its own, so it gives way to the vault; one picked from Recent files keeps Back.
        if (intent.action == Intent.ACTION_MAIN) {
            if (!picked) loose = null
            model.start()
            return
        }
        val pdf = intent.pdfUri() ?: return
        setIntent(intent)
        loose = pdf
        picked = false
        grants = intent.flags
    }

    /** Where the reader is in the front tab changes without a state change to write it on. */
    override fun onStop() {
        super.onStop()
        model.keepTabs()
    }

    override fun onResume() {
        super.onResume()
        // Nothing reaches an unwatched vault on its own, so this is where it catches up with
        // whatever Syncthing did while the app was in the background.
        if (model.state.value.root != null) model.rescan()
    }
}

private fun Intent.pdfUri(): Uri? =
    if (action == Intent.ACTION_VIEW) data else null
