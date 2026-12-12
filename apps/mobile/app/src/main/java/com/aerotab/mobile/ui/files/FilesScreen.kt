package com.aerotab.mobile.ui.files

import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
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
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.CreateNewFolder
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.InsertDriveFile
import androidx.compose.material.icons.filled.Upload
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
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
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.aerotab.mobile.data.AppGraph
import com.aerotab.mobile.session.FileSession
import com.aerotab.mobile.session.joinRemotePath
import kotlinx.coroutines.launch
import uniffi.aerotab_mobile_ffi.RemoteFileEntry

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FilesScreen(
    graph: AppGraph,
    profileId: String,
    existingSession: FileSession?,
    onSetFileSession: (FileSession) -> Unit,
    onEditTextFile: (String) -> Unit,
    onBack: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val fileSession = remember(profileId) {
        (existingSession ?: graph.createFileSession()).also(onSetFileSession)
    }

    val currentPath by fileSession.currentPath.collectAsStateWithLifecycle()
    val entries by fileSession.entries.collectAsStateWithLifecycle()
    val transfer by fileSession.transfer.collectAsStateWithLifecycle()
    val busy by fileSession.busy.collectAsStateWithLifecycle()
    val error by fileSession.error.collectAsStateWithLifecycle()

    var showMkdir by remember { mutableStateOf(false) }
    var pendingDownloadTarget by remember { mutableStateOf<RemoteFileEntry?>(null) }

    LaunchedEffect(profileId) {
        if (entries.isEmpty()) fileSession.connect(profileId)
    }

    DisposableEffect(Unit) {
        onDispose { }
    }

    val uploadPicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) {
            var fileName = "upload.bin"
            context.contentResolver.query(uri, null, null, null, null)?.use { c ->
                val idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (idx >= 0 && c.moveToFirst()) fileName = c.getString(idx) ?: fileName
            }
            scope.launch { fileSession.uploadFromUri(uri, fileName) }
        }
    }

    val downloadCreator = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("*/*")) { uri ->
        val entry = pendingDownloadTarget
        pendingDownloadTarget = null
        if (uri != null && entry != null) {
            scope.launch {
                fileSession.downloadToUri(joinRemotePath(currentPath, entry.name), entry.name, uri)
            }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("SFTP: $currentPath", maxLines = 1) },
                navigationIcon = {
                    IconButton(onClick = { fileSession.close(); onBack() }) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back")
                    }
                },
                actions = {
                    IconButton(onClick = {
                        val parent = currentPath.trimEnd('/').substringBeforeLast('/').ifEmpty { "/" }
                        scope.launch { fileSession.navigateTo(parent) }
                    }) {
                        Icon(Icons.Default.ArrowUpward, contentDescription = "Up")
                    }
                    IconButton(onClick = { showMkdir = true }) {
                        Icon(Icons.Default.CreateNewFolder, contentDescription = "New Folder")
                    }
                    IconButton(onClick = { uploadPicker.launch(arrayOf("*/*")) }) {
                        Icon(Icons.Default.Upload, contentDescription = "Upload")
                    }
                },
            )
        },
    ) { innerPadding ->
        Column(modifier = Modifier.fillMaxSize().padding(innerPadding).padding(horizontal = 12.dp)) {
            if (busy) LinearProgressIndicator(modifier = Modifier.fillMaxWidth())

            transfer?.let { t ->
                Card(modifier = Modifier.fillMaxWidth().padding(vertical = 6.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(10.dp)) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(t.label, style = MaterialTheme.typography.bodySmall)
                            if (t.total > 0) {
                                LinearProgressIndicator(
                                    progress = { (t.transferred.toFloat() / t.total.toFloat()).coerceIn(0f, 1f) },
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            } else {
                                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                            }
                        }
                        TextButton(onClick = { fileSession.cancelActiveTransfer() }) { Text("Cancel") }
                    }
                }
            }

            error?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }

            if (entries.isEmpty() && !busy) {
                Box(contentAlignment = Alignment.Center, modifier = Modifier.fillMaxSize()) {
                    Text("Empty directory")
                }
            } else {
                LazyColumn(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    items(entries, key = { it.name }) { entry ->
                        Card(
                            onClick = {
                                val nextPath = joinRemotePath(currentPath, entry.name)
                                if (entry.kind == "dir") {
                                    scope.launch { fileSession.navigateTo(nextPath) }
                                } else if (entry.size <= 512UL * 1024UL) {
                                    onEditTextFile(nextPath)
                                }
                            },
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                modifier = Modifier.padding(10.dp),
                            ) {
                                Icon(
                                    if (entry.kind == "dir") Icons.Default.Folder else Icons.Default.InsertDriveFile,
                                    contentDescription = null,
                                    tint = if (entry.kind == "dir") MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                Column(modifier = Modifier.weight(1f).padding(horizontal = 10.dp)) {
                                    Text(entry.name, fontFamily = FontFamily.Monospace)
                                    if (entry.kind != "dir") {
                                        Text("${entry.size} B", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                    }
                                }
                                if (entry.kind == "file") {
                                    IconButton(onClick = {
                                        pendingDownloadTarget = entry
                                        downloadCreator.launch(entry.name)
                                    }) {
                                        Icon(Icons.Default.Download, contentDescription = "Download")
                                    }
                                }
                                IconButton(onClick = { scope.launch { fileSession.remove(entry) } }) {
                                    Icon(Icons.Default.Delete, contentDescription = "Delete")
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if (showMkdir) {
        var dirName by remember { mutableStateOf("") }
        AlertDialog(
            onDismissRequest = { showMkdir = false },
            title = { Text("Create Directory") },
            text = {
                OutlinedTextField(value = dirName, onValueChange = { dirName = it }, singleLine = true, label = { Text("Folder name") })
            },
            confirmButton = {
                Button(onClick = {
                    val clean = dirName.trim()
                    showMkdir = false
                    if (clean.isNotEmpty()) scope.launch { fileSession.mkdir(clean) }
                }) { Text("Create") }
            },
            dismissButton = { TextButton(onClick = { showMkdir = false }) { Text("Cancel") } },
        )
    }
}
