package com.aerotab.mobile.ui.sync

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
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
import androidx.compose.ui.unit.dp
import com.aerotab.mobile.data.AppGraph
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.aerotab_mobile_ffi.MobileConflictResolution
import uniffi.aerotab_mobile_ffi.SyncConflictInfo

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ConflictsScreen(
    graph: AppGraph,
    onBack: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var conflicts by remember { mutableStateOf<List<SyncConflictInfo>>(emptyList()) }
    var error by remember { mutableStateOf<String?>(null) }

    suspend fun reload() {
        conflicts = withContext(Dispatchers.IO) { runCatching { graph.core.listConflicts() }.getOrDefault(emptyList()) }
    }

    LaunchedEffect(Unit) { reload() }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Sync Conflicts (${conflicts.size})") },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back")
                    }
                },
            )
        },
    ) { innerPadding ->
        if (conflicts.isEmpty()) {
            Box(contentAlignment = Alignment.Center, modifier = Modifier.fillMaxSize().padding(innerPadding)) {
                Text("No pending conflicts.")
            }
        } else {
            LazyColumn(
                verticalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier.fillMaxSize().padding(innerPadding).padding(12.dp),
            ) {
                error?.let { item { Text(it, color = MaterialTheme.colorScheme.error) } }
                items(conflicts, key = { it.id }) { c ->
                    Card(modifier = Modifier.fillMaxWidth()) {
                        Column(verticalArrangement = Arrangement.spacedBy(6.dp), modifier = Modifier.padding(12.dp)) {
                            Text("${c.title} (${c.group})", style = MaterialTheme.typography.titleMedium)
                            Text("Local: ${c.localSummary}", style = MaterialTheme.typography.bodySmall)
                            Text("Remote: ${c.remoteSummary}", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.secondary)
                            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                OutlinedButton(
                                    onClick = {
                                        scope.launch {
                                            withContext(Dispatchers.IO) {
                                                runCatching { graph.core.resolveConflict(c.id, MobileConflictResolution.KEEP_LOCAL) }
                                            }.onFailure { error = it.message }
                                            reload()
                                        }
                                    },
                                    modifier = Modifier.weight(1f),
                                ) { Text("Keep Local") }
                                OutlinedButton(
                                    onClick = {
                                        scope.launch {
                                            withContext(Dispatchers.IO) {
                                                runCatching { graph.core.resolveConflict(c.id, MobileConflictResolution.USE_REMOTE) }
                                            }.onFailure { error = it.message }
                                            reload()
                                        }
                                    },
                                    modifier = Modifier.weight(1f),
                                ) { Text("Use Remote") }
                                Button(
                                    onClick = {
                                        scope.launch {
                                            withContext(Dispatchers.IO) {
                                                runCatching { graph.core.resolveConflict(c.id, MobileConflictResolution.KEEP_COPY) }
                                            }.onFailure { error = it.message }
                                            reload()
                                        }
                                    },
                                    modifier = Modifier.weight(1f),
                                ) { Text("Keep Both") }
                            }
                        }
                    }
                }
            }
        }
    }
}
