package com.aerotab.mobile.session

import android.content.Context
import android.net.Uri
import java.io.File
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import uniffi.aerotab_mobile_ffi.MobileCore
import uniffi.aerotab_mobile_ffi.MobileSftpSession
import uniffi.aerotab_mobile_ffi.RemoteFileEntry
import uniffi.aerotab_mobile_ffi.TransferProgressCallback

data class TransferProgressState(
    val id: String,
    val label: String,
    val transferred: Long,
    val total: Long,
    val isUpload: Boolean,
)

/**
 * Manages one active SFTP directory browser and SAF streaming upload/download operations.
 */
class FileSession(
    private val context: Context,
    private val core: MobileCore,
    private val promptBroker: PromptBroker,
    private val notifier: TransferNotifier,
) {
    private var session: MobileSftpSession? = null

    private val _currentPath = MutableStateFlow(".")
    val currentPath: StateFlow<String> = _currentPath.asStateFlow()

    private val _entries = MutableStateFlow<List<RemoteFileEntry>>(emptyList())
    val entries: StateFlow<List<RemoteFileEntry>> = _entries.asStateFlow()

    private val _transfer = MutableStateFlow<TransferProgressState?>(null)
    val transfer: StateFlow<TransferProgressState?> = _transfer.asStateFlow()

    private val _busy = MutableStateFlow(false)
    val busy: StateFlow<Boolean> = _busy.asStateFlow()

    private val _error = MutableStateFlow<String?>(null)
    val error: StateFlow<String?> = _error.asStateFlow()

    suspend fun connect(profileId: String): Result<Unit> = withContext(Dispatchers.IO) {
        _busy.value = true
        _error.value = null
        runCatching {
            session?.disconnect()
            session?.close()
            val s = core.openSftp(profileId, promptBroker.asHostKeyCallback())
            session = s
            val home = runCatching { s.canonicalize(".") }.getOrDefault("/")
            _currentPath.value = home
            _entries.value = s.listDir(home)
        }.onFailure {
            _error.value = it.message ?: "Failed to open SFTP"
        }.also {
            _busy.value = false
        }
    }

    suspend fun navigateTo(path: String): Result<Unit> = withContext(Dispatchers.IO) {
        val s = session ?: return@withContext Result.failure(IllegalStateException("SFTP not connected"))
        _busy.value = true
        _error.value = null
        runCatching {
            val resolved = runCatching { s.canonicalize(path) }.getOrDefault(path)
            val list = s.listDir(resolved)
            _currentPath.value = resolved
            _entries.value = list
        }.onFailure {
            _error.value = it.message
        }.also {
            _busy.value = false
        }
    }

    suspend fun refresh(): Result<Unit> = navigateTo(_currentPath.value)

    suspend fun mkdir(name: String): Result<Unit> = withContext(Dispatchers.IO) {
        val s = session ?: return@withContext Result.failure(IllegalStateException("SFTP not connected"))
        val target = joinRemotePath(_currentPath.value, name)
        runCatching {
            s.mkdir(target)
        }.onSuccess {
            refresh()
        }.onFailure {
            _error.value = it.message
        }
    }

    suspend fun rename(oldName: String, newName: String): Result<Unit> = withContext(Dispatchers.IO) {
        val s = session ?: return@withContext Result.failure(IllegalStateException("SFTP not connected"))
        runCatching {
            s.rename(
                joinRemotePath(_currentPath.value, oldName),
                joinRemotePath(_currentPath.value, newName),
            )
        }.onSuccess {
            refresh()
        }.onFailure {
            _error.value = it.message
        }
    }

    suspend fun remove(entry: RemoteFileEntry): Result<Unit> = withContext(Dispatchers.IO) {
        val s = session ?: return@withContext Result.failure(IllegalStateException("SFTP not connected"))
        runCatching {
            s.remove(joinRemotePath(_currentPath.value, entry.name), entry.kind == "dir")
        }.onSuccess {
            refresh()
        }.onFailure {
            _error.value = it.message
        }
    }

    suspend fun readSmallText(remotePath: String): Result<String> = withContext(Dispatchers.IO) {
        val s = session ?: return@withContext Result.failure(IllegalStateException("SFTP not connected"))
        runCatching { s.readTextSmall(remotePath) }
    }

    suspend fun writeSmallText(remotePath: String, content: String): Result<Unit> = withContext(Dispatchers.IO) {
        val s = session ?: return@withContext Result.failure(IllegalStateException("SFTP not connected"))
        runCatching { s.writeTextSmall(remotePath, content) }.onSuccess { refresh() }
    }

    suspend fun downloadToUri(remotePath: String, fileName: String, destUri: Uri): Result<Unit> =
        withContext(Dispatchers.IO) {
            val s = session ?: return@withContext Result.failure(IllegalStateException("SFTP not connected"))
            val tid = UUID.randomUUID().toString()
            val notifId = tid.hashCode()
            val tmp = File(context.cacheDir, "sftp_dl_$tid")
            runCatching {
                _transfer.value = TransferProgressState(tid, "Downloading $fileName", 0, 0, false)
                s.downloadFile(
                    tid,
                    remotePath,
                    tmp.absolutePath,
                    object : TransferProgressCallback {
                        override fun onProgress(transferId: String, transferred: ULong, total: ULong) {
                            val d = transferred.toLong()
                            val t = total.toLong()
                            _transfer.value = TransferProgressState(tid, "Downloading $fileName", d, t, false)
                            notifier.updateProgress(notifId, "Downloading $fileName", d, t)
                        }
                    },
                )
                context.contentResolver.openOutputStream(destUri)?.use { out ->
                    tmp.inputStream().use { inp -> inp.copyTo(out) }
                } ?: error("Cannot open destination URI")
                notifier.finish(notifId, "Downloaded $fileName", "Saved locally")
            }.onFailure { err ->
                _error.value = err.message
                notifier.finish(notifId, "Download failed", err.message ?: "Error")
            }.also {
                _transfer.value = null
                tmp.delete()
            }
        }

    suspend fun uploadFromUri(srcUri: Uri, fileName: String): Result<Unit> = withContext(Dispatchers.IO) {
        val s = session ?: return@withContext Result.failure(IllegalStateException("SFTP not connected"))
        val tid = UUID.randomUUID().toString()
        val notifId = tid.hashCode()
        val tmp = File(context.cacheDir, "sftp_ul_$tid")
        val remoteDest = joinRemotePath(_currentPath.value, fileName)
        runCatching {
            context.contentResolver.openInputStream(srcUri)?.use { inp ->
                tmp.outputStream().use { out -> inp.copyTo(out) }
            } ?: error("Cannot read selected file")
            _transfer.value = TransferProgressState(tid, "Uploading $fileName", 0, tmp.length(), true)
            s.uploadFile(
                tid,
                tmp.absolutePath,
                remoteDest,
                object : TransferProgressCallback {
                    override fun onProgress(transferId: String, transferred: ULong, total: ULong) {
                        val d = transferred.toLong()
                        val t = total.toLong()
                        _transfer.value = TransferProgressState(tid, "Uploading $fileName", d, t, true)
                        notifier.updateProgress(notifId, "Uploading $fileName", d, t)
                    }
                },
            )
            notifier.finish(notifId, "Uploaded $fileName", "Saved to $remoteDest")
            refresh()
            Unit
        }.onFailure { err ->
            _error.value = err.message
            notifier.finish(notifId, "Upload failed", err.message ?: "Error")
        }.also {
            _transfer.value = null
            tmp.delete()
        }
    }

    fun cancelActiveTransfer() {
        val tid = _transfer.value?.id ?: return
        session?.cancelTransfer(tid)
    }

    fun close() {
        session?.disconnect()
        session?.close()
        session = null
    }
}

fun joinRemotePath(base: String, name: String): String {
    val cleanBase = base.trimEnd('/')
    return if (cleanBase.isEmpty()) "/$name" else "$cleanBase/$name"
}
