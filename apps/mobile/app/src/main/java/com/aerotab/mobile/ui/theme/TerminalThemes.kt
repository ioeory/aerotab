package com.aerotab.mobile.ui.theme

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb

data class TerminalColorTheme(
    val id: String,
    val label: String,
    val background: Color,
    val foreground: Color,
    val accent: Color,
    val keyCap: Color,
    val ansi: List<Color>,
) {
    val ansiArgb: IntArray get() = ansi.map { it.toArgb() }.toIntArray()
}

object TerminalThemes {
    val AeroSlate = TerminalColorTheme(
        id = "aero_slate",
        label = "AeroTab Slate",
        background = Color(0xFF0F172A),
        foreground = Color(0xFFF8FAFC),
        accent = Color(0xFF22C55E),
        keyCap = Color(0xFF1E293B),
        ansi = listOf(
            Color(0xFF1E293B), Color(0xFFEF4444), Color(0xFF22C55E), Color(0xFFF59E0B),
            Color(0xFF3B82F6), Color(0xFFA855F7), Color(0xFF06B6D4), Color(0xFFCBD5E1),
            Color(0xFF475569), Color(0xFFF87171), Color(0xFF4ADE80), Color(0xFFFBBF24),
            Color(0xFF60A5FA), Color(0xFFC084FC), Color(0xFF22D3EE), Color(0xFFF8FAFC),
        ),
    )

    val DaylightPaper = TerminalColorTheme(
        id = "daylight",
        label = "Daylight Crisp",
        background = Color(0xFFF8FAFC),
        foreground = Color(0xFF0F172A),
        accent = Color(0xFF15803D),
        keyCap = Color(0xFFE2E8F0),
        ansi = listOf(
            Color(0xFF0F172A), Color(0xFFDC2626), Color(0xFF15803D), Color(0xFFB45309),
            Color(0xFF1D4ED8), Color(0xFF7E22CE), Color(0xFF0E7490), Color(0xFF475569),
            Color(0xFF334155), Color(0xFFEF4444), Color(0xFF16A34A), Color(0xFFD97706),
            Color(0xFF2563EB), Color(0xFF9333EA), Color(0xFF0891B2), Color(0xFF64748B),
        ),
    )

    val all = listOf(AeroSlate, DaylightPaper)

    fun byId(id: String?): TerminalColorTheme = all.firstOrNull { it.id == id } ?: AeroSlate
}
