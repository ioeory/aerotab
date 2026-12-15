package com.aerotab.mobile.data

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.util.Base64
import com.google.android.gms.auth.api.identity.AuthorizationRequest
import com.google.android.gms.auth.api.identity.Identity
import com.google.android.gms.common.api.Scope
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.HttpURLConnection
import java.net.InetAddress
import java.net.ServerSocket
import java.net.URL
import java.net.URLDecoder
import java.net.URLEncoder
import java.security.MessageDigest
import java.security.SecureRandom
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import org.json.JSONObject
import uniffi.aerotab_mobile_ffi.DriveTokenCallback

sealed interface DriveAuthOutcome {
    data class TokenReady(val accessToken: String) : DriveAuthOutcome
    data class NeedsConsent(val intent: PendingIntent) : DriveAuthOutcome
}

/**
 * Bridges Google Drive appDataFolder OAuth into Rust's synchronous `DriveTokenCallback`.
 *
 * Primary path: System Browser + Loopback PKCE (`http://127.0.0.1:<port>/oauth/callback`)
 * using the same Desktop OAuth Client ID + Client Secret as AeroTab Desktop so both
 * platforms share the exact same Google Cloud project `appDataFolder` without requiring
 * APK SHA-1 registration or Google Play Services.
 */
class DriveAuth(
    private val context: Context,
    private val secrets: SecretPrefs,
) {
    private val driveScope = Scope(DRIVE_SCOPE)

    suspend fun authorizeInBrowser(clientId: String, clientSecret: String?): Result<String> =
        withContext(Dispatchers.IO) {
            runCatching {
                val cleanId = clientId.trim()
                require(cleanId.isNotEmpty()) { "Google OAuth Client ID is required" }
                val cleanSecret = clientSecret?.trim()?.ifEmpty { null }
                    ?: savedClientSecret()?.trim()?.ifEmpty { null }

                secrets.putString(SecretPrefs.KEY_DRIVE_CLIENT_ID, cleanId)
                if (cleanSecret != null) {
                    secrets.putString(SecretPrefs.KEY_DRIVE_CLIENT_SECRET, cleanSecret)
                }

                val verifier = randomUrlSafe(32)
                val state = randomUrlSafe(32)
                val challenge = sha256UrlSafe(verifier)

                ServerSocket(0, 1, InetAddress.getByName("127.0.0.1")).use { server ->
                    server.soTimeout = 180_000
                    val redirectUri = "http://127.0.0.1:${server.localPort}/oauth/callback"
                    val authUri = Uri.parse("https://accounts.google.com/o/oauth2/v2/auth")
                        .buildUpon()
                        .appendQueryParameter("client_id", cleanId)
                        .appendQueryParameter("redirect_uri", redirectUri)
                        .appendQueryParameter("response_type", "code")
                        .appendQueryParameter("scope", DRIVE_SCOPE)
                        .appendQueryParameter("code_challenge", challenge)
                        .appendQueryParameter("code_challenge_method", "S256")
                        .appendQueryParameter("state", state)
                        .appendQueryParameter("access_type", "offline")
                        .appendQueryParameter("prompt", "consent")
                        .build()

                    withContext(Dispatchers.Main) {
                        val intent = Intent(Intent.ACTION_VIEW, authUri).apply {
                            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                        }
                        context.startActivity(intent)
                    }

                    val code = awaitLoopbackCode(server, state)
                    val form = linkedMapOf(
                        "client_id" to cleanId,
                        "code" to code,
                        "code_verifier" to verifier,
                        "redirect_uri" to redirectUri,
                        "grant_type" to "authorization_code",
                    )
                    if (cleanSecret != null) {
                        form["client_secret"] = cleanSecret
                    }
                    val json = postTokenForm(form)
                    val accessToken = json.optString("access_token").trim()
                    require(accessToken.isNotEmpty()) { "Google OAuth returned no access_token" }
                    val refreshToken = json.optString("refresh_token").trim().ifEmpty {
                        secrets.getString(SecretPrefs.KEY_DRIVE_REFRESH_TOKEN)?.trim().orEmpty()
                    }
                    val expiresIn = json.optLong("expires_in", 3600L)
                    val expiresAt = (System.currentTimeMillis() / 1000L) + expiresIn

                    secrets.putString(SecretPrefs.KEY_DRIVE_TOKEN, accessToken)
                    if (refreshToken.isNotEmpty()) {
                        secrets.putString(SecretPrefs.KEY_DRIVE_REFRESH_TOKEN, refreshToken)
                    }
                    secrets.putString(SecretPrefs.KEY_DRIVE_EXPIRES_AT, expiresAt.toString())
                    accessToken
                }
            }
        }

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

    fun savedClientId(): String? = secrets.getString(SecretPrefs.KEY_DRIVE_CLIENT_ID)

    fun savedClientSecret(): String? = secrets.getString(SecretPrefs.KEY_DRIVE_CLIENT_SECRET)

    fun currentToken(): String? = secrets.getString(SecretPrefs.KEY_DRIVE_TOKEN)

    fun clearToken() {
        secrets.putString(SecretPrefs.KEY_DRIVE_TOKEN, null)
        secrets.putString(SecretPrefs.KEY_DRIVE_REFRESH_TOKEN, null)
        secrets.putString(SecretPrefs.KEY_DRIVE_EXPIRES_AT, null)
    }

    fun asRustCallback(): DriveTokenCallback = object : DriveTokenCallback {
        override fun getAccessToken(): String? {
            val existing = currentToken()?.trim()?.ifEmpty { null }
            val expiresAt = secrets.getString(SecretPrefs.KEY_DRIVE_EXPIRES_AT)?.toLongOrNull() ?: 0L
            val nowSec = System.currentTimeMillis() / 1000L
            if (existing != null && (expiresAt == 0L || expiresAt > nowSec + 60L)) {
                return existing
            }
            val refreshToken = secrets.getString(SecretPrefs.KEY_DRIVE_REFRESH_TOKEN)?.trim()?.ifEmpty { null }
            val clientId = savedClientId()?.trim()?.ifEmpty { null }
            if (refreshToken != null && clientId != null) {
                val refreshed = runCatching {
                    val form = linkedMapOf(
                        "client_id" to clientId,
                        "refresh_token" to refreshToken,
                        "grant_type" to "refresh_token",
                    )
                    savedClientSecret()?.trim()?.ifEmpty { null }?.let { form["client_secret"] = it }
                    val json = postTokenForm(form)
                    val nextToken = json.optString("access_token").trim()
                    require(nextToken.isNotEmpty()) { "empty access_token on refresh" }
                    val expiresIn = json.optLong("expires_in", 3600L)
                    secrets.putString(SecretPrefs.KEY_DRIVE_TOKEN, nextToken)
                    secrets.putString(
                        SecretPrefs.KEY_DRIVE_EXPIRES_AT,
                        ((System.currentTimeMillis() / 1000L) + expiresIn).toString(),
                    )
                    nextToken
                }.getOrNull()
                if (refreshed != null) return refreshed
            }
            return existing
        }
    }

    private fun awaitLoopbackCode(server: ServerSocket, expectedState: String): String {
        val deadlineMs = System.currentTimeMillis() + 180_000L
        while (System.currentTimeMillis() < deadlineMs) {
            val remaining = (deadlineMs - System.currentTimeMillis()).coerceAtLeast(1_000L).toInt()
            server.soTimeout = remaining
            server.accept().use { socket ->
                socket.soTimeout = 5_000
                val reader = BufferedReader(InputStreamReader(socket.getInputStream(), Charsets.UTF_8))
                val requestLine = reader.readLine().orEmpty()
                val target = requestLine.removePrefix("GET ").substringBefore(' ')
                val query = target.substringAfter('?', "")
                val path = target.substringBefore('?')
                val params = parseQuery(query)
                val valid = path == "/oauth/callback" &&
                    params["state"] == expectedState &&
                    !params["code"].isNullOrEmpty()
                val response = if (valid) {
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n\r\nAuthorization received. Return to AeroTab."
                } else {
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n\r\nInvalid authorization callback."
                }
                socket.getOutputStream().write(response.toByteArray(Charsets.UTF_8))
                socket.getOutputStream().flush()
                if (valid) {
                    return params["code"]!!
                }
            }
        }
        error("Google Drive authorization timed out")
    }

    private fun postTokenForm(fields: Map<String, String>): JSONObject {
        val body = fields.entries.joinToString("&") { (k, v) ->
            "${URLEncoder.encode(k, "UTF-8")}=${URLEncoder.encode(v, "UTF-8")}"
        }
        val conn = (URL("https://oauth2.googleapis.com/token").openConnection() as HttpURLConnection).apply {
            requestMethod = "POST"
            connectTimeout = 20_000
            readTimeout = 20_000
            doOutput = true
            setRequestProperty("Content-Type", "application/x-www-form-urlencoded")
        }
        try {
            conn.outputStream.use { it.write(body.toByteArray(Charsets.UTF_8)) }
            val status = conn.responseCode
            val stream = if (status in 200..299) conn.inputStream else conn.errorStream
            val text = stream?.bufferedReader(Charsets.UTF_8)?.use { it.readText() }.orEmpty()
            val json = runCatching { JSONObject(text) }.getOrElse { JSONObject() }
            if (status !in 200..299) {
                val err = json.optString("error").ifEmpty { "oauth_error" }
                val desc = json.optString("error_description")
                    .ifEmpty { "Google OAuth HTTP $status" }
                error("Google OAuth HTTP $status ($err): $desc")
            }
            return json
        } finally {
            conn.disconnect()
        }
    }

    private fun parseQuery(query: String): Map<String, String> {
        if (query.isEmpty()) return emptyMap()
        val out = LinkedHashMap<String, String>()
        for (pair in query.split('&')) {
            val idx = pair.indexOf('=')
            if (idx <= 0) continue
            val k = URLDecoder.decode(pair.substring(0, idx), "UTF-8")
            val v = URLDecoder.decode(pair.substring(idx + 1), "UTF-8")
            out[k] = v
        }
        return out
    }

    private fun randomUrlSafe(byteCount: Int): String {
        val bytes = ByteArray(byteCount)
        SecureRandom().nextBytes(bytes)
        return Base64.encodeToString(bytes, Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)
    }

    private fun sha256UrlSafe(input: String): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(input.toByteArray(Charsets.US_ASCII))
        return Base64.encodeToString(digest, Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)
    }

    companion object {
        private const val DRIVE_SCOPE = "https://www.googleapis.com/auth/drive.appdata"
    }
}
