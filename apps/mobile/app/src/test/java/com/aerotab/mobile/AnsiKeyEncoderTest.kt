package com.aerotab.mobile

import com.aerotab.mobile.session.AnsiKeyEncoder
import com.aerotab.mobile.session.ModifierSnapshot
import com.aerotab.mobile.session.SpecialTerminalKey
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test

class AnsiKeyEncoderTest {
    @Test
    fun ctrlLettersProduceControlCodes() {
        assertArrayEquals(byteArrayOf(0x03), AnsiKeyEncoder.encodeChar('c', ModifierSnapshot(ctrl = true)))
        assertArrayEquals(byteArrayOf(0x04), AnsiKeyEncoder.encodeChar('d', ModifierSnapshot(ctrl = true)))
        assertArrayEquals(byteArrayOf(0x1A), AnsiKeyEncoder.encodeChar('z', ModifierSnapshot(ctrl = true)))
    }

    @Test
    fun altPrefixesEscape() {
        assertArrayEquals(
            byteArrayOf(0x1B, 'x'.code.toByte()),
            AnsiKeyEncoder.encodeChar('x', ModifierSnapshot(alt = true)),
        )
    }

    @Test
    fun specialKeysEncodeVtSequences() {
        assertArrayEquals(byteArrayOf(0x1B), AnsiKeyEncoder.encodeSpecial(SpecialTerminalKey.ESCAPE, ModifierSnapshot()))
        assertArrayEquals(byteArrayOf(0x09), AnsiKeyEncoder.encodeSpecial(SpecialTerminalKey.TAB, ModifierSnapshot()))
        assertArrayEquals(
            "\u001B[Z".toByteArray(Charsets.US_ASCII),
            AnsiKeyEncoder.encodeSpecial(SpecialTerminalKey.TAB, ModifierSnapshot(shift = true)),
        )
        assertArrayEquals(
            "\u001B[A".toByteArray(Charsets.US_ASCII),
            AnsiKeyEncoder.encodeSpecial(SpecialTerminalKey.UP, ModifierSnapshot()),
        )
        assertArrayEquals(
            "\u001B[5~".toByteArray(Charsets.US_ASCII),
            AnsiKeyEncoder.encodeSpecial(SpecialTerminalKey.PAGE_UP, ModifierSnapshot()),
        )
    }

    @Test
    fun modifierVtermBitmaskMatchesLibvterm() {
        assertEquals(0, ModifierSnapshot().vtermMask)
        assertEquals(1, ModifierSnapshot(shift = true).vtermMask)
        assertEquals(2, ModifierSnapshot(alt = true).vtermMask)
        assertEquals(4, ModifierSnapshot(ctrl = true).vtermMask)
        assertEquals(6, ModifierSnapshot(ctrl = true, alt = true).vtermMask)
    }
}
