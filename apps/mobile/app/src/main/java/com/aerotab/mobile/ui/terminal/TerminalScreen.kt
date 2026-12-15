package com.aerotab.mobile.ui.terminal

import android.content.ClipboardManager
import android.graphics.Typeface
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.SwapHoriz
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.aerotab.mobile.data.AppGraph
import com.aerotab.mobile.session.SessionState
import com.aerotab.mobile.ui.theme.TerminalColorTheme
import org.connectbot.terminal.Terminal

@Composable
fun TerminalScreen(
    graph: AppGraph,
    theme: TerminalColorTheme,
    fontSizeSp: Float,
    onBackToHosts: () -> Unit,
    onOpenSftp: (String) -> Unit,
    onOpenForwards: () -> Unit,
    onEditSnippet: (String?) -> Unit,
) {
    val sessions by graph.sessions.sessions.collectAsStateWithLifecycle()
    val activeId by graph.sessions.activeSessionId.collectAsStateWithLifecycle()
    val activePrompt by graph.sessions.promptBroker.activePrompt.collectAsStateWithLifecycle()
    val activeSession = sessions.firstOrNull { it.id == activeId } ?: sessions.lastOrNull()
    val context = LocalContext.current
    var showSnippets by remember { mutableStateOf(false) }

    if (activeSession == null) {
        Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier.fillMaxSize().safeDrawingPadding(),
        ) {
            Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("No active terminal sessions", style = MaterialTheme.typography.titleMedium)
                TextButton(onClick = onBackToHosts) { Text("Select a Host") }
            }
        }
        return
    }

    val state by activeSession.state.collectAsStateWithLifecycle()
    val modifiers = remember(activeSession.id) { StickyModifiers() }
    val focus = remember(activeSession.id) { FocusRequester() }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(theme.background)
            .safeDrawingPadding()
            .imePadding(),
    ) {
        // Multi-session tab bar + SFTP / Forward actions
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 2.dp),
        ) {
            IconButton(onClick = onBackToHosts) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Hosts", tint = theme.foreground)
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                modifier = Modifier.weight(1f).horizontalScroll(rememberScrollState()),
            ) {
                sessions.forEach { sess ->
                    val selected = sess.id == activeSession.id
                    Surface(
                        color = if (selected) theme.keyCap else theme.background,
                        shape = RoundedCornerShape(8.dp),
                        modifier = Modifier.clickable { graph.sessions.selectSession(sess.id) },
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier.padding(start = 10.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                        ) {
                            Text(
                                sess.profile.name,
                                color = if (selected) theme.accent else theme.foreground.copy(alpha = 0.7f),
                                fontSize = 12.sp,
                            )
                            Spacer(Modifier.width(4.dp))
                            Icon(
                                Icons.Default.Close,
                                contentDescription = "Close Tab",
                                tint = theme.foreground.copy(alpha = 0.7f),
                                modifier = Modifier
                                    .size(16.dp)
                                    .clickable { graph.sessions.closeSession(sess.id) },
                            )
                        }
                    }
                }
            }
            IconButton(onClick = { onOpenSftp(activeSession.profile.id) }) {
                Icon(Icons.Default.Folder, contentDescription = "SFTP", tint = theme.foreground)
            }
            IconButton(onClick = onOpenForwards) {
                Icon(Icons.Default.SwapHoriz, contentDescription = "Port Forwarding", tint = theme.foreground)
            }
        }

        // Bundle a true fixed-width monospace font so Chinese Android ROMs that map
        // Typeface.MONOSPACE to a proportional system font (e.g. MiSans) render aligned cells.
        val terminalTypeface = remember(context) {
            runCatching { Typeface.createFromAsset(context.assets, "fonts/terminal_mono.ttf") }
                .getOrElse { Typeface.MONOSPACE }
        }

        // Terminal viewport keeps ended scrollback readable; status uses a compact chip, never full-screen overlay.
        Box(modifier = Modifier.weight(1f).fillMaxWidth().background(theme.background)) {
            Terminal(
                terminalEmulator = activeSession.emulator,
                modifier = Modifier.fillMaxSize().padding(start = 8.dp, end = 4.dp, top = 4.dp),
                typeface = terminalTypeface,
                initialFontSize = fontSizeSp.sp,
                backgroundColor = theme.background,
                foregroundColor = theme.foreground,
                keyboardEnabled = state is SessionState.Connected,
                showSoftKeyboard = state is SessionState.Connected,
                focusRequester = focus,
                modifierManager = modifiers,
            )

            when (val st = state) {
                SessionState.Connecting -> {
                    Surface(
                        shape = RoundedCornerShape(16.dp),
                        color = MaterialTheme.colorScheme.surfaceContainerHigh,
                        modifier = Modifier.align(Alignment.TopCenter).padding(top = 8.dp),
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                        ) {
                            CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp)
                            Spacer(Modifier.width(8.dp))
                            Text("Connecting to ${activeSession.profile.host}...", fontSize = 12.sp)
                        }
                    }
                }
                is SessionState.Ended, is SessionState.Failed -> {
                    val label = if (st is SessionState.Failed) "[failed: ${st.error}]" else "[session ended]"
                    Surface(
                        shape = RoundedCornerShape(16.dp),
                        color = MaterialTheme.colorScheme.surfaceContainerHigh,
                        modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = 8.dp),
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier.padding(start = 12.dp, end = 4.dp, top = 2.dp, bottom = 2.dp),
                        ) {
                            Text(label, fontSize = 12.sp)
                            TextButton(onClick = { activeSession.reconnect() }) { Text("Reconnect") }
                            TextButton(onClick = { graph.sessions.closeSession(activeSession.id) }) { Text("Close") }
                        }
                    }
                }
                SessionState.Connected -> {}
            }
        }

        AccessoryKeyBar(
            emulator = activeSession.emulator,
            modifiers = modifiers,
            theme = theme,
            onPaste = {
                val clip = context.getSystemService(ClipboardManager::class.java)?.primaryClip
                val text = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()
                if (!text.isNullOrEmpty()) {
                    activeSession.sendText(text)
                }
            },
            onOpenSnippets = { showSnippets = true },
        )
    }

    PromptDialogs(prompt = activePrompt, broker = graph.sessions.promptBroker)

    if (showSnippets) {
        SnippetSheet(
            graph = graph,
            onRunSnippet = { rec ->
                val payload = if (rec.appendNewline) "${rec.command}\r" else rec.command
                activeSession.sendText(payload)
            },
            onEditSnippet = onEditSnippet,
            onDismiss = { showSnippets = false },
        )
    }
}
