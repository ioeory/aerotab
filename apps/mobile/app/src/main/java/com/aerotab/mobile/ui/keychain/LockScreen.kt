package com.aerotab.mobile.ui.keychain

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Fingerprint
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.fragment.app.FragmentActivity
import com.aerotab.mobile.data.AppLockManager
import com.aerotab.mobile.data.LockState
import kotlinx.coroutines.launch

@Composable
fun LockScreen(
    lockManager: AppLockManager,
    lockState: LockState,
) {
    val scope = rememberCoroutineScope()
    val activity = LocalContext.current as? FragmentActivity
    var password by remember { mutableStateOf("") }
    var confirmPassword by remember { mutableStateOf("") }
    var localError by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }

    LaunchedEffect(lockState.biometricEnabled, lockState.locked) {
        if (lockState.locked && lockState.initialized && lockState.biometricEnabled && activity != null) {
            lockManager.unlockWithBiometrics(activity)
        }
    }

    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.background)
            .padding(24.dp),
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp),
            modifier = Modifier.widthIn(max = 400.dp).fillMaxWidth(),
        ) {
            Icon(
                Icons.Default.Lock,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.primary,
            )
            Text(
                text = if (lockState.initialized) "Unlock AeroTab Vault" else "Create Vault Master Password",
                style = MaterialTheme.typography.titleLarge,
            )
            Text(
                text = if (lockState.initialized) {
                    "Enter your Vault master password or use biometrics to decrypt credentials and synced secrets."
                } else {
                    "Your local Vault encrypts SSH passwords, tokens, and private keys with ChaCha20-Poly1305."
                },
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )

            OutlinedTextField(
                value = password,
                onValueChange = {
                    password = it
                    localError = null
                    lockManager.clearError()
                },
                label = { Text("Master Password") },
                visualTransformation = PasswordVisualTransformation(),
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )

            if (!lockState.initialized) {
                OutlinedTextField(
                    value = confirmPassword,
                    onValueChange = {
                        confirmPassword = it
                        localError = null
                    },
                    label = { Text("Confirm Master Password") },
                    visualTransformation = PasswordVisualTransformation(),
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
            }

            (localError ?: lockState.error)?.let { err ->
                Text(err, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
            }

            Spacer(Modifier.height(4.dp))
            Button(
                enabled = !busy && password.isNotEmpty(),
                onClick = {
                    if (!lockState.initialized && password != confirmPassword) {
                        localError = "Passwords do not match"
                        return@Button
                    }
                    scope.launch {
                        busy = true
                        if (lockState.initialized) {
                            lockManager.unlockWithPassword(password)
                        } else {
                            lockManager.initVault(password)
                        }
                        busy = false
                    }
                },
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(if (lockState.initialized) "Unlock" else "Initialize Vault")
            }

            if (lockState.initialized && lockState.biometricEnabled && activity != null) {
                OutlinedButton(
                    enabled = !busy,
                    onClick = {
                        scope.launch {
                            busy = true
                            lockManager.unlockWithBiometrics(activity)
                            busy = false
                        }
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Icon(Icons.Default.Fingerprint, contentDescription = null)
                    Text(" Unlock with Biometrics")
                }
            }
        }
    }
}
