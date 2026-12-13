package com.aerotab.mobile

import com.aerotab.mobile.session.ResizeDebouncer
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ResizeDebouncerTest {
    @Test
    fun coalescesRapidImeResizesAndAppliesLatest() = runTest {
        val applied = mutableListOf<Pair<Int, Int>>()
        val debouncer = ResizeDebouncer(this, delayMs = 150L) { cols, rows ->
            applied.add(cols to rows)
        }

        debouncer.submit(80, 24)
        advanceTimeBy(50)
        debouncer.submit(80, 14)
        advanceTimeBy(50)
        debouncer.submit(82, 12)
        advanceTimeBy(149)
        runCurrent()
        assertEquals(emptyList<Pair<Int, Int>>(), applied)

        advanceTimeBy(1)
        runCurrent()
        assertEquals(listOf(82 to 12), applied)

        // Duplicate identical dimensions do not trigger redundant resize
        debouncer.submit(82, 12)
        advanceTimeBy(200)
        runCurrent()
        assertEquals(listOf(82 to 12), applied)
    }
}
