package com.aerotab.mobile.ui.hosts

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenu
import androidx.compose.material3.ExposedDropdownMenuAnchorType
import androidx.compose.material3.ExposedDropdownMenuBox
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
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
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import com.aerotab.mobile.data.AppGraph
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.aerotab_mobile_ffi.SshProfileDraft
import uniffi.aerotab_mobile_ffi.VaultEntryMetaRecord

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HostEditScreen(
    graph: AppGraph,
    profileId: String?,
    onDone: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var name by remember { mutableStateOf("") }
    var group by remember { mutableStateOf("") }
    var tagsRaw by remember { mutableStateOf("") }
    var note by remember { mutableStateOf("") }
    var favorite by remember { mutableStateOf(false) }
    var host by remember { mutableStateOf("") }
    var portText by remember { mutableStateOf("22") }
    var user by remember { mutableStateOf("root") }
    var authKind by remember { mutableStateOf("password") }
    var passwordSecret by remember { mutableStateOf("") }
    var selectedVaultId by remember { mutableStateOf<String?>(null) }
    var passphraseVaultId by remember { mutableStateOf<String?>(null) }
    var vaultEntries by remember { mutableStateOf<List<VaultEntryMetaRecord>>(emptyList()) }
    var vaultMenuOpen by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(profileId) {
        withContext(Dispatchers.IO) {
            vaultEntries = runCatching { graph.core.listVaultEntries() }.getOrDefault(emptyList())
            if (profileId != null) {
                val existing = graph.core.listProfiles().firstOrNull { it.id == profileId }
                if (existing != null) {
                    name = existing.name
                    group = existing.group.orEmpty()
                    tagsRaw = existing.tags.joinToString(", ")
                    note = existing.note.orEmpty()
                    favorite = existing.favorite
                    host = existing.host
                    portText = existing.port.toInt().toString()
                    user = existing.user ?: "root"
                    authKind = existing.authKind
                    selectedVaultId = existing.vaultEntryId
                    passphraseVaultId = existing.passphraseEntryId
                }
            }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(if (profileId == null) "New SSH Host" else "Edit SSH Host") },
                navigationIcon = {
                    IconButton(onClick = onDone) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back")
                    }
                },
            )
        },
    ) { innerPadding ->
        Column(
            verticalArrangement = Arrangement.spacedBy(10.dp),
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .padding(16.dp)
                .verticalScroll(rememberScrollState()),
        ) {
            OutlinedTextField(value = name, onValueChange = { name = it }, label = { Text("Name") }, singleLine = true, modifier = Modifier.fillMaxWidth())
            OutlinedTextField(value = group, onValueChange = { group = it }, label = { Text("Group (optional)") }, singleLine = true, modifier = Modifier.fillMaxWidth())
            OutlinedTextField(value = host, onValueChange = { host = it }, label = { Text("Host / IP") }, singleLine = true, modifier = Modifier.fillMaxWidth())
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = user,
                    onValueChange = { user = it },
                    label = { Text("Username") },
                    singleLine = true,
                    modifier = Modifier.weight(1f),
                )
                OutlinedTextField(
                    value = portText,
                    onValueChange = { portText = it },
                    label = { Text("Port") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                    modifier = Modifier.weight(0.5f),
                )
            }

            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(checked = favorite, onCheckedChange = { favorite = it })
                Text("Pin as favorite")
            }

            Text("Authentication", style = MaterialTheme.typography.titleSmall)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilterChip(
                    selected = authKind == "password",
                    onClick = { authKind = "password" },
                    label = { Text("Password") },
                )
                FilterChip(
                    selected = authKind == "vault_ref",
                    onClick = { authKind = "vault_ref" },
                    label = { Text("From Vault") },
                )
                if (profileId != null && authKind == "public_key") {
                    FilterChip(
                        selected = true,
                        onClick = {},
                        label = { Text("Desktop Key (Keep)") },
                    )
                }
            }

            when (authKind) {
                "password" -> {
                    OutlinedTextField(
                        value = passwordSecret,
                        onValueChange = { passwordSecret = it },
                        label = { Text("Password (leave empty to prompt on connect)") },
                        visualTransformation = PasswordVisualTransformation(),
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                "vault_ref" -> {
                    val selectedLabel = vaultEntries.firstOrNull { it.id == selectedVaultId }?.label ?: "Select Vault Entry"
                    ExposedDropdownMenuBox(expanded = vaultMenuOpen, onExpandedChange = { vaultMenuOpen = it }) {
                        OutlinedTextField(
                            value = selectedLabel,
                            onValueChange = {},
                            readOnly = true,
                            label = { Text("Vault Credential / Key") },
                            trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(expanded = vaultMenuOpen) },
                            modifier = Modifier.menuAnchor(ExposedDropdownMenuAnchorType.PrimaryNotEditable).fillMaxWidth(),
                        )
                        ExposedDropdownMenu(expanded = vaultMenuOpen, onDismissRequest = { vaultMenuOpen = false }) {
                            vaultEntries.forEach { v ->
                                DropdownMenuItem(
                                    text = { Text("${v.label} (${v.kind})") },
                                    onClick = {
                                        selectedVaultId = v.id
                                        vaultMenuOpen = false
                                    },
                                )
                            }
                        }
                    }
                }
            }

            OutlinedTextField(value = tagsRaw, onValueChange = { tagsRaw = it }, label = { Text("Tags (comma separated)") }, singleLine = true, modifier = Modifier.fillMaxWidth())
            OutlinedTextField(value = note, onValueChange = { note = it }, label = { Text("Note") }, modifier = Modifier.fillMaxWidth())

            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }

            Button(
                onClick = {
                    val port = portText.toIntOrNull()?.takeIf { it in 1..65535 }
                    if (name.isBlank() || host.isBlank() || user.isBlank() || port == null) {
                        error = "Name, host, user, and valid port (1-65535) are required."
                        return@Button
                    }
                    if (authKind == "vault_ref" && selectedVaultId == null) {
                        error = "Select a Vault credential or key."
                        return@Button
                    }
                    scope.launch {
                        val res = withContext(Dispatchers.IO) {
                            runCatching {
                                graph.core.upsertSshProfile(
                                    SshProfileDraft(
                                        id = profileId,
                                        name = name.trim(),
                                        group = group.trim().ifEmpty { null },
                                        tags = tagsRaw.split(',').map { it.trim() }.filter { it.isNotEmpty() },
                                        note = note.trim().ifEmpty { null },
                                        favorite = favorite,
                                        host = host.trim(),
                                        port = port.toUShort(),
                                        user = user.trim(),
                                        authKind = authKind,
                                        passwordSecret = if (authKind == "password") passwordSecret else null,
                                        vaultEntryId = if (authKind == "vault_ref") selectedVaultId else null,
                                        passphraseEntryId = passphraseVaultId,
                                    ),
                                )
                            }
                        }
                        res.onSuccess { onDone() }.onFailure { error = it.message }
                    }
                },
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text("Save Host")
            }
        }
    }
}
