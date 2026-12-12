package com.aerotab.mobile.data

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import com.google.android.gms.auth.api.identity.AuthorizationRequest
import com.google.android.gms.auth.api.identity.Identity
import com.google.android.gms.common.api.Scope
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.suspendCancellableCoroutine
import uniffi.aerotab_mobile_ffi.DriveTokenCallback
import uniffi.aerotab_mobile_ffi.FfiException

sealed interface DriveAuthOutcome {
    data class TokenReady(val accessToken: String) : DriveAuthOutcome
    data class NeedsConsent(val intent: PendingIntent) : DriveAuthOutcome
}

/**
 * Bridges Google Play Services Drive appDataFolder OAuth authorization into
 * Rust's synchronous `DriveTokenCallback`.
 */
class DriveAuth(
    private val context: Context,
    private val secrets: SecretPrefs,
) {
    private val driveScope = Scope("https://www.googleapis.com/auth/drive.appdata")

    suspend fun requestAuthorization(): Result<DriveAuthOutcome> = runCatching {
        val req = AuthorizationRequest.builder()
            .setRequestedScopes(listOf(driveScope))
            .build()
        val result = suspendCancellableCoroutine { cont ->
            Identity.getAuthorizationClient(context)
                .authorize(req)
                .addOnSuccessListener { res ->
                    if (cont.isActive) cont.resume(res)
                }
                .addOnFailureListener { err ->
                    if (cont.isActive) cont.resumeWithException(err)
                }
        }
        val pending = result.pendingIntent
        if (result.hasResolution() && pending != null) {
            DriveAuthOutcome.NeedsConsent(pending)
        } else {
            val token = result.accessToken
                ?: error("Google authorization returned no access token")
            secrets.putString(SecretPrefs.KEY_DRIVE_TOKEN, token)
            DriveAuthOutcome.TokenReady(token)
        }
    }

    fun handleAuthorizationResult(data: Intent?): Result<String> = runCatching {
        val res = Identity.getAuthorizationClient(context).getAuthorizationResultFromIntent(data)
        val token = res.accessToken ?: error("Consent completed without access token")
        secrets.putString(SecretPrefs.KEY_DRIVE_TOKEN, token)
        token
    }

    fun saveManualToken(token: String) {
        secrets.putString(SecretPrefs.KEY_DRIVE_TOKEN, token.trim().ifEmpty { null })
    }

    fun currentToken(): String? = secrets.getString(SecretPrefs.KEY_DRIVE_TOKEN)

    fun clearToken() = secrets.putString(SecretPrefs.KEY_DRIVE_TOKEN, null)

    fun asRustCallback(): DriveTokenCallback = object : DriveTokenCallback {
        override fun getAccessToken(): String {
            return currentToken()
                ?: throw FfiException.Sync("Google Drive access token unavailable; re-authorize in Sync settings")
        }
    }
}
