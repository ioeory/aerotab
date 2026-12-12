package com.aerotab.mobile.ui.keychain

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.os.Build
import android.os.PersistableBundle
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Key
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.VpnKey
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import androidx.compose.ui.unit.dp
import com.aerotab.mobile.data.AppGraph
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.aerotab_mobile_ffi.VaultEntryDetail
import uniffi.aerotab_mobile_ffi.VaultEntryMetaRecord

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun KeychainScreen(
    graph: AppGraph,
    onEditEntry: (String?) -> Unit,
    onImportKey: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var entries by remember { mutableStateOf<List<VaultEntryMetaRecord>>(emptyList()) }
    var revealed by remember { mutableStateOf<VaultEntryDetail?>(null) }

    suspend fun reload() {
        entries = withContext(Dispatchers.IO) { runCatching { graph.core.listVaultEntries() }.getOrDefault(emptyList()) }
    }

    LaunchedEffect(Unit) { reload() }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Credentials & Keys") },
                actions = {
                    IconButton(onClick = onImportKey) {
                        Icon(Icons.Default.VpnKey, contentDescription = "Import PEM Key")
                    }
                    IconButton(onClick = { scope.launch { graph.lock.lockNow() } }) {
                        Icon(Icons.Default.Lock, contentDescription = "Lock Vault")
                    }
                },
            )
        },
        floatingActionButton = {
            FloatingActionButton(onClick = { onEditEntry(null) }) {
                Icon(Icons.Default.Add, contentDescription = "Add Vault Entry")
            }
        },
    ) { innerPadding ->
        if (entries.isEmpty()) {
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier.fillMaxSize().padding(innerPadding),
            ) {
                Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Icon(Icons.Default.Key, contentDescription = null)
                    Text("Vault is empty")
                    TextButton(onClick = onImportKey) { Text("Import SSH Private Key (PEM)") }
                }
            }
        } else {
            LazyColumn(
                verticalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.fillMaxSize().padding(innerPadding).padding(12.dp),
            ) {
                items(entries, key = { it.id }) { item ->
                    Card(
                        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
                        onClick = {
                            scope.launch {
                                revealed = withContext(Dispatchers.IO) {
                                    runCatching { graph.core.getVaultEntrySecret(item.id) }.getOrNull()
                                }
                            }
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier.padding(12.dp),
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text(item.label, style = MaterialTheme.typography.titleMedium)
                                val sub = buildString {
                                    append(item.kind.uppercase())
                                    item.username?.takeIf { it.isNotBlank() }?.let { append(" • ").append(it) }
                                }
                                Text(sub, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                            IconButton(onClick = { onEditEntry(item.id) }) {
                                Icon(Icons.Default.Edit, contentDescription = "Edit")
                            }
                            IconButton(onClick = {
                                scope.launch {
                                    withContext(Dispatchers.IO) { graph.core.deleteVaultEntry(item.id) }
                                    reload()
                                }
                            }) {
                                Icon(Icons.Default.Delete, contentDescription = "Delete")
                            }
                        }
                    }
                }
                item { Spacer(Modifier.height(72.dp)) }
            }
        }
    }

    revealed?.let { detail ->
        AlertDialog(
            onDismissRequest = { revealed = null },
            title = { Text(detail.label) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text("Kind: ${detail.kind}")
                    detail.username?.let { Text("Username: $it") }
                    Text(
                        if (detail.kind == "key") "[PEM Private Key — ${detail.secret.length} chars]" else detail.secret,
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    val clip = ClipData.newPlainText("AeroTab Secret", detail.secret).apply {
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                            description.extras = PersistableBundle().apply {
                                putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true)
                            }
                        }
                    }
                    context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(clip)
                    revealed = null
                }) {
                    Icon(Icons.Default.ContentCopy, contentDescription = null)
                    Text(" Copy Secret")
                }
            },
            dismissButton = {
                TextButton(onClick = { revealed = null }) { Text("Close") }
            },
        )
    }
}
