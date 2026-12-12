package com.aerotab.mobile.session

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.runBlocking
import uniffi.aerotab_mobile_ffi.AuthPromptCallback
import uniffi.aerotab_mobile_ffi.HostKeyCallback

sealed interface ActivePrompt {
    data class HostKey(
        val hostPort: String,
        val keyType: String,
        val fingerprintSha256: String,
        val existingKeyB64: String?,
        val offeredKeyB64: String,
        val isMismatch: Boolean,
        val response: CompletableDeferred<Boolean>,
    ) : ActivePrompt

    data class Password(
        val prompt: String,
        val isPassphrase: Boolean,
        val response: CompletableDeferred<String?>,
    ) : ActivePrompt
}

/**
 * Coordinates interactive TOFU / host-key mismatch and password prompts from Rust
 * SSH worker threads into Compose dialogs.
 */
class PromptBroker {
    private val _activePrompt = MutableStateFlow<ActivePrompt?>(null)
    val activePrompt: StateFlow<ActivePrompt?> = _activePrompt.asStateFlow()

    fun asHostKeyCallback(): HostKeyCallback = object : HostKeyCallback {
        override fun verifyHostKey(
            hostPort: String,
            keyType: String,
            fingerprintSha256: String,
            existingKeyB64: String?,
            offeredKeyB64: String,
        ): Boolean {
            val deferred = CompletableDeferred<Boolean>()
            _activePrompt.value = ActivePrompt.HostKey(
                hostPort = hostPort,
                keyType = keyType,
                fingerprintSha256 = fingerprintSha256,
                existingKeyB64 = existingKeyB64,
                offeredKeyB64 = offeredKeyB64,
                isMismatch = existingKeyB64 != null,
                response = deferred,
            )
            return try {
                runBlocking { deferred.await() }
            } finally {
                _activePrompt.compareAndSet(_activePrompt.value, null)
            }
        }
    }

    fun asAuthPromptCallback(): AuthPromptCallback = object : AuthPromptCallback {
        override fun promptSecret(prompt: String, isPassphrase: Boolean): String? {
            val deferred = CompletableDeferred<String?>()
            _activePrompt.value = ActivePrompt.Password(
                prompt = prompt,
                isPassphrase = isPassphrase,
                response = deferred,
            )
            return try {
                runBlocking { deferred.await() }
            } finally {
                _activePrompt.compareAndSet(_activePrompt.value, null)
            }
        }
    }

    fun answerHostKey(accept: Boolean) {
        val current = _activePrompt.value as? ActivePrompt.HostKey ?: return
        current.response.complete(accept)
        _activePrompt.value = null
    }

    fun answerPassword(secret: String?) {
        val current = _activePrompt.value as? ActivePrompt.Password ?: return
        current.response.complete(secret)
        _activePrompt.value = null
    }

    fun cancelAll() {
        when (val p = _activePrompt.value) {
            is ActivePrompt.HostKey -> p.response.complete(false)
            is ActivePrompt.Password -> p.response.complete(null)
            null -> {}
        }
        _activePrompt.value = null
    }
}
