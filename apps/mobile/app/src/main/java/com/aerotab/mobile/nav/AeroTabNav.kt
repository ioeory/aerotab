package com.aerotab.mobile.nav

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.Key
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.aerotab.mobile.R
import com.aerotab.mobile.data.AppGraph
import com.aerotab.mobile.session.FileSession
import com.aerotab.mobile.ui.files.FilesScreen
import com.aerotab.mobile.ui.files.RemoteTextEditorScreen
import com.aerotab.mobile.ui.forwards.ForwardEditScreen
import com.aerotab.mobile.ui.forwards.ForwardingScreen
import com.aerotab.mobile.ui.hosts.HostEditScreen
import com.aerotab.mobile.ui.hosts.HostListScreen
import com.aerotab.mobile.ui.keychain.ImportKeyScreen
import com.aerotab.mobile.ui.keychain.KeychainScreen
import com.aerotab.mobile.ui.keychain.VaultEntryEditScreen
import com.aerotab.mobile.ui.remote.RemoteDesktopScreen
import com.aerotab.mobile.ui.settings.DiagnosticsScreen
import com.aerotab.mobile.ui.settings.SettingsScreen
import com.aerotab.mobile.ui.sync.ConflictsScreen
import com.aerotab.mobile.ui.sync.SyncScreen
import com.aerotab.mobile.ui.terminal.SnippetEditScreen
import com.aerotab.mobile.ui.terminal.TerminalScreen
import com.aerotab.mobile.ui.theme.TerminalThemes

sealed interface Route {
    data object Hosts : Route
    data object Terminal : Route
    data object Vault : Route
    data object Settings : Route
    data class HostEdit(val profileId: String?) : Route
    data class VaultEntryEdit(val entryId: String?) : Route
    data object ImportKey : Route
    data object Sync : Route
    data object Conflicts : Route
    data class Files(val profileId: String) : Route
    data class RemoteDesktop(val profileId: String) : Route
    data class RemoteTextEdit(val remotePath: String) : Route
    data object Forwards : Route
    data class ForwardEdit(val ruleId: String?) : Route
    data class SnippetEdit(val snippetId: String?) : Route
    data object Diagnostics : Route
}

private fun Route.showsBottomBar(): Boolean =
    this == Route.Hosts || this == Route.Vault || this == Route.Settings

@Composable
fun AeroTabNavHost(
    graph: AppGraph,
    themeMode: String,
    terminalThemeId: String,
    fontSizeSp: Float,
    onChangeThemeMode: (String) -> Unit,
    onChangeTerminalTheme: (String) -> Unit,
    onChangeFontSize: (Float) -> Unit,
) {
    val stack = remember { mutableStateListOf<Route>(Route.Hosts) }
    val current = stack.last()
    val sessions by graph.sessions.sessions.collectAsStateWithLifecycle()
    var activeFileSession by remember { mutableStateOf<FileSession?>(null) }

    fun push(route: Route) {
        if (stack.last() != route) stack.add(route)
    }

    fun pop() {
        if (stack.size > 1) stack.removeAt(stack.lastIndex)
    }

    fun switchTab(tab: Route) {
        stack.clear()
        stack.add(tab)
    }

    BackHandler(enabled = stack.size > 1) { pop() }

    Scaffold(
        bottomBar = {
            if (current.showsBottomBar()) {
                NavigationBar {
                    NavigationBarItem(
                        selected = current == Route.Hosts,
                        onClick = { switchTab(Route.Hosts) },
                        icon = { Icon(Icons.Default.Computer, contentDescription = null) },
                        label = { Text(stringResource(R.string.nav_hosts)) },
                    )
                    NavigationBarItem(
                        selected = current == Route.Terminal,
                        onClick = { push(Route.Terminal) },
                        icon = {
                            BadgedBox(
                                badge = {
                                    if (sessions.isNotEmpty()) Badge { Text(sessions.size.toString()) }
                                },
                            ) {
                                Icon(Icons.Default.Terminal, contentDescription = null)
                            }
                        },
                        label = { Text(stringResource(R.string.nav_terminal)) },
                    )
                    NavigationBarItem(
                        selected = current == Route.Vault,
                        onClick = { switchTab(Route.Vault) },
                        icon = { Icon(Icons.Default.Key, contentDescription = null) },
                        label = { Text(stringResource(R.string.nav_vault)) },
                    )
                    NavigationBarItem(
                        selected = current == Route.Settings,
                        onClick = { switchTab(Route.Settings) },
                        icon = { Icon(Icons.Default.Settings, contentDescription = null) },
                        label = { Text(stringResource(R.string.nav_settings)) },
                    )
                }
            }
        },
    ) { innerPadding ->
        Box(modifier = Modifier.fillMaxSize().padding(innerPadding)) {
            when (current) {
                Route.Hosts -> HostListScreen(
                    graph = graph,
                    onOpenTerminal = { profile ->
                        graph.sessions.openSession(profile)
                        push(Route.Terminal)
                    },
                    onOpenRemote = { profile -> push(Route.RemoteDesktop(profile.id)) },
                    onOpenSftp = { profile -> push(Route.Files(profile.id)) },
                    onEditHost = { id -> push(Route.HostEdit(id)) },
                    onOpenSync = { push(Route.Sync) },
                )
                Route.Terminal -> TerminalScreen(
                    graph = graph,
                    theme = TerminalThemes.byId(terminalThemeId),
                    fontSizeSp = fontSizeSp,
                    onBackToHosts = { switchTab(Route.Hosts) },
                    onOpenSftp = { profileId -> push(Route.Files(profileId)) },
                    onOpenForwards = { push(Route.Forwards) },
                    onEditSnippet = { id -> push(Route.SnippetEdit(id)) },
                )
                Route.Vault -> KeychainScreen(
                    graph = graph,
                    onEditEntry = { id -> push(Route.VaultEntryEdit(id)) },
                    onImportKey = { push(Route.ImportKey) },
                )
                Route.Settings -> SettingsScreen(
                    graph = graph,
                    themeMode = themeMode,
                    terminalThemeId = terminalThemeId,
                    fontSizeSp = fontSizeSp,
                    onChangeThemeMode = onChangeThemeMode,
                    onChangeTerminalTheme = onChangeTerminalTheme,
                    onChangeFontSize = onChangeFontSize,
                    onOpenSync = { push(Route.Sync) },
                    onOpenForwards = { push(Route.Forwards) },
                    onOpenDiagnostics = { push(Route.Diagnostics) },
                )
                is Route.HostEdit -> HostEditScreen(graph, current.profileId, onDone = { pop() })
                is Route.VaultEntryEdit -> VaultEntryEditScreen(graph, current.entryId, onDone = { pop() })
                Route.ImportKey -> ImportKeyScreen(graph, onDone = { pop() })
                Route.Sync -> SyncScreen(
                    graph = graph,
                    onBack = { pop() },
                    onOpenConflicts = { push(Route.Conflicts) },
                )
                Route.Conflicts -> ConflictsScreen(graph, onBack = { pop() })
                is Route.Files -> FilesScreen(
                    graph = graph,
                    profileId = current.profileId,
                    existingSession = activeFileSession,
                    onSetFileSession = { activeFileSession = it },
                    onEditTextFile = { path -> push(Route.RemoteTextEdit(path)) },
                    onBack = { activeFileSession = null; pop() },
                )
                is Route.RemoteDesktop -> RemoteDesktopScreen(
                    graph = graph,
                    profileId = current.profileId,
                    onBack = { pop() },
                )
                is Route.RemoteTextEdit -> {
                    val fs = activeFileSession
                    if (fs != null) {
                        RemoteTextEditorScreen(fs, current.remotePath, onBack = { pop() })
                    } else {
                        pop()
                    }
                }
                Route.Forwards -> ForwardingScreen(
                    graph = graph,
                    onEditRule = { id -> push(Route.ForwardEdit(id)) },
                    onBack = { pop() },
                )
                is Route.ForwardEdit -> ForwardEditScreen(graph, current.ruleId, onDone = { pop() })
                is Route.SnippetEdit -> SnippetEditScreen(graph, current.snippetId, onDone = { pop() })
                Route.Diagnostics -> DiagnosticsScreen(graph, onBack = { pop() })
            }
        }
    }
}
