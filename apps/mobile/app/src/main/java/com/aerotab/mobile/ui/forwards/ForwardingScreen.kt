package com.aerotab.mobile.ui.forwards

import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.Card
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import com.aerotab.mobile.data.AppGraph
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.aerotab_mobile_ffi.ActiveTunnelInfo
import uniffi.aerotab_mobile_ffi.ForwardingRuleRecord

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ForwardingScreen(
    graph: AppGraph,
    onEditRule: (String?) -> Unit,
    onBack: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var rules by remember { mutableStateOf<List<ForwardingRuleRecord>>(emptyList()) }
    var active by remember { mutableStateOf<List<ActiveTunnelInfo>>(emptyList()) }
    var error by remember { mutableStateOf<String?>(null) }

    suspend fun reload() {
        withContext(Dispatchers.IO) {
            rules = runCatching { graph.core.listForwardingRules() }.getOrDefault(emptyList())
            active = graph.core.listActiveForwards()
        }
        graph.sessions.updateForwardsCount(active.size)
    }

    LaunchedEffect(Unit) { reload() }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Port Forwarding") },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back")
                    }
                },
            )
        },
        floatingActionButton = {
            FloatingActionButton(onClick = { onEditRule(null) }) {
                Icon(Icons.Default.Add, contentDescription = "Add Forwarding Rule")
            }
        },
    ) { innerPadding ->
        LazyColumn(
            verticalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.fillMaxSize().padding(innerPadding).padding(12.dp),
        ) {
            error?.let { item { Text(it, color = MaterialTheme.colorScheme.error) } }
            if (active.isNotEmpty()) {
                item { Text("Active Tunnels (${active.size})", style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary) }
                items(active, key = { "act_${it.id}" }) { t ->
                    Card(modifier = Modifier.fillMaxWidth()) {
                        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(12.dp)) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text("${t.kind.uppercase()} ${t.bindHost}:${t.bindPort} → ${t.targetHost}:${t.targetPort}", fontFamily = FontFamily.Monospace)
                                Text("via ${t.sshUser}@${t.sshHost} (${t.status})", style = MaterialTheme.typography.bodySmall)
                            }
                            IconButton(onClick = {
                                scope.launch {
                                    withContext(Dispatchers.IO) { graph.core.stopForward(t.id) }
                                    reload()
                                }
                            }) {
                                Icon(Icons.Default.Stop, contentDescription = "Stop", tint = MaterialTheme.colorScheme.error)
                            }
                        }
                    }
                }
            }
            item { Text("Saved Rules (${rules.size})", style = MaterialTheme.typography.titleSmall) }
            items(rules, key = { it.id }) { rule ->
                Card(
                    onClick = { onEditRule(rule.id) },
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(12.dp)) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(rule.name, style = MaterialTheme.typography.titleMedium)
                            Text(
                                "${rule.kind.uppercase()} ${rule.bindHost}:${rule.bindPort} → ${rule.targetHost}:${rule.targetPort}",
                                fontFamily = FontFamily.Monospace,
                                style = MaterialTheme.typography.bodySmall,
                            )
                        }
                        IconButton(onClick = {
                            scope.launch {
                                error = null
                                withContext(Dispatchers.IO) {
                                    runCatching {
                                        graph.core.startForward(rule.id, graph.sessions.promptBroker.asHostKeyCallback())
                                    }
                                }.onFailure { error = it.message }
                                reload()
                            }
                        }) {
                            Icon(Icons.Default.PlayArrow, contentDescription = "Start", tint = MaterialTheme.colorScheme.primary)
                        }
                        IconButton(onClick = {
                            scope.launch {
                                withContext(Dispatchers.IO) { graph.core.deleteForwardingRule(rule.id) }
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
