package com.aerotab.mobile.ui.terminal

import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.ContentPaste
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.aerotab.mobile.ui.theme.MonoFontFamily
import com.aerotab.mobile.ui.theme.TerminalColorTheme
import org.connectbot.terminal.ModifierManager
import org.connectbot.terminal.TerminalEmulator
import org.connectbot.terminal.VTermKey

class StickyModifiers : ModifierManager {
    var ctrl by mutableStateOf(false)
    var alt by mutableStateOf(false)

    override fun isCtrlActive() = ctrl
    override fun isAltActive() = alt
    override fun isShiftActive() = false
    override fun clearTransients() {
        ctrl = false
        alt = false
    }

    val mask: Int
        get() = (if (alt) MOD_ALT else 0) or (if (ctrl) MOD_CTRL else 0)

    private companion object {
        const val MOD_ALT = 2
        const val MOD_CTRL = 4
    }
}

private sealed interface AccKey {
    val label: String

    data object Ctrl : AccKey { override val label = "Ctrl" }
    data object Alt : AccKey { override val label = "Alt" }
    data class Special(override val label: String, val vtermKey: Int) : AccKey
    data class CharKey(override val label: String, val ch: Char) : AccKey
}

private val accessoryKeys = listOf(
    AccKey.Special("Esc", VTermKey.ESCAPE),
    AccKey.Special("Tab", VTermKey.TAB),
    AccKey.Ctrl,
    AccKey.Alt,
    AccKey.Special("←", VTermKey.LEFT),
    AccKey.Special("↓", VTermKey.DOWN),
    AccKey.Special("↑", VTermKey.UP),
    AccKey.Special("→", VTermKey.RIGHT),
    AccKey.Special("Home", VTermKey.HOME),
    AccKey.Special("End", VTermKey.END),
    AccKey.Special("PgUp", VTermKey.PAGEUP),
    AccKey.Special("PgDn", VTermKey.PAGEDOWN),
    AccKey.CharKey("|", '|'),
    AccKey.CharKey("/", '/'),
    AccKey.CharKey("~", '~'),
    AccKey.CharKey("-", '-'),
)

@Composable
fun AccessoryKeyBar(
    emulator: TerminalEmulator,
    modifiers: StickyModifiers,
    theme: TerminalColorTheme,
    onPaste: () -> Unit,
    onOpenSnippets: () -> Unit,
) {
    val haptics = LocalHapticFeedback.current
    Surface(color = theme.background, tonalElevation = 2.dp) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 8.dp, vertical = 6.dp),
        ) {
            Surface(
                onClick = {
                    haptics.performHapticFeedback(HapticFeedbackType.KeyboardTap)
                    onPaste()
                },
                color = theme.keyCap,
                contentColor = theme.foreground,
                shape = RoundedCornerShape(8.dp),
                modifier = Modifier.height(36.dp),
            ) {
                Box(contentAlignment = Alignment.Center, modifier = Modifier.padding(horizontal = 10.dp)) {
                    Icon(Icons.Default.ContentPaste, contentDescription = "Paste")
                }
            }
            Surface(
                onClick = {
                    haptics.performHapticFeedback(HapticFeedbackType.KeyboardTap)
                    onOpenSnippets()
                },
                color = theme.keyCap,
                contentColor = theme.foreground,
                shape = RoundedCornerShape(8.dp),
                modifier = Modifier.height(36.dp),
            ) {
                Box(contentAlignment = Alignment.Center, modifier = Modifier.padding(horizontal = 10.dp)) {
                    Icon(Icons.Default.Code, contentDescription = "Snippets")
                }
            }
            accessoryKeys.forEach { key ->
                val armed = when (key) {
                    AccKey.Ctrl -> modifiers.ctrl
                    AccKey.Alt -> modifiers.alt
                    else -> false
                }
                val bg by animateColorAsState(if (armed) theme.accent else theme.keyCap, label = "keycap")
                val fg = if (armed) theme.background else theme.foreground
                Surface(
                    onClick = {
                        haptics.performHapticFeedback(HapticFeedbackType.KeyboardTap)
                        when (key) {
                            AccKey.Ctrl -> modifiers.ctrl = !modifiers.ctrl
                            AccKey.Alt -> modifiers.alt = !modifiers.alt
                            is AccKey.Special -> {
                                emulator.dispatchKey(modifiers.mask, key.vtermKey)
                                modifiers.clearTransients()
                            }
                            is AccKey.CharKey -> {
                                emulator.dispatchCharacter(modifiers.mask, key.ch.code)
                                modifiers.clearTransients()
                            }
                        }
                    },
                    color = bg,
                    contentColor = fg,
                    shape = RoundedCornerShape(8.dp),
                    modifier = Modifier.height(36.dp).defaultMinSize(minWidth = 38.dp),
                ) {
                    Box(contentAlignment = Alignment.Center, modifier = Modifier.padding(horizontal = 10.dp)) {
                        Text(key.label, fontFamily = MonoFontFamily, fontSize = 13.sp)
                    }
                }
            }
        }
    }
}
