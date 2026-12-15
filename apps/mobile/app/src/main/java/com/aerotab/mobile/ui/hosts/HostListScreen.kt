package com.aerotab.mobile.ui.hosts

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Key
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.filled.Sync
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material3.AssistChip
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.aerotab.mobile.data.AppGraph
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.aerotab_mobile_ffi.ProfileCompatibility
import uniffi.aerotab_mobile_ffi.ProfileSummary
import uniffi.aerotab_mobile_ffi.VaultEntryMetaRecord

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun HostListScreen(
    graph: AppGraph,
    onOpenTerminal: (ProfileSummary) -> Unit,
    onOpenRemote: (ProfileSummary) -> Unit,
    onOpenSftp: (ProfileSummary) -> Unit,
    onEditHost: (String?) -> Unit,
    onOpenSync: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var profiles by remember { mutableStateOf<List<ProfileSummary>>(emptyList()) }
    var search by remember { mutableStateOf("") }
    val collapsedGroups = remember { mutableStateMapOf<String, Boolean>() }
    var keyBindTarget by remember { mutableStateOf<Pair<ProfileSummary, String>?>(null) }
    var vaultKeys by remember { mutableStateOf<List<VaultEntryMetaRecord>>(emptyList()) }
    var statusMessage by remember { mutableStateOf<String?>(null) }

    suspend fun reload() {
        profiles = withContext(Dispatchers.IO) { runCatching { graph.core.listProfiles() }.getOrDefault(emptyList()) }
    }

    LaunchedEffect(Unit) { reload() }

    val profileById = remember(profiles) { profiles.associateBy { it.id } }
    val sections = remember(profiles, search) {
        HostGroupTree.buildSections(profiles.map { it.toTreeItem() }, search)
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("AeroTab Hosts") },
                actions = {
                    IconButton(onClick = onOpenSync) {
                        Icon(Icons.Default.Sync, contentDescription = "Sync")
                    }
                },
            )
        },
        floatingActionButton = {
            FloatingActionButton(onClick = { onEditHost(null) }) {
                Icon(Icons.Default.Add, contentDescription = "Add Host")
            }
        },
    ) { innerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .padding(horizontal = 12.dp),
        ) {
            OutlinedTextField(
                value = search,
                onValueChange = { search = it },
                leadingIcon = { Icon(Icons.Default.Search, contentDescription = null) },
                placeholder = { Text("Filter hosts, groups, or tags") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
            )

            statusMessage?.let { msg ->
                Text(
                    msg,
                    color = MaterialTheme.colorScheme.secondary,
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.padding(bottom = 6.dp),
                )
            }

            if (sections.isEmpty()) {
                Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text("No hosts yet", style = MaterialTheme.typography.titleMedium)
                        Text(
                            "Add an SSH host or sync from desktop.",
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            OutlinedButton(onClick = { onEditHost(null) }) { Text("Add SSH Host") }
                            OutlinedButton(onClick = onOpenSync) { Text("Configure Sync") }
                        }
                    }
                }
            } else {
                LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    sections.forEach { section ->
                        val groupKey = section.groupName ?: "__ungrouped__"
                        val isCollapsed = collapsedGroups[groupKey] == true
                        item(key = "hdr_$groupKey") {
                            Surface(
                                tonalElevation = 1.dp,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable { collapsedGroups[groupKey] = !isCollapsed },
                            ) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
                                ) {
                                    Text(
                                        text = "${section.groupName ?: "Ungrouped"} (${section.items.size})",
                                        style = MaterialTheme.typography.labelLarge,
                                        color = MaterialTheme.colorScheme.primary,
                                        modifier = Modifier.weight(1f),
                                    )
                                    Icon(
                                        if (isCollapsed) Icons.Default.ExpandMore else Icons.Default.ExpandLess,
                                        contentDescription = null,
                                    )
                                }
                            }
                        }
                        if (!isCollapsed) {
                            items(section.items, key = { it.id }) { item ->
                                val p = profileById[item.id] ?: return@items
                                HostCard(
                                    profile = p,
                                    onConnect = {
                                        if (p.kind == "rdp" || p.kind == "vnc") {
                                            onOpenRemote(p)
                                        } else {
                                            onOpenTerminal(p)
                                        }
                                    },
                                    onSftp = { onOpenSftp(p) },
                                    onEdit = { onEditHost(p.id) },
                                    onBindLocalKey = { hash ->
                                        scope.launch {
                                            vaultKeys = withContext(Dispatchers.IO) {
                                                runCatching { graph.core.listVaultEntries() }.getOrDefault(emptyList())
                                                    .filter { it.kind == "key" }
                                            }
                                            keyBindTarget = p to hash
                                        }
                                    },
                                    onDelete = {
                                        scope.launch {
                                            withContext(Dispatchers.IO) { graph.core.deleteProfile(p.id) }
                                            reload()
                                        }
                                    },
                                )
                            }
                        }
                    }
                    item { Spacer(Modifier.height(72.dp)) }
                }
            }
        }
    }

    keyBindTarget?.let { (profile, keyPathHash) ->
        ModalBottomSheet(onDismissRequest = { keyBindTarget = null }) {
            Column(
                verticalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.padding(16.dp),
            ) {
                Text("Bind Local Key for ${profile.name}", style = MaterialTheme.typography.titleMedium)
                Text(
                    "Desktop path (${profile.keyPath ?: "ssh-agent"}) stays untouched during sync.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                if (vaultKeys.isEmpty()) {
                    Text(
                        "No private keys in Vault yet. Import a PEM key in the Vault tab first.",
                        color = MaterialTheme.colorScheme.error,
                    )
                } else {
                    vaultKeys.forEach { k ->
                        Card(
                            onClick = {
                                scope.launch {
                                    withContext(Dispatchers.IO) {
                                        graph.core.bindLocalKeyOverride(profile.id, keyPathHash, k.id, null)
                                    }
                                    keyBindTarget = null
                                    statusMessage = "Bound ${k.label} locally for ${profile.name}"
                                    reload()
                                }
                            },
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                modifier = Modifier.padding(12.dp),
                            ) {
                                Icon(Icons.Default.Key, contentDescription = null)
                                Spacer(Modifier.width(12.dp))
                                Text(k.label, style = MaterialTheme.typography.bodyLarge)
                            }
                        }
                    }
                }
                TextButton(onClick = { keyBindTarget = null }) { Text("Cancel") }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun HostCard(
    profile: ProfileSummary,
    onConnect: () -> Unit,
    onSftp: () -> Unit,
    onEdit: () -> Unit,
    onBindLocalKey: (String) -> Unit,
    onDelete: () -> Unit,
) {
    val canConnect = (profile.kind == "ssh" || profile.kind == "rdp" || profile.kind == "vnc") &&
        profile.compatibility !is ProfileCompatibility.UnsupportedProxy
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (profile.favorite) {
                    Icon(
                        Icons.Default.Star,
                        contentDescription = "Favorite",
                        tint = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.size(18.dp).padding(end = 4.dp),
                    )
                }
                Text(
                    profile.name,
                    style = MaterialTheme.typography.titleMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    profile.kind.uppercase(),
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.secondary,
                )
            }

            val endpoint = buildString {
                profile.user?.let { append(it).append('@') }
                append(profile.host).append(':').append(profile.port.toInt())
                if (profile.hasJumpChain) append(" (via jump)")
            }
            Text(
                endpoint,
                fontFamily = FontFamily.Monospace,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )

            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                modifier = Modifier.padding(top = 6.dp),
            ) {
                when (val compat = profile.compatibility) {
                    is ProfileCompatibility.NeedsLocalKeyOverride -> {
                        AssistChip(
                            onClick = { onBindLocalKey(compat.keyPathHash) },
                            label = { Text("Bind Local Key") },
                            leadingIcon = { Icon(Icons.Default.Key, contentDescription = null, modifier = Modifier.size(16.dp)) },
                        )
                    }
                    ProfileCompatibility.AgentUnavailable -> {
                        AssistChip(
                            onClick = { onBindLocalKey("__agent__") },
                            label = { Text("Bind Key (No Agent)") },
                        )
                    }
                    ProfileCompatibility.UnsupportedProxy -> {
                        AssistChip(onClick = {}, enabled = false, label = { Text("Proxy Unsupported") })
                    }
                    ProfileCompatibility.ExternalRemoteDesktop -> {
                        AssistChip(onClick = {}, enabled = false, label = { Text("Desktop RDP/VNC") })
                    }
                    ProfileCompatibility.Ready -> {}
                }
                profile.tags.take(3).forEach { tag ->
                    AssistChip(onClick = {}, label = { Text(tag) })
                }
            }

            Row(
                horizontalArrangement = Arrangement.End,
                modifier = Modifier.fillMaxWidth().padding(top = 4.dp),
            ) {
                IconButton(onClick = onEdit) {
                    Icon(Icons.Default.Edit, contentDescription = "Edit")
                }
                IconButton(onClick = onDelete) {
                    Icon(Icons.Default.Delete, contentDescription = "Delete")
                }
                if (canConnect) {
                    IconButton(onClick = onSftp) {
                        Icon(Icons.Default.Folder, contentDescription = "SFTP Files")
                    }
                    IconButton(onClick = onConnect) {
                        Icon(
                            Icons.Default.Terminal,
                            contentDescription = "Connect SSH",
                            tint = MaterialTheme.colorScheme.primary,
                        )
                    }
                }
            }
        }
    }
}
