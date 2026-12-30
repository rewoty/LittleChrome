package com.littlechrome.browser.engine

import android.app.Activity
import android.app.ActivityManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Shader
import android.net.Uri
import android.os.Build
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.drawable.IconCompat
import com.littlechrome.browser.MainActivity
import com.littlechrome.browser.R
import org.json.JSONArray
import java.io.File
import java.io.FileOutputStream

data class AppIconPreset(
    val id: String,
    val label: String,
    val bg1Hex: String,
    val bg2Hex: String,
    val accentHex: String,
    val isDefault: Boolean,
    val lightText: Boolean,
    val aliasClassName: String,
)

/**
 * Manages LittleChrome Android app icon switching with full parity to Windows presets
 * (`engine/src/bootstrap_core.rs::ICON_PRESETS`) plus custom user image support.
 *
 * - Built-in 6 presets switch the real Android launcher icon via `<activity-alias>`
 *   (`PackageManager.setComponentEnabledSetting(..., DONT_KILL_APP)`).
 * - Custom user images (`PNG/JPG/WEBP`) are normalized to `256x256` PNG in
 *   `filesDir/custom_browser_icon.png`, applied immediately to `HomeScreen`, Settings preview,
 *   and Recents (`ActivityManager.TaskDescription`), and can be pinned onto the Home Screen
 *   via `ShortcutManagerCompat.requestPinShortcut`.
 */
object AppIconManager {

    const val ICON_DEFAULT = "default"
    const val ICON_MINIMAL_DARK = "minimal-dark"
    const val ICON_MINIMAL_LIGHT = "minimal-light"
    const val ICON_COBALT = "cobalt"
    const val ICON_EMERALD = "emerald"
    const val ICON_CRIMSON = "crimson"
    const val ICON_CUSTOM = "custom"

    private const val NAMESPACE = "com.littlechrome.browser"
    private const val CUSTOM_ICON_FILE_NAME = "custom_browser_icon.png"
    private const val CUSTOM_ICON_SIZE_PX = 256

    private val ALIAS_BY_ID: Map<String, String> = mapOf(
        ICON_DEFAULT to "$NAMESPACE.MainActivityIconDefault",
        ICON_MINIMAL_DARK to "$NAMESPACE.MainActivityIconMinimalDark",
        ICON_MINIMAL_LIGHT to "$NAMESPACE.MainActivityIconMinimalLight",
        ICON_COBALT to "$NAMESPACE.MainActivityIconCobalt",
        ICON_EMERALD to "$NAMESPACE.MainActivityIconEmerald",
        ICON_CRIMSON to "$NAMESPACE.MainActivityIconCrimson",
    )

    private val FALLBACK_PRESETS: List<AppIconPreset> = listOf(
        AppIconPreset(
            id = ICON_DEFAULT,
            label = "По умолчанию",
            bg1Hex = "#202124",
            bg2Hex = "#3c4043",
            accentHex = "#8ab4f8",
            isDefault = true,
            lightText = false,
            aliasClassName = ALIAS_BY_ID.getValue(ICON_DEFAULT),
        ),
        AppIconPreset(
            id = ICON_MINIMAL_DARK,
            label = "Тёмный минимализм",
            bg1Hex = "#111318",
            bg2Hex = "#262b36",
            accentHex = "#e8eaed",
            isDefault = false,
            lightText = false,
            aliasClassName = ALIAS_BY_ID.getValue(ICON_MINIMAL_DARK),
        ),
        AppIconPreset(
            id = ICON_MINIMAL_LIGHT,
            label = "Светлый",
            bg1Hex = "#f1f3f4",
            bg2Hex = "#dadce0",
            accentHex = "#202124",
            isDefault = false,
            lightText = true,
            aliasClassName = ALIAS_BY_ID.getValue(ICON_MINIMAL_LIGHT),
        ),
        AppIconPreset(
            id = ICON_COBALT,
            label = "Кобальт",
            bg1Hex = "#1a73e8",
            bg2Hex = "#0d47a1",
            accentHex = "#ffffff",
            isDefault = false,
            lightText = false,
            aliasClassName = ALIAS_BY_ID.getValue(ICON_COBALT),
        ),
        AppIconPreset(
            id = ICON_EMERALD,
            label = "Изумруд",
            bg1Hex = "#137333",
            bg2Hex = "#0b4f24",
            accentHex = "#a8dab5",
            isDefault = false,
            lightText = false,
            aliasClassName = ALIAS_BY_ID.getValue(ICON_EMERALD),
        ),
        AppIconPreset(
            id = ICON_CRIMSON,
            label = "Рубин",
            bg1Hex = "#c5221f",
            bg2Hex = "#7a1210",
            accentHex = "#fad2cf",
            isDefault = false,
            lightText = false,
            aliasClassName = ALIAS_BY_ID.getValue(ICON_CRIMSON),
        ),
    )

    val PRESETS: List<AppIconPreset> by lazy { loadPresetsFromNativeOrFallback() }

    private fun loadPresetsFromNativeOrFallback(): List<AppIconPreset> {
        val raw = LittleChromeNative.listIconPresetsJson() ?: return FALLBACK_PRESETS
        return runCatching {
            val arr = JSONArray(raw)
            val parsed = buildList {
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    val id = obj.optString("id").trim().lowercase()
                    val alias = ALIAS_BY_ID[id] ?: continue
                    val label = obj.optString("label").trim().ifEmpty { continue }
                    val bg1 = obj.optString("bg1").trim().ifEmpty { continue }
                    val bg2 = obj.optString("bg2").trim().ifEmpty { continue }
                    val accent = obj.optString("accent").trim().ifEmpty { continue }
                    add(
                        AppIconPreset(
                            id = id,
                            label = label,
                            bg1Hex = bg1,
                            bg2Hex = bg2,
                            accentHex = accent,
                            isDefault = obj.optBoolean("is_default", id == ICON_DEFAULT),
                            lightText = obj.optBoolean("light_text", false),
                            aliasClassName = alias,
                        )
                    )
                }
            }
            if (parsed.size == FALLBACK_PRESETS.size) parsed else FALLBACK_PRESETS
        }.getOrElse { FALLBACK_PRESETS }
    }

    fun sanitizeIconId(raw: String?): String {
        val norm = raw?.trim()?.lowercase().orEmpty()
        if (norm == ICON_CUSTOM) return ICON_CUSTOM
        return PRESETS.firstOrNull { it.id == norm }?.id ?: ICON_DEFAULT
    }

    fun findPreset(iconId: String?): AppIconPreset? {
        val norm = iconId?.trim()?.lowercase().orEmpty()
        return PRESETS.firstOrNull { it.id == norm }
    }

    fun labelForIconId(iconId: String?): String = when (sanitizeIconId(iconId)) {
        ICON_CUSTOM -> "Свой значок"
        else -> findPreset(iconId)?.label ?: "По умолчанию"
    }

    /**
     * Pure alias activation plan (unit-testable without Android PackageManager):
     * maps every `<activity-alias>` class name to `true` (enabled) or `false` (disabled).
     * Guarantees exactly ONE alias is enabled at all times.
     */
    fun resolveAliasStatesForIcon(
        iconId: String?,
        currentlyEnabledAlias: String? = null,
    ): Map<String, Boolean> {
        val clean = sanitizeIconId(iconId)
        val targetAlias = if (clean == ICON_CUSTOM) {
            currentlyEnabledAlias?.takeIf { candidate ->
                PRESETS.any { it.aliasClassName == candidate }
            } ?: ALIAS_BY_ID.getValue(ICON_DEFAULT)
        } else {
            ALIAS_BY_ID[clean] ?: ALIAS_BY_ID.getValue(ICON_DEFAULT)
        }
        return PRESETS.associate { preset ->
            preset.aliasClassName to (preset.aliasClassName == targetAlias)
        }
    }

    fun customIconFile(context: Context): File =
        File(context.applicationContext.filesDir, CUSTOM_ICON_FILE_NAME)

    fun hasCustomIcon(context: Context): Boolean {
        val file = customIconFile(context)
        return file.isFile && file.length() > 0L
    }

    fun loadCustomIconBitmap(context: Context): Bitmap? {
        val file = customIconFile(context)
        if (!file.isFile || file.length() <= 0L) return null
        return runCatching { BitmapFactory.decodeFile(file.absolutePath) }.getOrNull()
    }

    fun deleteCustomIcon(context: Context): Boolean {
        val file = customIconFile(context)
        return !file.exists() || runCatching { file.delete() }.getOrDefault(false)
    }

    /**
     * Decodes a user-selected image URI (`PNG`/`JPG`/`WEBP`) safely with downsampling,
     * center-crops to a square `256x256` bitmap, and atomically writes `custom_browser_icon.png`.
     */
    fun saveCustomIcon(context: Context, uri: Uri): Boolean {
        val appCtx = context.applicationContext
        val resolver = appCtx.contentResolver
        return runCatching {
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            resolver.openInputStream(uri)?.use { stream ->
                BitmapFactory.decodeStream(stream, null, bounds)
            } ?: return false
            if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return false

            var sampleSize = 1
            val maxDim = maxOf(bounds.outWidth, bounds.outHeight)
            while (maxDim / (sampleSize * 2) >= CUSTOM_ICON_SIZE_PX * 2) {
                sampleSize *= 2
            }

            val decodeOpts = BitmapFactory.Options().apply {
                inSampleSize = sampleSize
                inPreferredConfig = Bitmap.Config.ARGB_8888
            }
            val decoded = resolver.openInputStream(uri)?.use { stream ->
                BitmapFactory.decodeStream(stream, null, decodeOpts)
            } ?: return false

            val squareSide = minOf(decoded.width, decoded.height)
            if (squareSide <= 0) {
                decoded.recycle()
                return false
            }
            val cropX = (decoded.width - squareSide) / 2
            val cropY = (decoded.height - squareSide) / 2
            val cropped = Bitmap.createBitmap(decoded, cropX, cropY, squareSide, squareSide)
            if (cropped !== decoded) decoded.recycle()

            val scaled = if (cropped.width == CUSTOM_ICON_SIZE_PX && cropped.height == CUSTOM_ICON_SIZE_PX) {
                cropped
            } else {
                Bitmap.createScaledBitmap(cropped, CUSTOM_ICON_SIZE_PX, CUSTOM_ICON_SIZE_PX, true).also {
                    if (it !== cropped) cropped.recycle()
                }
            }

            val dest = customIconFile(appCtx)
            val tmp = File(appCtx.filesDir, "$CUSTOM_ICON_FILE_NAME.tmp")
            try {
                FileOutputStream(tmp).use { out ->
                    if (!scaled.compress(Bitmap.CompressFormat.PNG, 100, out)) {
                        return false
                    }
                    out.flush()
                }
                if (dest.exists()) dest.delete()
                if (!tmp.renameTo(dest)) {
                    tmp.copyTo(dest, overwrite = true)
                    tmp.delete()
                }
            } finally {
                scaled.recycle()
                if (tmp.exists()) tmp.delete()
            }
            true
        }.getOrDefault(false)
    }

    /**
     * Switches the active Android launcher `<activity-alias>` without killing the app process.
     * Always enables the target alias FIRST before disabling the remaining 5 aliases, so the
     * launcher icon can never disappear transiently.
     */
    fun applyLauncherIcon(context: Context, iconId: String): Boolean {
        val appCtx = context.applicationContext
        val pm = appCtx.packageManager
        val pkg = appCtx.packageName
        val currentAlias = detectCurrentlyEnabledAlias(pm, pkg)
        val plan = resolveAliasStatesForIcon(iconId, currentAlias)

        return runCatching {
            // 1) Enable target alias FIRST
            for ((aliasClass, enabled) in plan) {
                if (!enabled) continue
                val cn = ComponentName(pkg, aliasClass)
                val current = pm.getComponentEnabledSetting(cn)
                val isAlreadyEnabled = current == PackageManager.COMPONENT_ENABLED_STATE_ENABLED ||
                    (current == PackageManager.COMPONENT_ENABLED_STATE_DEFAULT &&
                        aliasClass == ALIAS_BY_ID.getValue(ICON_DEFAULT))
                if (!isAlreadyEnabled) {
                    pm.setComponentEnabledSetting(
                        cn,
                        PackageManager.COMPONENT_ENABLED_STATE_ENABLED,
                        PackageManager.DONT_KILL_APP,
                    )
                }
            }

            // 2) Disable all other aliases
            for ((aliasClass, enabled) in plan) {
                if (enabled) continue
                val cn = ComponentName(pkg, aliasClass)
                val current = pm.getComponentEnabledSetting(cn)
                if (current != PackageManager.COMPONENT_ENABLED_STATE_DISABLED) {
                    pm.setComponentEnabledSetting(
                        cn,
                        PackageManager.COMPONENT_ENABLED_STATE_DISABLED,
                        PackageManager.DONT_KILL_APP,
                    )
                }
            }
            true
        }.getOrDefault(false)
    }

    private fun detectCurrentlyEnabledAlias(pm: PackageManager, pkg: String): String? {
        for (preset in PRESETS) {
            val cn = ComponentName(pkg, preset.aliasClassName)
            val state = runCatching { pm.getComponentEnabledSetting(cn) }.getOrNull() ?: continue
            if (state == PackageManager.COMPONENT_ENABLED_STATE_ENABLED) {
                return preset.aliasClassName
            }
        }
        return ALIAS_BY_ID.getValue(ICON_DEFAULT)
    }

    /**
     * Renders a Windows-matching circular gradient badge + C-arc (`-129.6°..+129.6°`) + center dot
     * into an Android `Bitmap` (for Recents `TaskDescription` and pinned shortcuts).
     */
    fun renderPresetBitmap(preset: AppIconPreset, sizePx: Int = 192): Bitmap {
        val dim = sizePx.coerceIn(48, 512)
        val bmp = Bitmap.createBitmap(dim, dim, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bmp)
        val sizeF = dim.toFloat()
        val pad = sizeF * 0.06f
        val radius = (sizeF - pad * 2f) * 0.5f
        val cx = sizeF * 0.5f
        val cy = sizeF * 0.5f

        val bg1 = runCatching { Color.parseColor(preset.bg1Hex) }.getOrDefault(0xFF202124.toInt())
        val bg2 = runCatching { Color.parseColor(preset.bg2Hex) }.getOrDefault(0xFF3C4043.toInt())
        val accent = runCatching { Color.parseColor(preset.accentHex) }.getOrDefault(0xFF8AB4F8.toInt())

        val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
            shader = LinearGradient(0f, 0f, sizeF, sizeF, bg1, bg2, Shader.TileMode.CLAMP)
        }
        canvas.drawCircle(cx, cy, radius, bgPaint)

        val arcRadius = radius * 0.68f
        val strokeWidth = maxOf(2f, sizeF * 0.065f)
        val arcPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            color = accent
            this.strokeWidth = strokeWidth
            strokeCap = Paint.Cap.ROUND
        }
        val arcRect = RectF(cx - arcRadius, cy - arcRadius, cx + arcRadius, cy + arcRadius)
        // Matches Windows bootstrap_core.rs: -0.72*PI (-129.6°) sweeping +259.2° clockwise to +129.6°
        canvas.drawArc(arcRect, -129.6f, 259.2f, false, arcPaint)

        val dotPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
            color = accent
        }
        canvas.drawCircle(cx, cy, radius * 0.28f, dotPaint)
        return bmp
    }

    fun loadDisplayBitmap(context: Context, iconId: String, sizePx: Int = 192): Bitmap? {
        return when (sanitizeIconId(iconId)) {
            ICON_CUSTOM -> loadCustomIconBitmap(context)
                ?: runCatching {
                    BitmapFactory.decodeResource(context.resources, R.mipmap.ic_launcher)
                }.getOrNull()
            ICON_DEFAULT -> runCatching {
                BitmapFactory.decodeResource(context.resources, R.mipmap.ic_launcher)
            }.getOrNull() ?: renderPresetBitmap(PRESETS.first(), sizePx)
            else -> {
                val preset = findPreset(iconId) ?: PRESETS.first()
                renderPresetBitmap(preset, sizePx)
            }
        }
    }

    /**
     * Updates the Recents / app switcher icon (`ActivityManager.TaskDescription`) immediately.
     */
    @Suppress("DEPRECATION")
    fun applyTaskDescription(activity: Activity, iconId: String) {
        val label = activity.getString(R.string.app_name)
        val clean = sanitizeIconId(iconId)
        runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                val resId = when (clean) {
                    ICON_DEFAULT -> R.mipmap.ic_launcher
                    ICON_MINIMAL_DARK -> R.mipmap.ic_launcher_minimal_dark
                    ICON_MINIMAL_LIGHT -> R.mipmap.ic_launcher_minimal_light
                    ICON_COBALT -> R.mipmap.ic_launcher_cobalt
                    ICON_EMERALD -> R.mipmap.ic_launcher_emerald
                    ICON_CRIMSON -> R.mipmap.ic_launcher_crimson
                    else -> null
                }
                if (resId != null) {
                    val td = ActivityManager.TaskDescription.Builder()
                        .setLabel(label)
                        .setIcon(resId)
                        .build()
                    activity.setTaskDescription(td)
                } else {
                    val bmp = loadDisplayBitmap(activity, clean, 192)
                    if (bmp != null) {
                        activity.setTaskDescription(ActivityManager.TaskDescription(label, bmp))
                    }
                }
            } else {
                val bmp = loadDisplayBitmap(activity, clean, 192)
                if (bmp != null) {
                    activity.setTaskDescription(ActivityManager.TaskDescription(label, bmp))
                }
            }
        }
    }

    fun canPinShortcut(context: Context): Boolean =
        runCatching { ShortcutManagerCompat.isRequestPinShortcutSupported(context) }.getOrDefault(false)

    /**
     * Pins a Home Screen launcher shortcut bearing the user's custom (or selected preset) image.
     */
    fun requestPinCustomShortcut(context: Context, iconId: String): Boolean {
        val appCtx = context.applicationContext
        if (!canPinShortcut(appCtx)) return false
        val bmp = loadDisplayBitmap(appCtx, iconId, 192) ?: return false
        val launchIntent = Intent(appCtx, MainActivity::class.java).apply {
            action = Intent.ACTION_MAIN
            addCategory(Intent.CATEGORY_LAUNCHER)
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val shortcutId = "lc_icon_${sanitizeIconId(iconId)}_${System.currentTimeMillis() / 1000}"
        val info = ShortcutInfoCompat.Builder(appCtx, shortcutId)
            .setShortLabel(appCtx.getString(R.string.app_name))
            .setLongLabel(appCtx.getString(R.string.app_name))
            .setIcon(IconCompat.createWithBitmap(bmp))
            .setIntent(launchIntent)
            .build()
        return runCatching {
            ShortcutManagerCompat.requestPinShortcut(appCtx, info, null)
        }.getOrDefault(false)
    }

    fun resetToDefault(context: Context): Boolean {
        deleteCustomIcon(context)
        return applyLauncherIcon(context, ICON_DEFAULT)
    }
}
