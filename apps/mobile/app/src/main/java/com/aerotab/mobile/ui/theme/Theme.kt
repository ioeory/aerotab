package com.aerotab.mobile.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

private val DarkColors = darkColorScheme(
    primary = AeroAccentGreen,
    onPrimary = Color(0xFF052E16),
    primaryContainer = Color(0xFF14532D),
    onPrimaryContainer = Color(0xFFDCFCE7),
    secondary = AeroAccentCyan,
    onSecondary = Color(0xFF082F49),
    background = AeroDarkBg,
    onBackground = AeroDarkText,
    surface = AeroDarkBg,
    onSurface = AeroDarkText,
    surfaceContainer = AeroDarkSurface,
    surfaceContainerLow = Color(0xFF162033),
    surfaceContainerHigh = AeroDarkSurfaceElevated,
    surfaceVariant = AeroDarkSurfaceElevated,
    onSurfaceVariant = AeroDarkMuted,
    outline = AeroDarkBorder,
    error = AeroRed,
    onError = Color.White,
)

private val LightColors = lightColorScheme(
    primary = AeroLightPrimary,
    onPrimary = Color.White,
    primaryContainer = Color(0xFFDCFCE7),
    onPrimaryContainer = Color(0xFF052E16),
    secondary = Color(0xFF0369A1),
    onSecondary = Color.White,
    background = AeroLightBg,
    onBackground = AeroLightText,
    surface = AeroLightBg,
    onSurface = AeroLightText,
    surfaceContainer = AeroLightSurface,
    surfaceContainerLow = Color(0xFFF1F5F9),
    surfaceContainerHigh = AeroLightSurfaceVariant,
    surfaceVariant = AeroLightSurfaceVariant,
    onSurfaceVariant = AeroLightMuted,
    outline = AeroLightBorder,
    error = Color(0xFFDC2626),
    onError = Color.White,
)

@Composable
fun AeroTabTheme(
    darkTheme: Boolean? = null,
    content: @Composable () -> Unit,
) {
    val useDark = darkTheme ?: isSystemInDarkTheme()
    MaterialTheme(
        colorScheme = if (useDark) DarkColors else LightColors,
        typography = AeroTypography,
        content = content,
    )
}
