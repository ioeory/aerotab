package com.aerotab.mobile.data

import android.content.Context
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.Base64
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlin.coroutines.resume
import kotlinx.coroutines.suspendCancellableCoroutine

/**
 * Protects the 32-byte Vault Data Encryption Key in Android Keystore using
 * hardware-backed AES-256-GCM gated behind BiometricPrompt authentication.
 */
class VaultKeyStore(context: Context) {
    private val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
    private val appContext = context.applicationContext

    fun isBiometricAvailable(): Boolean {
        val mgr = BiometricManager.from(appContext)
        return mgr.canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG) ==
            BiometricManager.BIOMETRIC_SUCCESS
    }

    fun hasEnrolledDek(): Boolean =
        prefs.contains(KEY_CIPHER) && prefs.contains(KEY_IV) && keystoreKey() != null

    fun clearEnrollment() {
        prefs.edit().remove(KEY_CIPHER).remove(KEY_IV).apply()
        runCatching {
            val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
            if (ks.containsAlias(KEY_ALIAS)) ks.deleteEntry(KEY_ALIAS)
        }
    }

    suspend fun enrollDek(activity: FragmentActivity, dek: ByteArray): Result<Unit> {
        return runCatching {
            val key = generateFreshKey()
            val cipher = Cipher.getInstance(TRANSFORMATION).apply {
                init(Cipher.ENCRYPT_MODE, key)
            }
            val authed = authenticateCrypto(
                activity = activity,
                cipher = cipher,
                title = "Enable Biometric Vault Unlock",
                subtitle = "Confirm biometrics to protect Vault key",
            )
            val sealed = authed.doFinal(dek)
            val iv = authed.iv
            prefs.edit()
                .putString(KEY_CIPHER, Base64.encodeToString(sealed, Base64.NO_WRAP))
                .putString(KEY_IV, Base64.encodeToString(iv, Base64.NO_WRAP))
                .apply()
        }.onFailure { err ->
            if (err is KeyPermanentlyInvalidatedException) clearEnrollment()
        }
    }

    suspend fun unwrapDek(activity: FragmentActivity): Result<ByteArray> {
        val ctB64 = prefs.getString(KEY_CIPHER, null)
            ?: return Result.failure(IllegalStateException("No enrolled biometric key"))
        val ivB64 = prefs.getString(KEY_IV, null)
            ?: return Result.failure(IllegalStateException("Missing IV"))
        val key = keystoreKey()
            ?: return Result.failure(IllegalStateException("Keystore key missing"))

        return runCatching {
            val iv = Base64.decode(ivB64, Base64.NO_WRAP)
            val cipher = Cipher.getInstance(TRANSFORMATION).apply {
                init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, iv))
            }
            val authed = authenticateCrypto(
                activity = activity,
                cipher = cipher,
                title = "Unlock AeroTab Vault",
                subtitle = "Authenticate to decrypt credentials",
            )
            authed.doFinal(Base64.decode(ctB64, Base64.NO_WRAP))
        }.onFailure { err ->
            if (err is KeyPermanentlyInvalidatedException) {
                clearEnrollment()
            }
        }
    }

    private suspend fun authenticateCrypto(
        activity: FragmentActivity,
        cipher: Cipher,
        title: String,
        subtitle: String,
    ): Cipher = suspendCancellableCoroutine { cont ->
        val executor = ContextCompat.getMainExecutor(activity)
        val callback = object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                val c = result.cryptoObject?.cipher
                if (c != null) {
                    if (cont.isActive) cont.resume(c)
                } else if (cont.isActive) {
                    cont.cancel(IllegalStateException("Missing cryptoObject cipher"))
                }
            }

            override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                if (cont.isActive) {
                    cont.cancel(IllegalStateException(errString.toString()))
                }
            }
        }
        val prompt = BiometricPrompt(activity, executor, callback)
        val info = BiometricPrompt.PromptInfo.Builder()
            .setTitle(title)
            .setSubtitle(subtitle)
            .setNegativeButtonText("Use Master Password")
            .setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
            .build()
        prompt.authenticate(info, BiometricPrompt.CryptoObject(cipher))
        cont.invokeOnCancellation { runCatching { prompt.cancelAuthentication() } }
    }

    private fun keystoreKey(): SecretKey? {
        val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
        return ks.getKey(KEY_ALIAS, null) as? SecretKey
    }

    private fun generateFreshKey(): SecretKey {
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE_PROVIDER)
        val builder = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUserAuthenticationRequired(true)
            .setInvalidatedByBiometricEnrollment(true)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            builder.setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
        } else {
            @Suppress("DEPRECATION")
            builder.setUserAuthenticationValidityDurationSeconds(-1)
        }
        gen.init(builder.build())
        return gen.generateKey()
    }

    companion object {
        private const val KEYSTORE_PROVIDER = "AndroidKeyStore"
        private const val KEY_ALIAS = "aerotab_vault_dek_biometric_v1"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val PREFS_NAME = "aerotab_biometric_dek"
        private const val KEY_CIPHER = "dek_ct"
        private const val KEY_IV = "dek_iv"
    }
}
