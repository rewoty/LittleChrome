package com.littlechrome.browser

import com.littlechrome.browser.engine.AppIconManager
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AppIconManagerTest {

    @Test
    fun presetsMatchWindowsBootstrapCoreParity() {
        val presets = AppIconManager.PRESETS
        assertEquals(6, presets.size)

        val expected = listOf(
            Triple("default", "По умолчанию", "#8ab4f8"),
            Triple("minimal-dark", "Тёмный минимализм", "#e8eaed"),
            Triple("minimal-light", "Светлый", "#202124"),
            Triple("cobalt", "Кобальт", "#ffffff"),
            Triple("emerald", "Изумруд", "#a8dab5"),
            Triple("crimson", "Рубин", "#fad2cf"),
        )
        assertEquals(
            expected,
            presets.map { Triple(it.id, it.label, it.accentHex.lowercase()) },
        )

        // All alias class names must be unique and belong to the app namespace
        val aliases = presets.map { it.aliasClassName }
        assertEquals(6, aliases.toSet().size)
        assertTrue(aliases.all { it.startsWith("com.littlechrome.browser.MainActivityIcon") })

        // Exactly one preset is default and only minimal-light has lightText = true
        assertEquals(1, presets.count { it.isDefault })
        assertTrue(presets.first { it.id == "default" }.isDefault)
        assertEquals(listOf("minimal-light"), presets.filter { it.lightText }.map { it.id })
    }

    @Test
    fun sanitizeIconIdHandlesValidCustomAndInvalidInputs() {
        assertEquals("default", AppIconManager.sanitizeIconId(null))
        assertEquals("default", AppIconManager.sanitizeIconId(""))
        assertEquals("default", AppIconManager.sanitizeIconId("   "))
        assertEquals("default", AppIconManager.sanitizeIconId("unknown-icon"))
        assertEquals("minimal-dark", AppIconManager.sanitizeIconId("  MINIMAL-DARK "))
        assertEquals("emerald", AppIconManager.sanitizeIconId("emerald"))
        assertEquals("crimson", AppIconManager.sanitizeIconId("CRIMSON"))
        assertEquals("custom", AppIconManager.sanitizeIconId("custom"))
        assertEquals("custom", AppIconManager.sanitizeIconId(" CUSTOM "))
    }

    @Test
    fun findPresetAndLabelsResolveCleanly() {
        assertNotNull(AppIconManager.findPreset("cobalt"))
        assertNull(AppIconManager.findPreset("custom"))
        assertNull(AppIconManager.findPreset("does-not-exist"))

        assertEquals("По умолчанию", AppIconManager.labelForIconId("default"))
        assertEquals("Кобальт", AppIconManager.labelForIconId("cobalt"))
        assertEquals("Свой значок", AppIconManager.labelForIconId("custom"))
        assertEquals("По умолчанию", AppIconManager.labelForIconId("bogus"))
    }

    @Test
    fun resolveAliasStatesAlwaysEnablesExactlyOneAlias() {
        for (preset in AppIconManager.PRESETS) {
            val plan = AppIconManager.resolveAliasStatesForIcon(preset.id)
            assertEquals(6, plan.size)
            assertEquals(1, plan.values.count { it })
            assertTrue(plan.getValue(preset.aliasClassName))
            for (other in AppIconManager.PRESETS) {
                if (other.id != preset.id) {
                    assertFalse(plan.getValue(other.aliasClassName))
                }
            }
        }
    }

    @Test
    fun resolveAliasStatesForCustomPreservesCurrentOrFallsBackToDefault() {
        val cobaltAlias = AppIconManager.findPreset("cobalt")!!.aliasClassName
        val defaultAlias = AppIconManager.findPreset("default")!!.aliasClassName

        // When user already picked Cobalt and then uploads a custom image, keep Cobalt alias alive
        val keepCurrent = AppIconManager.resolveAliasStatesForIcon("custom", cobaltAlias)
        assertEquals(1, keepCurrent.values.count { it })
        assertTrue(keepCurrent.getValue(cobaltAlias))

        // When no valid current alias is supplied, fall back to Default alias
        val fallbackDefault = AppIconManager.resolveAliasStatesForIcon("custom", null)
        assertEquals(1, fallbackDefault.values.count { it })
        assertTrue(fallbackDefault.getValue(defaultAlias))

        val fallbackInvalid = AppIconManager.resolveAliasStatesForIcon("custom", "com.invalid.Alias")
        assertEquals(1, fallbackInvalid.values.count { it })
        assertTrue(fallbackInvalid.getValue(defaultAlias))
    }
}
