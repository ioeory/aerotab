package com.aerotab.mobile.data

import androidx.fragment.app.FragmentActivity
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import uniffi.aerotab_mobile_ffi.MobileCore

data class LockState(
    val known: Boolean = false,
    val initialized: Boolean = false,
    val locked: Boolean = true,
    val biometricEnabled: Boolean = false,
    val biometricAvailable: Boolean = false,
    val error: String? = null,
)

/**
 * Coordinates Vault master-password & biometric lock state and background auto-lock.
 */
class AppLockManager(
    private val core: MobileCore,
    private val vaultKeyStore: VaultKeyStore,
) {
    private val _state = MutableStateFlow(LockState())
    val state: StateFlow<LockState> = _state.asStateFlow()

    @Volatile
    private var backgroundedAtMs: Long? = null

    suspend fun refresh() {
        val init = withContext(Dispatchers.IO) { core.isVaultInitialized() }
        val unlocked = withContext(Dispatchers.IO) { core.isVaultUnlocked() }
        _state.value = LockState(
            known = true,
            initialized = init,
            locked = !unlocked,
            biometricEnabled = vaultKeyStore.hasEnrolledDek(),
            biometricAvailable = vaultKeyStore.isBiometricAvailable(),
        )
    }

    suspend fun initVault(password: String): Result<Unit> = withContext(Dispatchers.IO) {
        runCatching { core.initVault(password) }.also {
            if (it.isSuccess) {
                refresh()
            } else {
                _state.value = _state.value.copy(error = it.exceptionOrNull()?.message)
            }
        }
    }

    suspend fun unlockWithPassword(password: String): Result<Unit> = withContext(Dispatchers.IO) {
        runCatching { core.unlockVault(password) }.also {
            if (it.isSuccess) {
                refresh()
            } else {
                _state.value = _state.value.copy(error = it.exceptionOrNull()?.message ?: "Bad password")
            }
        }
    }

    suspend fun unlockWithBiometrics(activity: FragmentActivity): Result<Unit> {
        val dekRes = vaultKeyStore.unwrapDek(activity)
        val dek = dekRes.getOrElse { err ->
            _state.value = _state.value.copy(
                biometricEnabled = vaultKeyStore.hasEnrolledDek(),
                error = err.message ?: "Biometric unlock failed",
            )
            return Result.failure(err)
        }
        return withContext(Dispatchers.IO) {
            runCatching { core.unlockVaultWithDek(dek) }.also {
                dek.fill(0)
                if (it.isSuccess) refresh()
            }
        }
    }

    suspend fun enableBiometrics(activity: FragmentActivity): Result<Unit> {
        val dek = withContext(Dispatchers.IO) {
            runCatching { core.exportVaultDek() }
        }.getOrElse { return Result.failure(it) }
        return try {
            vaultKeyStore.enrollDek(activity, dek).also {
                _state.value = _state.value.copy(biometricEnabled = vaultKeyStore.hasEnrolledDek())
            }
        } finally {
            dek.fill(0)
        }
    }

    fun disableBiometrics() {
        vaultKeyStore.clearEnrollment()
        _state.value = _state.value.copy(biometricEnabled = false)
    }

    suspend fun lockNow() {
        withContext(Dispatchers.IO) { core.lockVault() }
        refresh()
    }

    fun onForeground(timeoutSeconds: Long = 180L) {
        val bg = backgroundedAtMs ?: return
        backgroundedAtMs = null
        val elapsedSec = (System.currentTimeMillis() - bg) / 1000L
        if (timeoutSeconds > 0 && elapsedSec >= timeoutSeconds) {
            core.lockVault()
            _state.value = _state.value.copy(locked = true)
        }
    }

    fun onBackground() {
        backgroundedAtMs = System.currentTimeMillis()
    }

    fun clearError() {
        _state.value = _state.value.copy(error = null)
    }
}
