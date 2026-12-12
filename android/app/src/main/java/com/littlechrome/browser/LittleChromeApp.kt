package com.littlechrome.browser

import android.app.Application
import android.content.ComponentCallbacks2
import com.littlechrome.browser.engine.BrowserSettings
import com.littlechrome.browser.engine.BrowserSettingsState
import com.littlechrome.browser.engine.MemoryMonitor
import com.littlechrome.browser.engine.TabManager
import com.littlechrome.browser.vault.VaultManager
import org.mozilla.geckoview.ContentBlocking
import org.mozilla.geckoview.GeckoRuntime
import org.mozilla.geckoview.GeckoRuntimeSettings

class LittleChromeApp : Application() {

    lateinit var settings: BrowserSettings
        private set

    lateinit var memoryMonitor: MemoryMonitor
        private set

    lateinit var vaultManager: VaultManager
        private set

    lateinit var geckoRuntime: GeckoRuntime
        private set

    lateinit var tabManager: TabManager
        private set

    override fun onCreate() {
        super.onCreate()

        settings = BrowserSettings(this)
        memoryMonitor = MemoryMonitor(this)
        vaultManager = VaultManager(this)

        val geckoConfigFile = memoryMonitor.ensureGeckoConfigFile()
        val cbSettings = ContentBlocking.Settings.Builder()
            .antiTracking(ContentBlocking.AntiTracking.STRICT)
            .safeBrowsing(ContentBlocking.SafeBrowsing.DEFAULT)
            .cookieBehavior(ContentBlocking.CookieBehavior.ACCEPT_FIRST_PARTY_AND_ISOLATE_OTHERS)
            .enhancedTrackingProtectionLevel(ContentBlocking.EtpLevel.STRICT)
            .enhancedTrackingProtectionCategory(ContentBlocking.EtpCategory.STRICT)
            .strictSocialTrackingProtection(true)
            .build()

        val colorScheme = when (settings.current.themeMode) {
            BrowserSettingsState.THEME_LIGHT -> GeckoRuntimeSettings.COLOR_SCHEME_LIGHT
            BrowserSettingsState.THEME_DARK -> GeckoRuntimeSettings.COLOR_SCHEME_DARK
            else -> GeckoRuntimeSettings.COLOR_SCHEME_SYSTEM
        }

        val runtimeSettings = GeckoRuntimeSettings.Builder()
            .configFilePath(geckoConfigFile.absolutePath)
            .javaScriptEnabled(true)
            .contentBlocking(cbSettings)
            .preferredColorScheme(colorScheme)
            .loginAutofillEnabled(true)
            .aboutConfigEnabled(false)
            .consoleOutput(false)
            .extensionsProcessEnabled(false)
            .build()

        geckoRuntime = GeckoRuntime.create(this, runtimeSettings)
        geckoRuntime.setAutocompleteStorageDelegate(vaultManager)

        tabManager = TabManager(geckoRuntime, settings)
    }

    @Suppress("DEPRECATION")
    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW && ::tabManager.isInitialized) {
            tabManager.hibernateInactiveTabs()
        }
    }
}
