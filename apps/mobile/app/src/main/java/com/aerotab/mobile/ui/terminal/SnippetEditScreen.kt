package com.aerotab.mobile.ui.terminal

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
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
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import com.aerotab.mobile.data.AppGraph
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.aerotab_mobile_ffi.SnippetRecord

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SnippetEditScreen(
    graph: AppGraph,
    snippetId: String?,
    onDone: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var name by remember { mutableStateOf("") }
    var groupName by remember { mutableStateOf("") }
    var command by remember { mutableStateOf("") }
    var appendNewline by remember { mutableStateOf(true) }
    var error by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(snippetId) {
        if (snippetId != null) {
            withContext(Dispatchers.IO) {
                val existing = graph.core.listSnippets().firstOrNull { it.id == snippetId }
                if (existing != null) {
                    name = existing.name
                    groupName = existing.groupName.orEmpty()
                    command = existing.command
                    appendNewline = existing.appendNewline
                }
            }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(if (snippetId == null) "New Snippet" else "Edit Snippet") },
                navigationIcon = {
                    IconButton(onClick = onDone) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back")
                    }
                },
            )
        },
    ) { innerPadding ->
        Column(
            verticalArrangement = Arrangement.spacedBy(12.dp),
            modifier = Modifier.fillMaxSize().padding(innerPadding).padding(16.dp),
        ) {
            OutlinedTextField(value = name, onValueChange = { name = it }, label = { Text("Name") }, singleLine = true, modifier = Modifier.fillMaxWidth())
            OutlinedTextField(value = groupName, onValueChange = { groupName = it }, label = { Text("Group (optional)") }, singleLine = true, modifier = Modifier.fillMaxWidth())
            OutlinedTextField(
                value = command,
                onValueChange = { command = it },
                label = { Text("Command") },
                textStyle = TextStyle(fontFamily = FontFamily.Monospace),
                minLines = 3,
                modifier = Modifier.fillMaxWidth(),
            )
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(checked = appendNewline, onCheckedChange = { appendNewline = it })
                Text("Append Enter (\\r) when sent")
            }
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            Button(
                onClick = {
                    if (name.isBlank() || command.isBlank()) {
                        error = "Name and command are required"
                        return@Button
                    }
                    scope.launch {
                        withContext(Dispatchers.IO) {
                            graph.core.upsertSnippet(
                                SnippetRecord(
                                    id = snippetId ?: "",
                                    name = name.trim(),
                                    groupName = groupName.trim().ifEmpty { null },
                                    command = command,
                                    appendNewline = appendNewline,
                                    updatedAtMs = System.currentTimeMillis(),
                                ),
                            )
                        }
                        onDone()
                    }
                },
                modifier = Modifier.fillMaxWidth(),
            ) { Text("Save Snippet") }
        }
    }
}
