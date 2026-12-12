package com.aerotab.mobile.session

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * Debounces rapid IME/orientation terminal dimension updates so SSH PTY `window_change`
 * is only sent after layout settles (default 150 ms), suppressing redundant intermediate sizes.
 */
class ResizeDebouncer(
    private val scope: CoroutineScope,
    private val delayMs: Long = 150L,
    private val onApply: suspend (cols: Int, rows: Int) -> Unit,
) {
    private var pendingJob: Job? = null
    private var lastApplied: Pair<Int, Int>? = null

    fun submit(cols: Int, rows: Int) {
        if (cols <= 0 || rows <= 0) return
        val next = cols to rows
        if (lastApplied == next && pendingJob == null) return
        pendingJob?.cancel()
        pendingJob = scope.launch {
            delay(delayMs)
            pendingJob = null
            if (lastApplied != next) {
                lastApplied = next
                onApply(cols, rows)
            }
        }
    }

    fun cancel() {
        pendingJob?.cancel()
        pendingJob = null
    }
}
