package com.littlechrome.browser.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import com.littlechrome.browser.engine.BrowserSettingsState

object ChromeColors {
    val DarkBg = Color(0xFF202124)
    val DarkSurface = Color(0xFF292A2D)
    val DarkSurfaceVariant = Color(0xFF303134)
    val DarkOnBg = Color(0xFFE8EAED)
    val DarkMuted = Color(0xFF9AA0A6)
    val DarkAccent = Color(0xFF8AB4F8)
    val DarkGreen = Color(0xFF81C995)

    val LightBg = Color(0xFFFFFFFF)
    val LightSurface = Color(0xFFF1F3F4)
    val LightSurfaceVariant = Color(0xFFE8EAED)
    val LightOnBg = Color(0xFF202124)
    val LightMuted = Color(0xFF5F6368)
    val LightAccent = Color(0xFF1A73E8)
    val LightGreen = Color(0xFF188038)
}

private val LittleChromeDarkScheme = darkColorScheme(
    primary = ChromeColors.DarkAccent,
    onPrimary = Color(0xFF062E6F),
    secondary = ChromeColors.DarkGreen,
    onSecondary = Color(0xFF0A3818),
    background = ChromeColors.DarkBg,
    onBackground = ChromeColors.DarkOnBg,
    surface = ChromeColors.DarkSurface,
    onSurface = ChromeColors.DarkOnBg,
    surfaceVariant = ChromeColors.DarkSurfaceVariant,
    onSurfaceVariant = ChromeColors.DarkMuted,
    outline = Color(0xFF3C4043),
)

private val LittleChromeLightScheme = lightColorScheme(
    primary = ChromeColors.LightAccent,
    onPrimary = Color.White,
    secondary = ChromeColors.LightGreen,
    onSecondary = Color.White,
    background = ChromeColors.LightBg,
    onBackground = ChromeColors.LightOnBg,
    surface = ChromeColors.LightSurface,
    onSurface = ChromeColors.LightOnBg,
    surfaceVariant = ChromeColors.LightSurfaceVariant,
    onSurfaceVariant = ChromeColors.LightMuted,
    outline = Color(0xFFDADCE0),
)

fun parseHexColor(hex: String, fallback: Color): Color {
    return try {
        val clean = hex.trim().removePrefix("#")
        val value = when (clean.length) {
            6 -> (0xFF000000 or clean.toLong(16))
            8 -> clean.toLong(16)
            else -> return fallback
        }
        Color(value)
    } catch (_: Exception) {
        fallback
    }
}

fun isColorLight(color: Color): Boolean {
    val luma = 0.299f * color.red + 0.587f * color.green + 0.114f * color.blue
    return luma > 0.62f
}

@Composable
fun LittleChromeTheme(
    themeMode: String,
    content: @Composable () -> Unit,
) {
    val useDark = when (themeMode) {
        BrowserSettingsState.THEME_LIGHT -> false
        BrowserSettingsState.THEME_DARK -> true
        else -> isSystemInDarkTheme()
    }
    MaterialTheme(
        colorScheme = if (useDark) LittleChromeDarkScheme else LittleChromeLightScheme,
        content = content,
    )
}
