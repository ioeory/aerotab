package com.aerotab.mobile.session

/**
 * Pure Kotlin ANSI/VT key encoder and sticky modifier state, verified by JVM unit tests
 * independent of Android runtime / libvterm.
 */
enum class SpecialTerminalKey {
    ESCAPE,
    TAB,
    UP,
    DOWN,
    LEFT,
    RIGHT,
    HOME,
    END,
    PAGE_UP,
    PAGE_DOWN,
}

data class ModifierSnapshot(
    val ctrl: Boolean = false,
    val alt: Boolean = false,
    val shift: Boolean = false,
) {
    val vtermMask: Int
        get() = (if (shift) 1 else 0) or (if (alt) 2 else 0) or (if (ctrl) 4 else 0)
}

object AnsiKeyEncoder {
    fun encodeChar(ch: Char, modifiers: ModifierSnapshot): ByteArray {
        var bytes: ByteArray = when {
            modifiers.ctrl -> {
                val c = ch.uppercaseChar()
                val ctrlByte = when (c) {
                    in 'A'..'Z' -> (c.code - 'A'.code + 1).toByte()
                    '@' -> 0x00.toByte()
                    '[' -> 0x1B.toByte()
                    '\\' -> 0x1C.toByte()
                    ']' -> 0x1D.toByte()
                    '^' -> 0x1E.toByte()
                    '_' -> 0x1F.toByte()
                    else -> null
                }
                if (ctrlByte != null) byteArrayOf(ctrlByte) else ch.toString().toByteArray(Charsets.UTF_8)
            }
            else -> ch.toString().toByteArray(Charsets.UTF_8)
        }
        if (modifiers.alt) {
            bytes = byteArrayOf(0x1B) + bytes
        }
        return bytes
    }

    fun encodeSpecial(key: SpecialTerminalKey, modifiers: ModifierSnapshot): ByteArray {
        val base = when (key) {
            SpecialTerminalKey.ESCAPE -> return byteArrayOf(0x1B)
            SpecialTerminalKey.TAB -> return if (modifiers.shift) {
                byteArrayOf(0x1B, '['.code.toByte(), 'Z'.code.toByte())
            } else if (modifiers.alt) {
                byteArrayOf(0x1B, 0x09)
            } else {
                byteArrayOf(0x09)
            }
            SpecialTerminalKey.UP -> "\u001B[A"
            SpecialTerminalKey.DOWN -> "\u001B[B"
            SpecialTerminalKey.RIGHT -> "\u001B[C"
            SpecialTerminalKey.LEFT -> "\u001B[D"
            SpecialTerminalKey.HOME -> "\u001B[H"
            SpecialTerminalKey.END -> "\u001B[F"
            SpecialTerminalKey.PAGE_UP -> "\u001B[5~"
            SpecialTerminalKey.PAGE_DOWN -> "\u001B[6~"
        }
        val raw = base.toByteArray(Charsets.US_ASCII)
        return if (modifiers.alt) byteArrayOf(0x1B) + raw else raw
    }
}
