package com.aerotab.mobile

import android.os.Build
import android.os.Bundle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.aerotab.mobile.nav.AeroTabNavHost
import com.aerotab.mobile.ui.keychain.LockScreen
import com.aerotab.mobile.ui.theme.AeroTabTheme
import com.aerotab.mobile.ui.theme.TerminalThemes
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** FragmentActivity is required by AndroidX BiometricPrompt. */
class MainActivity : FragmentActivity() {
    private val graph get() = (application as AeroTabApplication).graph

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        setContent {
            val scope = rememberCoroutineScope()
            val lockState by graph.lock.state.collectAsStateWithLifecycle()
            var themeMode by remember { mutableStateOf("system") }
            var terminalThemeId by remember { mutableStateOf(TerminalThemes.AeroSlate.id) }
            var fontSizeSp by remember { mutableFloatStateOf(14f) }

            LaunchedEffect(Unit) {
                graph.lock.refresh()
                withContext(Dispatchers.IO) {
                    themeMode = graph.core.getPref("themeMode") ?: "system"
                    terminalThemeId = graph.core.getPref("terminalTheme") ?: TerminalThemes.AeroSlate.id
                    fontSizeSp = graph.core.getPref("fontSizeSp")?.toFloatOrNull() ?: 14f
                }
                graph.sessions.applyThemeToAll(TerminalThemes.byId(terminalThemeId))
            }

            LaunchedEffect(lockState.locked) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    setRecentsScreenshotEnabled(!lockState.locked)
                }
                if (!lockState.locked) {
                    graph.bootstrapSyncIfConfigured()
                }
            }

            val darkOverride = when (themeMode) {
                "dark" -> true
                "light" -> false
                else -> null
            }

            AeroTabTheme(darkTheme = darkOverride) {
                Box(Modifier.fillMaxSize()) {
                    if (lockState.known) {
                        AeroTabNavHost(
                            graph = graph,
                            themeMode = themeMode,
                            terminalThemeId = terminalThemeId,
                            fontSizeSp = fontSizeSp,
                            onChangeThemeMode = { m ->
                                themeMode = m
                                scope.launch(Dispatchers.IO) { graph.core.setPref("themeMode", m) }
                            },
                            onChangeTerminalTheme = { id ->
                                terminalThemeId = id
                                graph.sessions.applyThemeToAll(TerminalThemes.byId(id))
                                scope.launch(Dispatchers.IO) { graph.core.setPref("terminalTheme", id) }
                            },
                            onChangeFontSize = { sp ->
                                fontSizeSp = sp
                                scope.launch(Dispatchers.IO) { graph.core.setPref("fontSizeSp", sp.toString()) }
                            },
                        )
                    }
                    AnimatedVisibility(
                        visible = lockState.locked,
                        enter = EnterTransition.None,
                        exit = fadeOut(),
                    ) {
                        LockScreen(lockManager = graph.lock, lockState = lockState)
                    }
                }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        graph.lock.onForeground()
    }

    override fun onStop() {
        super.onStop()
        if (!isChangingConfigurations) {
            graph.lock.onBackground()
        }
    }
}
