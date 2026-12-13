package com.littlechrome.browser.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.ColorScheme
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

private val LittleChromeAmoledScheme = darkColorScheme(
    primary = Color(0xFFA8C7FA),
    onPrimary = Color(0xFF062E6F),
    secondary = Color(0xFF81C995),
    onSecondary = Color(0xFF0A3818),
    background = Color(0xFF000000),
    onBackground = Color(0xFFF1F3F4),
    surface = Color(0xFF0C0D0F),
    onSurface = Color(0xFFF1F3F4),
    surfaceVariant = Color(0xFF18191C),
    onSurfaceVariant = Color(0xFF9AA0A6),
    outline = Color(0xFF2A2C30),
)

private val LittleChromeMidnightScheme = darkColorScheme(
    primary = Color(0xFF7DD3FC),
    onPrimary = Color(0xFF082F49),
    secondary = Color(0xFF6EE7B7),
    onSecondary = Color(0xFF064E3B),
    background = Color(0xFF0F172A),
    onBackground = Color(0xFFE2E8F0),
    surface = Color(0xFF1E293B),
    onSurface = Color(0xFFE2E8F0),
    surfaceVariant = Color(0xFF27354A),
    onSurfaceVariant = Color(0xFF94A3B8),
    outline = Color(0xFF334155),
)

private val LittleChromeEmeraldScheme = darkColorScheme(
    primary = Color(0xFF6EE7B7),
    onPrimary = Color(0xFF052E16),
    secondary = Color(0xFFA7F3D0),
    onSecondary = Color(0xFF064E3B),
    background = Color(0xFF0D1F1A),
    onBackground = Color(0xFFE6F4EF),
    surface = Color(0xFF142C25),
    onSurface = Color(0xFFE6F4EF),
    surfaceVariant = Color(0xFF1D3B32),
    onSurfaceVariant = Color(0xFF93B8AC),
    outline = Color(0xFF2B4F44),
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
fun resolveThemeIsLight(themeMode: String): Boolean = when (themeMode) {
    BrowserSettingsState.THEME_LIGHT -> true
    BrowserSettingsState.THEME_SYSTEM -> !isSystemInDarkTheme()
    else -> false
}

@Composable
fun LittleChromeTheme(
    themeMode: String,
    content: @Composable () -> Unit,
) {
    val isSysDark = isSystemInDarkTheme()
    val scheme: ColorScheme = when (themeMode) {
        BrowserSettingsState.THEME_LIGHT -> LittleChromeLightScheme
        BrowserSettingsState.THEME_AMOLED -> LittleChromeAmoledScheme
        BrowserSettingsState.THEME_MIDNIGHT -> LittleChromeMidnightScheme
        BrowserSettingsState.THEME_EMERALD -> LittleChromeEmeraldScheme
        BrowserSettingsState.THEME_SYSTEM -> if (isSysDark) LittleChromeDarkScheme else LittleChromeLightScheme
        else -> LittleChromeDarkScheme
    }
    MaterialTheme(
        colorScheme = scheme,
        content = content,
    )
}
