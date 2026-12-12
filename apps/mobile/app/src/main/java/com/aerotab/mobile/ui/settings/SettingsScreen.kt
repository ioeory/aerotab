package com.aerotab.mobile.ui.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.BugReport
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.SwapHoriz
import androidx.compose.material.icons.filled.Sync
import androidx.compose.material3.Card
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Slider
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.aerotab.mobile.data.AppGraph
import com.aerotab.mobile.ui.theme.TerminalThemes
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.aerotab_mobile_ffi.KnownHostEntry

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(
    graph: AppGraph,
    themeMode: String,
    terminalThemeId: String,
    fontSizeSp: Float,
    onChangeThemeMode: (String) -> Unit,
    onChangeTerminalTheme: (String) -> Unit,
    onChangeFontSize: (Float) -> Unit,
    onOpenSync: () -> Unit,
    onOpenForwards: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val activity = LocalContext.current as? FragmentActivity
    val lock by graph.lock.state.collectAsStateWithLifecycle()
    var knownHosts by remember { mutableStateOf<List<KnownHostEntry>>(emptyList()) }
    var error by remember { mutableStateOf<String?>(null) }

    suspend fun reloadHosts() {
        knownHosts = withContext(Dispatchers.IO) { runCatching { graph.core.listKnownHosts() }.getOrDefault(emptyList()) }
    }

    LaunchedEffect(Unit) { reloadHosts() }

    Scaffold(
        topBar = { TopAppBar(title = { Text("Settings") }) },
    ) { innerPadding ->
        Column(
            verticalArrangement = Arrangement.spacedBy(12.dp),
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .padding(16.dp)
                .verticalScroll(rememberScrollState()),
        ) {
            Card(onClick = onOpenSync, modifier = Modifier.fillMaxWidth()) {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(14.dp)) {
                    Icon(Icons.Default.Sync, contentDescription = null)
                    Column(modifier = Modifier.padding(start = 12.dp)) {
                        Text("Cloud Sync (WebDAV / S3 / Google Drive)", style = MaterialTheme.typography.titleMedium)
                        Text("Bidirectional Connections + Vault Credentials", style = MaterialTheme.typography.bodySmall)
                    }
                }
            }

            Card(onClick = onOpenForwards, modifier = Modifier.fillMaxWidth()) {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(14.dp)) {
                    Icon(Icons.Default.SwapHoriz, contentDescription = null)
                    Column(modifier = Modifier.padding(start = 12.dp)) {
                        Text("Port Forwarding", style = MaterialTheme.typography.titleMedium)
                        Text("Manage -L / -R / -D SSH tunnels", style = MaterialTheme.typography.bodySmall)
                    }
                }
            }

            Card(onClick = onOpenDiagnostics, modifier = Modifier.fillMaxWidth()) {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(14.dp)) {
                    Icon(Icons.Default.BugReport, contentDescription = null)
                    Column(modifier = Modifier.padding(start = 12.dp)) {
                        Text("Diagnostics", style = MaterialTheme.typography.titleMedium)
                        Text("Sanitized local logs (secrets redacted)", style = MaterialTheme.typography.bodySmall)
                    }
                }
            }

            if (lock.biometricAvailable && activity != null) {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text("Biometric Vault Unlock", style = MaterialTheme.typography.titleMedium)
                        Text("Store DEK wrapped by Android Keystore", style = MaterialTheme.typography.bodySmall)
                    }
                    Switch(
                        checked = lock.biometricEnabled,
                        onCheckedChange = { enable ->
                            scope.launch {
                                error = null
                                if (enable) {
                                    graph.lock.enableBiometrics(activity).onFailure { error = it.message }
                                } else {
                                    graph.lock.disableBiometrics()
                                }
                            }
                        },
                    )
                }
            }

            Text("App Appearance", style = MaterialTheme.typography.titleSmall)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf("system" to "System", "dark" to "Dark", "light" to "Light").forEach { (id, label) ->
                    FilterChip(
                        selected = themeMode == id,
                        onClick = { onChangeThemeMode(id) },
                        label = { Text(label) },
                    )
                }
            }

            Text("Terminal Theme", style = MaterialTheme.typography.titleSmall)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                TerminalThemes.all.forEach { t ->
                    FilterChip(
                        selected = terminalThemeId == t.id,
                        onClick = { onChangeTerminalTheme(t.id) },
                        label = { Text(t.label) },
                    )
                }
            }

            Text("Terminal Font Size: ${fontSizeSp.toInt()} sp", style = MaterialTheme.typography.titleSmall)
            Slider(
                value = fontSizeSp,
                onValueChange = onChangeFontSize,
                valueRange = 10f..22f,
                steps = 11,
            )

            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }

            Text("Known SSH Hosts (${knownHosts.size})", style = MaterialTheme.typography.titleSmall)
            knownHosts.forEach { kh ->
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(kh.hostPort, fontFamily = FontFamily.Monospace)
                        Text(kh.keyType, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                    IconButton(onClick = {
                        scope.launch {
                            withContext(Dispatchers.IO) { graph.core.deleteKnownHost(kh.hostPort) }
                            reloadHosts()
                        }
                    }) {
                        Icon(Icons.Default.Delete, contentDescription = "Forget host key")
                    }
                }
            }
        }
    }
}
