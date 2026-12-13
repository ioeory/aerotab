package com.aerotab.mobile.ui.forwards

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Button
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
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import com.aerotab.mobile.data.AppGraph
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.aerotab_mobile_ffi.ForwardingRuleRecord
import uniffi.aerotab_mobile_ffi.ProfileSummary

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ForwardEditScreen(
    graph: AppGraph,
    ruleId: String?,
    onDone: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var profiles by remember { mutableStateOf<List<ProfileSummary>>(emptyList()) }
    var name by remember { mutableStateOf("") }
    var profileId by remember { mutableStateOf<String?>(null) }
    var kind by remember { mutableStateOf("local") }
    var bindHost by remember { mutableStateOf("127.0.0.1") }
    var bindPort by remember { mutableStateOf("8080") }
    var targetHost by remember { mutableStateOf("127.0.0.1") }
    var targetPort by remember { mutableStateOf("80") }
    var hostMenuOpen by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(ruleId) {
        withContext(Dispatchers.IO) {
            profiles = runCatching { graph.core.listProfiles().filter { it.kind == "ssh" } }.getOrDefault(emptyList())
            if (ruleId != null) {
                val r = graph.core.listForwardingRules().firstOrNull { it.id == ruleId }
                if (r != null) {
                    name = r.name
                    profileId = r.profileId
                    kind = r.kind
                    bindHost = r.bindHost
                    bindPort = r.bindPort.toInt().toString()
                    targetHost = r.targetHost
                    targetPort = r.targetPort.toInt().toString()
                }
            } else if (profileId == null && profiles.isNotEmpty()) {
                profileId = profiles.first().id
            }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(if (ruleId == null) "New Forward Rule" else "Edit Forward Rule") },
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
            OutlinedTextField(value = name, onValueChange = { name = it }, label = { Text("Rule Name") }, singleLine = true, modifier = Modifier.fillMaxWidth())

            val hostLabel = profiles.firstOrNull { it.id == profileId }?.name ?: "Select SSH Host"
            ExposedDropdownMenuBox(expanded = hostMenuOpen, onExpandedChange = { hostMenuOpen = it }) {
                OutlinedTextField(
                    value = hostLabel,
                    onValueChange = {},
                    readOnly = true,
                    label = { Text("Via SSH Profile") },
                    trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(expanded = hostMenuOpen) },
                    modifier = Modifier.menuAnchor(ExposedDropdownMenuAnchorType.PrimaryNotEditable).fillMaxWidth(),
                )
                ExposedDropdownMenu(expanded = hostMenuOpen, onDismissRequest = { hostMenuOpen = false }) {
                    profiles.forEach { p ->
                        DropdownMenuItem(
                            text = { Text("${p.name} (${p.host})") },
                            onClick = { profileId = p.id; hostMenuOpen = false },
                        )
                    }
                }
            }

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilterChip(selected = kind == "local", onClick = { kind = "local" }, label = { Text("Local (-L)") })
                FilterChip(selected = kind == "remote", onClick = { kind = "remote" }, label = { Text("Remote (-R)") })
                FilterChip(selected = kind == "dynamic", onClick = { kind = "dynamic" }, label = { Text("SOCKS5 (-D)") })
            }

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(value = bindHost, onValueChange = { bindHost = it }, label = { Text("Bind Host") }, singleLine = true, modifier = Modifier.weight(1f))
                OutlinedTextField(value = bindPort, onValueChange = { bindPort = it }, label = { Text("Bind Port") }, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number), singleLine = true, modifier = Modifier.weight(0.6f))
            }

            if (kind != "dynamic") {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(value = targetHost, onValueChange = { targetHost = it }, label = { Text("Target Host") }, singleLine = true, modifier = Modifier.weight(1f))
                    OutlinedTextField(value = targetPort, onValueChange = { targetPort = it }, label = { Text("Target Port") }, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number), singleLine = true, modifier = Modifier.weight(0.6f))
                }
            }

            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            Button(
                onClick = {
                    val bp = bindPort.toIntOrNull()?.takeIf { it in 0..65535 }
                    val tp = if (kind == "dynamic") 0 else targetPort.toIntOrNull()?.takeIf { it in 1..65535 }
                    val pid = profileId
                    if (name.isBlank() || pid == null || bp == null || tp == null) {
                        error = "Rule name, SSH profile, and valid ports required."
                        return@Button
                    }
                    scope.launch {
                        withContext(Dispatchers.IO) {
                            graph.core.upsertForwardingRule(
                                ForwardingRuleRecord(
                                    id = ruleId ?: "",
                                    name = name.trim(),
                                    profileId = pid,
                                    kind = kind,
                                    bindHost = bindHost.trim(),
                                    bindPort = bp.toUShort(),
                                    targetHost = if (kind == "dynamic") "" else targetHost.trim(),
                                    targetPort = tp.toUShort(),
                                ),
                            )
                        }
                        onDone()
                    }
                },
                modifier = Modifier.fillMaxWidth(),
            ) { Text("Save Rule") }
        }
    }
}
