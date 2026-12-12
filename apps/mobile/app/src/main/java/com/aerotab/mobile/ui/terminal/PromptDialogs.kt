package com.aerotab.mobile.ui.terminal

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import com.aerotab.mobile.session.ActivePrompt
import com.aerotab.mobile.session.PromptBroker

@Composable
fun PromptDialogs(
    prompt: ActivePrompt?,
    broker: PromptBroker,
) {
    when (prompt) {
        is ActivePrompt.HostKey -> {
            AlertDialog(
                onDismissRequest = { broker.answerHostKey(false) },
                title = {
                    Text(if (prompt.isMismatch) "HOST KEY CHANGED!" else "Trust Host Key?")
                },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        if (prompt.isMismatch) {
                            Surface(
                                color = MaterialTheme.colorScheme.errorContainer,
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Text(
                                    "Warning: Remote host key for ${prompt.hostPort} does not match the pinned key! Possible MITM attack.",
                                    color = MaterialTheme.colorScheme.onErrorContainer,
                                    modifier = Modifier.padding(8.dp),
                                )
                            }
                        } else {
                            Text("First connection to ${prompt.hostPort}. Verify the fingerprint:")
                        }
                        Text("Type: ${prompt.keyType}")
                        Text(
                            prompt.fingerprintSha256,
                            fontFamily = FontFamily.Monospace,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                },
                confirmButton = {
                    Button(
                        onClick = { broker.answerHostKey(true) },
                        colors = if (prompt.isMismatch) {
                            ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error)
                        } else {
                            ButtonDefaults.buttonColors()
                        },
                    ) {
                        Text(if (prompt.isMismatch) "Trust & Replace" else "Trust Key")
                    }
                },
                dismissButton = {
                    TextButton(onClick = { broker.answerHostKey(false) }) { Text("Reject") }
                },
            )
        }
        is ActivePrompt.Password -> {
            var secret by remember(prompt) { mutableStateOf("") }
            AlertDialog(
                onDismissRequest = { broker.answerPassword(null) },
                title = { Text(if (prompt.isPassphrase) "Key Passphrase" else "SSH Password") },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(prompt.prompt)
                        OutlinedTextField(
                            value = secret,
                            onValueChange = { secret = it },
                            visualTransformation = PasswordVisualTransformation(),
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                },
                confirmButton = {
                    Button(onClick = { broker.answerPassword(secret) }) { Text("Submit") }
                },
                dismissButton = {
                    TextButton(onClick = { broker.answerPassword(null) }) { Text("Cancel") }
                },
            )
        }
        null -> {}
    }
}
