package com.aerotab.mobile.session

import android.os.Looper
import androidx.compose.ui.graphics.toArgb
import com.aerotab.mobile.ui.theme.TerminalColorTheme
import com.aerotab.mobile.ui.theme.TerminalThemes
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.connectbot.terminal.TerminalEmulator
import org.connectbot.terminal.TerminalEmulatorFactory
import uniffi.aerotab_mobile_ffi.MobileCore
import uniffi.aerotab_mobile_ffi.MobileSshSession
import uniffi.aerotab_mobile_ffi.ProfileSummary
import uniffi.aerotab_mobile_ffi.TerminalOutputCallback

sealed interface SessionState {
    data object Connecting : SessionState
    data object Connected : SessionState
    data class Ended(val reason: String) : SessionState
    data class Failed(val error: String) : SessionState
}

/**
 * Owns one SSH shell connection and its `termlib` TerminalEmulator.
 * Ended sessions keep their terminal scrollback readable without full-screen blockers.
 */
class TerminalSession(
    val id: String = UUID.randomUUID().toString(),
    val profile: ProfileSummary,
    private val core: MobileCore,
    private val promptBroker: PromptBroker,
    initialTheme: TerminalColorTheme = TerminalThemes.AeroSlate,
    private val onLifecycleChange: () -> Unit = {},
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private val _state = MutableStateFlow<SessionState>(SessionState.Connecting)
    val state: StateFlow<SessionState> = _state.asStateFlow()

    @Volatile
    private var rustSession: MobileSshSession? = null

    @Volatile
    private var currentCols: Int = 80

    @Volatile
    private var currentRows: Int = 24

    private val resizeDebouncer = ResizeDebouncer(scope, delayMs = 150L) { cols, rows ->
        currentCols = cols
        currentRows = rows
        withContext(Dispatchers.IO) {
            runCatching { rustSession?.resize(cols.toUInt(), rows.toUInt()) }
        }
    }

    val emulator: TerminalEmulator = TerminalEmulatorFactory.create(
        looper = Looper.getMainLooper(),
        initialRows = 24,
        initialCols = 80,
        defaultForeground = initialTheme.foreground,
        defaultBackground = initialTheme.background,
        onKeyboardInput = { bytes ->
            val s = rustSession ?: return@create
            scope.launch {
                runCatching { s.write(bytes) }
            }
        },
        onResize = { dim ->
            resizeDebouncer.submit(dim.columns, dim.rows)
        },
    ).also { emu ->
        emu.applyColorScheme(
            initialTheme.ansiArgb,
            initialTheme.foreground.toArgb(),
            initialTheme.background.toArgb(),
        )
    }

    fun applyTheme(theme: TerminalColorTheme) {
        emulator.applyColorScheme(
            theme.ansiArgb,
            theme.foreground.toArgb(),
            theme.background.toArgb(),
        )
    }

    fun start() {
        _state.value = SessionState.Connecting
        scope.launch {
            val res = runCatching {
                core.connectSsh(
                    profileId = profile.id,
                    cols = currentCols.toUInt(),
                    rows = currentRows.toUInt(),
                    hostKeyCb = promptBroker.asHostKeyCallback(),
                    authPromptCb = promptBroker.asAuthPromptCallback(),
                    outputCb = object : TerminalOutputCallback {
                        override fun onOutput(data: ByteArray) {
                            scope.launch(Dispatchers.Main.immediate) {
                                emulator.writeInput(data)
                            }
                        }

                        override fun onClosed(reason: String) {
                            scope.launch(Dispatchers.Main.immediate) {
                                emulator.writeInput("\r\n[session ended]\r\n".toByteArray())
                            }
                            _state.value = SessionState.Ended(reason)
                            onLifecycleChange()
                        }
                    },
                )
            }
            res.onSuccess { session ->
                rustSession = session
                _state.value = SessionState.Connected
                onLifecycleChange()
            }.onFailure { err ->
                val msg = err.message ?: "Connection failed"
                scope.launch(Dispatchers.Main.immediate) {
                    emulator.writeInput("\r\n[connection failed: $msg]\r\n".toByteArray())
                }
                _state.value = SessionState.Failed(msg)
                onLifecycleChange()
            }
        }
    }

    fun sendBytes(bytes: ByteArray) {
        val s = rustSession ?: return
        scope.launch { runCatching { s.write(bytes) } }
    }

    fun sendText(text: String) {
        sendBytes(text.toByteArray(Charsets.UTF_8))
    }

    fun reconnect() {
        val old = rustSession
        rustSession = null
        scope.launch {
            runCatching {
                old?.disconnect()
                old?.close()
            }
            start()
        }
    }

    fun close() {
        resizeDebouncer.cancel()
        promptBroker.cancelAll()
        val s = rustSession
        rustSession = null
        scope.launch {
            runCatching {
                s?.disconnect()
                s?.close()
            }
        }.invokeOnCompletion {
            scope.cancel()
        }
        scope.launch(Dispatchers.Main.immediate) {
            runCatching { emulator.close() }
        }
    }
}
