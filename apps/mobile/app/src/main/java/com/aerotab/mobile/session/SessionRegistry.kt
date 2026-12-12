package com.aerotab.mobile.session

import android.content.Context
import android.content.Intent
import androidx.core.content.ContextCompat
import com.aerotab.mobile.ui.theme.TerminalColorTheme
import com.aerotab.mobile.ui.theme.TerminalThemes
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import uniffi.aerotab_mobile_ffi.MobileCore
import uniffi.aerotab_mobile_ffi.ProfileSummary

/**
 * Tracks all open SSH terminal tabs and coordinates foreground keep-alive service.
 */
class SessionRegistry(
    private val context: Context,
    private val core: MobileCore,
) {
    val promptBroker = PromptBroker()

    private val _sessions = MutableStateFlow<List<TerminalSession>>(emptyList())
    val sessions: StateFlow<List<TerminalSession>> = _sessions.asStateFlow()

    private val _activeSessionId = MutableStateFlow<String?>(null)
    val activeSessionId: StateFlow<String?> = _activeSessionId.asStateFlow()

    private val _activeForwardsCount = MutableStateFlow(0)
    val activeForwardsCount: StateFlow<Int> = _activeForwardsCount.asStateFlow()

    @Volatile
    private var currentTheme: TerminalColorTheme = TerminalThemes.AeroSlate

    fun openSession(profile: ProfileSummary): TerminalSession {
        val session = TerminalSession(
            profile = profile,
            core = core,
            promptBroker = promptBroker,
            initialTheme = currentTheme,
            onLifecycleChange = { syncForegroundService() },
        )
        _sessions.value = _sessions.value + session
        _activeSessionId.value = session.id
        session.start()
        syncForegroundService()
        return session
    }

    fun selectSession(sessionId: String) {
        if (_sessions.value.any { it.id == sessionId }) {
            _activeSessionId.value = sessionId
        }
    }

    fun closeSession(sessionId: String) {
        val existing = _sessions.value.firstOrNull { it.id == sessionId } ?: return
        existing.close()
        val remaining = _sessions.value.filterNot { it.id == sessionId }
        _sessions.value = remaining
        if (_activeSessionId.value == sessionId) {
            _activeSessionId.value = remaining.lastOrNull()?.id
        }
        syncForegroundService()
    }

    fun closeAll() {
        _sessions.value.forEach { it.close() }
        _sessions.value = emptyList()
        _activeSessionId.value = null
        syncForegroundService()
    }

    fun applyThemeToAll(theme: TerminalColorTheme) {
        currentTheme = theme
        _sessions.value.forEach { it.applyTheme(theme) }
    }

    fun updateForwardsCount(count: Int) {
        _activeForwardsCount.value = count
        syncForegroundService()
    }

    fun syncForegroundService() {
        val liveShells = _sessions.value.count {
            it.state.value is SessionState.Connected || it.state.value is SessionState.Connecting
        }
        val tunnels = _activeForwardsCount.value
        val total = liveShells + tunnels
        val intent = Intent(context, SessionService::class.java)
        if (total > 0) {
            intent.putExtra(SessionService.EXTRA_COUNT, liveShells)
            intent.putExtra(SessionService.EXTRA_TUNNELS, tunnels)
            ContextCompat.startForegroundService(context, intent)
        } else {
            context.stopService(intent)
        }
    }
}
