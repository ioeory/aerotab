package com.aerotab.mobile.ui.keychain

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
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
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import com.aerotab.mobile.data.AppGraph
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.aerotab_mobile_ffi.VaultEntryDraft

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun VaultEntryEditScreen(
    graph: AppGraph,
    entryId: String?,
    onDone: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var label by remember { mutableStateOf("") }
    var kind by remember { mutableStateOf("password") }
    var username by remember { mutableStateOf("") }
    var secret by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(entryId) {
        if (entryId != null) {
            withContext(Dispatchers.IO) {
                runCatching { graph.core.getVaultEntrySecret(entryId) }.onSuccess { existing ->
                    label = existing.label
                    kind = existing.kind
                    username = existing.username.orEmpty()
                    secret = existing.secret
                }
            }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(if (entryId == null) "New Vault Entry" else "Edit Vault Entry") },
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
            modifier = Modifier.fillMaxSize().padding(innerPadding).padding(16.dp),
        ) {
            OutlinedTextField(value = label, onValueChange = { label = it }, label = { Text("Label") }, singleLine = true, modifier = Modifier.fillMaxWidth())
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf("password", "token", "key", "note").forEach { k ->
                    FilterChip(
                        selected = kind == k,
                        onClick = { kind = k },
                        label = { Text(k.replaceFirstChar { it.uppercase() }) },
                    )
                }
            }
            OutlinedTextField(value = username, onValueChange = { username = it }, label = { Text("Username (optional)") }, singleLine = true, modifier = Modifier.fillMaxWidth())
            OutlinedTextField(
                value = secret,
                onValueChange = { secret = it },
                label = { Text("Secret") },
                visualTransformation = if (kind == "password") PasswordVisualTransformation() else VisualTransformation.None,
                minLines = if (kind == "key" || kind == "note") 4 else 1,
                modifier = Modifier.fillMaxWidth(),
            )
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            Button(
                onClick = {
                    if (label.isBlank() || secret.isEmpty()) {
                        error = "Label and secret are required."
                        return@Button
                    }
                    scope.launch {
                        val res = withContext(Dispatchers.IO) {
                            runCatching {
                                graph.core.upsertVaultEntry(
                                    VaultEntryDraft(
                                        id = entryId,
                                        label = label.trim(),
                                        kind = kind,
                                        username = username.trim().ifEmpty { null },
                                        secret = secret,
                                    ),
                                )
                            }
                        }
                        res.onSuccess { onDone() }.onFailure { error = it.message }
                    }
                },
                modifier = Modifier.fillMaxWidth(),
            ) { Text("Save") }
        }
    }
}
