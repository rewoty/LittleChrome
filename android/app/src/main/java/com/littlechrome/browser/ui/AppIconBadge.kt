package com.littlechrome.browser.ui

import android.graphics.BitmapFactory
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.littlechrome.browser.R
import com.littlechrome.browser.engine.AppIconManager
import com.littlechrome.browser.engine.AppIconPreset

/**
 * Renders a Windows-matching preset badge (`bg1 -> bg2` linear gradient circle +
 * C-arc `-129.6°..+129.6°` + center dot in `accent`).
 */
@Composable
fun PresetIconBadge(
    preset: AppIconPreset,
    size: Dp,
    modifier: Modifier = Modifier,
) {
    val bg1 = remember(preset.bg1Hex) { parseIconHex(preset.bg1Hex, Color(0xFF202124)) }
    val bg2 = remember(preset.bg2Hex) { parseIconHex(preset.bg2Hex, Color(0xFF3C4043)) }
    val accent = remember(preset.accentHex) { parseIconHex(preset.accentHex, Color(0xFF8AB4F8)) }

    if (preset.isDefault) {
        Box(
            modifier = modifier
                .size(size)
                .clip(CircleShape)
                .background(Brush.linearGradient(listOf(bg1, bg2))),
            contentAlignment = Alignment.Center,
        ) {
            Image(
                painter = painterResource(id = R.drawable.ic_littlechrome_logo),
                contentDescription = preset.label,
                modifier = Modifier.size(size * 0.68f),
                colorFilter = ColorFilter.tint(Color.White),
            )
        }
        return
    }

    Canvas(modifier = modifier.size(size)) {
        val dim = minOf(this.size.width, this.size.height)
        val radius = dim * 0.48f
        val center = Offset(this.size.width * 0.5f, this.size.height * 0.5f)
        drawCircle(
            brush = Brush.linearGradient(
                colors = listOf(bg1, bg2),
                start = Offset.Zero,
                end = Offset(this.size.width, this.size.height),
            ),
            radius = radius,
            center = center,
        )
        val arcR = radius * 0.68f
        val strokePx = maxOf(2f, dim * 0.068f)
        drawArc(
            color = accent,
            startAngle = -129.6f,
            sweepAngle = 259.2f,
            useCenter = false,
            topLeft = Offset(center.x - arcR, center.y - arcR),
            size = Size(arcR * 2f, arcR * 2f),
            style = Stroke(width = strokePx, cap = StrokeCap.Round),
        )
        drawCircle(
            color = accent,
            radius = radius * 0.28f,
            center = center,
        )
    }
}

/**
 * Displays the currently active LittleChrome icon (`default`, one of the 5 themed presets,
 * or user's custom uploaded image) for HomeScreen or Settings preview.
 */
@Composable
fun ActiveBrowserIcon(
    appIconId: String,
    customIconUpdatedAt: Long,
    size: Dp,
    useMinimalHomeDefault: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val colors = MaterialTheme.colorScheme
    val cleanId = AppIconManager.sanitizeIconId(appIconId)

    if (cleanId == AppIconManager.ICON_CUSTOM) {
        val customImage = remember(cleanId, customIconUpdatedAt) {
            val file = AppIconManager.customIconFile(context)
            if (file.isFile && file.length() > 0L) {
                runCatching { BitmapFactory.decodeFile(file.absolutePath)?.asImageBitmap() }.getOrNull()
            } else {
                null
            }
        }
        if (customImage != null) {
            Image(
                bitmap = customImage,
                contentDescription = "LittleChrome",
                contentScale = ContentScale.Crop,
                modifier = modifier
                    .size(size)
                    .clip(CircleShape),
            )
            return
        }
    }

    if (useMinimalHomeDefault && (cleanId == AppIconManager.ICON_DEFAULT || cleanId == AppIconManager.ICON_CUSTOM)) {
        Image(
            painter = painterResource(id = R.drawable.ic_littlechrome_logo),
            contentDescription = "LittleChrome",
            modifier = modifier.size(size),
            colorFilter = ColorFilter.tint(colors.onBackground),
        )
        return
    }

    val preset = AppIconManager.findPreset(cleanId) ?: AppIconManager.PRESETS.first()
    PresetIconBadge(preset = preset, size = size, modifier = modifier)
}

private fun parseIconHex(hex: String, fallback: Color): Color = runCatching {
    Color(android.graphics.Color.parseColor(hex))
}.getOrDefault(fallback)
