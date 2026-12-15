package com.aerotab.mobile.ui.sync

import android.app.Activity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.IntentSenderRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import com.aerotab.mobile.data.AppGraph
import com.aerotab.mobile.data.DriveAuthOutcome
import com.aerotab.mobile.data.SecretPrefs
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.aerotab_mobile_ffi.SyncPeerInfo

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SyncScreen(
    graph: AppGraph,
    onBack: () -> Unit,
    onOpenConflicts: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var backend by remember { mutableStateOf("webdav") }
    var protocol by remember { mutableIntStateOf(3) }

    // WebDAV
    var davUrl by remember { mutableStateOf("") }
    var davUser by remember { mutableStateOf("") }
    var davPass by remember { mutableStateOf("") }

    // S3
    var s3Endpoint by remember { mutableStateOf("") }
    var s3Region by remember { mutableStateOf("us-east-1") }
    var s3Bucket by remember { mutableStateOf("") }
    var s3Prefix by remember { mutableStateOf("aerotab") }
    var s3Access by remember { mutableStateOf("") }
    var s3Secret by remember { mutableStateOf("") }

    // Drive
    var drivePrefix by remember { mutableStateOf("aerotab") }
    var driveClientId by remember { mutableStateOf(graph.driveAuth.savedClientId().orEmpty()) }
    var driveClientSecret by remember { mutableStateOf(graph.driveAuth.savedClientSecret().orEmpty()) }
    var driveTokenInput by remember { mutableStateOf(graph.driveAuth.currentToken().orEmpty()) }
    var driveAuthorizing by remember { mutableStateOf(false) }

    var syncPassword by remember { mutableStateOf(graph.secretPrefs.getString(SecretPrefs.KEY_SYNC_MASTER).orEmpty()) }
    var conflictCount by remember { mutableIntStateOf(0) }
    var peers by remember { mutableStateOf<List<SyncPeerInfo>>(emptyList()) }
    var deviceId by remember { mutableStateOf("") }
    var statusText by remember { mutableStateOf<String?>(null) }
    var errorText by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }

    val consentLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.StartIntentSenderForResult(),
    ) { res ->
        if (res.resultCode == Activity.RESULT_OK) {
            graph.driveAuth.handleAuthorizationResult(res.data)
                .onSuccess { tok ->
                    driveTokenInput = tok
                    statusText = "Google Drive authorized"
                }
                .onFailure { errorText = it.message }
        }
    }

    suspend fun refreshStatus() {
        withContext(Dispatchers.IO) {
            graph.bootstrapSyncIfConfigured()
            deviceId = runCatching { graph.core.getDeviceId() }.getOrDefault("")
            conflictCount = runCatching { graph.core.listConflicts().size }.getOrDefault(0)
            graph.core.getSyncDescriptor()?.let { d ->
                backend = d.backendKind
                protocol = d.protocol.toInt()
                when (d.backendKind) {
                    "webdav" -> {
                        davUrl = d.endpoint
                        davUser = d.username.orEmpty()
                        davPass = graph.secretPrefs.getString(SecretPrefs.KEY_WEBDAV_PASS).orEmpty()
                    }
                    "s3" -> {
                        s3Endpoint = d.endpoint
                        s3Region = d.region.orEmpty()
                        s3Bucket = d.bucket.orEmpty()
                        s3Prefix = d.prefix.orEmpty()
                        s3Access = graph.secretPrefs.getString(SecretPrefs.KEY_S3_ACCESS).orEmpty()
                        s3Secret = graph.secretPrefs.getString(SecretPrefs.KEY_S3_SECRET).orEmpty()
                    }
                    "drive" -> {
                        drivePrefix = d.prefix.orEmpty()
                    }
                }
            }
            if (graph.core.isSyncConfigured() && protocol == 3) {
                peers = runCatching { graph.core.listSyncPeers() }.getOrDefault(emptyList())
            }
        }
    }

    LaunchedEffect(Unit) { refreshStatus() }

    suspend fun applyConfigure(): Result<Unit> = withContext(Dispatchers.IO) {
        if (syncPassword.isBlank()) return@withContext Result.failure(IllegalArgumentException("Sync master password is required"))
        runCatching {
            graph.secretPrefs.putString(SecretPrefs.KEY_SYNC_MASTER, syncPassword)
            when (backend) {
                "webdav" -> {
                    graph.secretPrefs.putString(SecretPrefs.KEY_WEBDAV_PASS, davPass)
                    graph.core.configureWebdavSync(
                        url = davUrl.trim(),
                        username = davUser.trim(),
                        password = davPass,
                        syncPassword = syncPassword,
                        protocol = protocol.toUInt(),
                    )
                }
                "s3" -> {
                    graph.secretPrefs.putString(SecretPrefs.KEY_S3_ACCESS, s3Access.trim())
                    graph.secretPrefs.putString(SecretPrefs.KEY_S3_SECRET, s3Secret.trim())
                    graph.core.configureS3Sync(
                        endpoint = s3Endpoint.trim(),
                        region = s3Region.trim(),
                        bucket = s3Bucket.trim(),
                        prefix = s3Prefix.trim(),
                        accessKeyId = s3Access.trim(),
                        secretAccessKey = s3Secret.trim(),
                        sessionToken = null,
                        pathStyle = true,
                        syncPassword = syncPassword,
                        protocol = protocol.toUInt(),
                    )
                }
                "drive" -> {
                    graph.driveAuth.saveManualToken(driveTokenInput)
                    graph.core.configureDriveSync(
                        prefix = drivePrefix.trim(),
                        tokenCb = graph.driveAuth.asRustCallback(),
                        syncPassword = syncPassword,
                        protocol = protocol.toUInt(),
                    )
                }
            }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Cloud Sync (Hosts & Vault)") },
                navigationIcon = {
                    IconButton(onClick = onBack) {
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
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
        ) {
            if (conflictCount > 0) {
                Card(
                    onClick = onOpenConflicts,
                    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.errorContainer),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.padding(12.dp),
                    ) {
                        Icon(Icons.Default.Warning, contentDescription = null, tint = MaterialTheme.colorScheme.onErrorContainer)
                        Text(
                            " $conflictCount sync conflict(s) require resolution",
                            color = MaterialTheme.colorScheme.onErrorContainer,
                        )
                    }
                }
            }

            Text("Sync Scope: Connections + Credentials only", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.secondary)

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilterChip(selected = protocol == 3, onClick = { protocol = 3 }, label = { Text("Protocol v3") })
                FilterChip(selected = protocol == 2, onClick = { protocol = 2 }, label = { Text("Protocol v2") })
            }

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilterChip(selected = backend == "webdav", onClick = { backend = "webdav" }, label = { Text("WebDAV") })
                FilterChip(selected = backend == "s3", onClick = { backend = "s3" }, label = { Text("S3") })
                FilterChip(selected = backend == "drive", onClick = { backend = "drive" }, label = { Text("Google Drive") })
            }

            when (backend) {
                "webdav" -> {
                    OutlinedTextField(value = davUrl, onValueChange = { davUrl = it }, label = { Text("WebDAV HTTPS URL") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                    OutlinedTextField(value = davUser, onValueChange = { davUser = it }, label = { Text("Username") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                    OutlinedTextField(value = davPass, onValueChange = { davPass = it }, label = { Text("Password") }, visualTransformation = PasswordVisualTransformation(), singleLine = true, modifier = Modifier.fillMaxWidth())
                }
                "s3" -> {
                    OutlinedTextField(value = s3Endpoint, onValueChange = { s3Endpoint = it }, label = { Text("HTTPS Endpoint") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedTextField(value = s3Region, onValueChange = { s3Region = it }, label = { Text("Region") }, singleLine = true, modifier = Modifier.weight(1f))
                        OutlinedTextField(value = s3Bucket, onValueChange = { s3Bucket = it }, label = { Text("Bucket") }, singleLine = true, modifier = Modifier.weight(1f))
                    }
                    OutlinedTextField(value = s3Prefix, onValueChange = { s3Prefix = it }, label = { Text("Prefix") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                    OutlinedTextField(value = s3Access, onValueChange = { s3Access = it }, label = { Text("Access Key ID") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                    OutlinedTextField(value = s3Secret, onValueChange = { s3Secret = it }, label = { Text("Secret Access Key") }, visualTransformation = PasswordVisualTransformation(), singleLine = true, modifier = Modifier.fillMaxWidth())
                }
                "drive" -> {
                    OutlinedTextField(value = drivePrefix, onValueChange = { drivePrefix = it }, label = { Text("AppData Prefix") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                    OutlinedTextField(value = driveClientId, onValueChange = { driveClientId = it }, label = { Text("OAuth Client ID (same as Desktop)") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                    OutlinedTextField(
                        value = driveClientSecret,
                        onValueChange = { driveClientSecret = it },
                        label = { Text("OAuth Client Secret") },
                        visualTransformation = PasswordVisualTransformation(),
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedButton(
                        enabled = !driveAuthorizing,
                        onClick = {
                            scope.launch {
                                errorText = null
                                driveAuthorizing = true
                                try {
                                    if (driveClientId.isNotBlank()) {
                                        statusText = "Opening browser for Google Drive authorization..."
                                        graph.driveAuth.authorizeInBrowser(driveClientId, driveClientSecret)
                                            .onSuccess { tok ->
                                                driveTokenInput = tok
                                                statusText = "Google Drive authorized"
                                            }
                                            .onFailure { errorText = it.message }
                                    } else {
                                        graph.driveAuth.requestAuthorization()
                                            .onSuccess { out ->
                                                when (out) {
                                                    is DriveAuthOutcome.TokenReady -> {
                                                        driveTokenInput = out.accessToken
                                                        statusText = "Google Drive connected"
                                                    }
                                                    is DriveAuthOutcome.NeedsConsent -> {
                                                        consentLauncher.launch(IntentSenderRequest.Builder(out.intent).build())
                                                    }
                                                }
                                            }
                                            .onFailure { errorText = it.message }
                                    }
                                } finally {
                                    driveAuthorizing = false
                                }
                            }
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) { Text(if (driveAuthorizing) "Authorizing in Browser..." else "Authorize Google Drive") }
                    OutlinedTextField(
                        value = driveTokenInput,
                        onValueChange = { driveTokenInput = it },
                        label = { Text("OAuth Access Token") },
                        visualTransformation = PasswordVisualTransformation(),
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }

            OutlinedTextField(
                value = syncPassword,
                onValueChange = { syncPassword = it },
                label = { Text("Sync Master Password (E2EE)") },
                visualTransformation = PasswordVisualTransformation(),
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )

            statusText?.let { Text(it, color = MaterialTheme.colorScheme.primary) }
            errorText?.let { Text(it, color = MaterialTheme.colorScheme.error) }

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
                OutlinedButton(
                    enabled = !busy,
                    onClick = {
                        scope.launch {
                            busy = true
                            errorText = null
                            applyConfigure()
                                .onSuccess {
                                    val preview = withContext(Dispatchers.IO) { runCatching { graph.core.syncPreview() } }
                                    preview.onSuccess { p ->
                                        statusText = "Preview: +${p.added} ~${p.changed} -${p.deleted}, publish ${p.publish}, conflicts ${p.conflicts}"
                                    }.onFailure { errorText = it.message }
                                }
                                .onFailure { errorText = it.message }
                            busy = false
                        }
                    },
                    modifier = Modifier.weight(1f),
                ) { Text("Preview") }

                Button(
                    enabled = !busy,
                    onClick = {
                        scope.launch {
                            busy = true
                            errorText = null
                            applyConfigure()
                                .onSuccess {
                                    val report = withContext(Dispatchers.IO) { runCatching { graph.core.syncNow() } }
                                    report.onSuccess { r ->
                                        statusText = "Synced: ${r.opsApplied} ops applied, ${r.profilesTotal} hosts, ${r.conflictsStaged} conflicts"
                                        refreshStatus()
                                    }.onFailure { errorText = it.message }
                                }
                                .onFailure { errorText = it.message }
                            busy = false
                        }
                    },
                    modifier = Modifier.weight(1f),
                ) { Text("Sync Now") }
            }

            Text("Device ID: $deviceId", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)

            if (protocol == 3 && peers.isNotEmpty()) {
                Text("Protocol v3 Devices", style = MaterialTheme.typography.titleSmall)
                peers.forEach { p ->
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
                        Text("${p.deviceId.take(8)}... (${p.state})", modifier = Modifier.weight(1f))
                        if (p.state != "retired" && p.state != "self") {
                            OutlinedButton(onClick = {
                                scope.launch {
                                    withContext(Dispatchers.IO) { runCatching { graph.core.retireSyncDevice(p.deviceId) } }
                                    refreshStatus()
                                }
                            }) { Text("Retire") }
                        }
                    }
                }
            }
        }
    }
}
