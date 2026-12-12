package com.aerotab.mobile.data

import android.content.Context
import com.aerotab.mobile.session.FileSession
import com.aerotab.mobile.session.SessionRegistry
import com.aerotab.mobile.session.TransferNotifier
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.aerotab_mobile_ffi.MobileCore

/**
 * Application-scoped dependency container holding Rust `MobileCore` and Android platform managers.
 */
class AppGraph(context: Context) {
    private val appContext = context.applicationContext

    val dataDir: File = File(appContext.filesDir, "aerotab").apply { mkdirs() }
    val core: MobileCore = MobileCore.open(dataDir.absolutePath)

    val vaultKeyStore = VaultKeyStore(appContext)
    val secretPrefs = SecretPrefs(appContext)
    val lock = AppLockManager(core, vaultKeyStore)
    val driveAuth = DriveAuth(appContext, secretPrefs)
    val sessions = SessionRegistry(appContext, core)
    val transferNotifier = TransferNotifier(appContext)

    fun createFileSession(): FileSession = FileSession(
        context = appContext,
        core = core,
        promptBroker = sessions.promptBroker,
        notifier = transferNotifier,
    )

    /**
     * Re-wires stored sync engine configuration on launch or after unlock using
     * credentials safeguarded in Keystore-encrypted `SecretPrefs`.
     */
    suspend fun bootstrapSyncIfConfigured(): Boolean = withContext(Dispatchers.IO) {
        if (core.isSyncConfigured()) return@withContext true
        val desc = core.getSyncDescriptor() ?: return@withContext false
        val syncMaster = secretPrefs.getString(SecretPrefs.KEY_SYNC_MASTER) ?: return@withContext false
        runCatching {
            when (desc.backendKind) {
                "webdav" -> {
                    val pass = secretPrefs.getString(SecretPrefs.KEY_WEBDAV_PASS) ?: ""
                    core.configureWebdavSync(
                        url = desc.endpoint,
                        username = desc.username.orEmpty(),
                        password = pass,
                        syncPassword = syncMaster,
                        protocol = desc.protocol,
                    )
                }
                "s3" -> {
                    val ak = secretPrefs.getString(SecretPrefs.KEY_S3_ACCESS) ?: return@withContext false
                    val sk = secretPrefs.getString(SecretPrefs.KEY_S3_SECRET) ?: return@withContext false
                    val tok = secretPrefs.getString(SecretPrefs.KEY_S3_SESSION)
                    core.configureS3Sync(
                        endpoint = desc.endpoint,
                        region = desc.region.orEmpty(),
                        bucket = desc.bucket.orEmpty(),
                        prefix = desc.prefix.orEmpty(),
                        accessKeyId = ak,
                        secretAccessKey = sk,
                        sessionToken = tok,
                        pathStyle = true,
                        syncPassword = syncMaster,
                        protocol = desc.protocol,
                    )
                }
                "drive" -> {
                    core.configureDriveSync(
                        prefix = desc.prefix.orEmpty(),
                        tokenCb = driveAuth.asRustCallback(),
                        syncPassword = syncMaster,
                        protocol = desc.protocol,
                    )
                }
                else -> return@withContext false
            }
            true
        }.getOrDefault(false)
    }
}
