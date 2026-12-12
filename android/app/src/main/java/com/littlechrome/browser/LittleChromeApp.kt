package com.littlechrome.browser

import android.app.Application
import android.content.ComponentCallbacks2
import android.os.Build
import android.util.Log
import com.littlechrome.browser.engine.BrowserSettings
import com.littlechrome.browser.engine.BrowserSettingsState
import com.littlechrome.browser.engine.MemoryMonitor
import com.littlechrome.browser.engine.TabManager
import com.littlechrome.browser.vault.VaultManager
import org.mozilla.geckoview.ContentBlocking
import org.mozilla.geckoview.GeckoRuntime
import org.mozilla.geckoview.GeckoRuntimeSettings
import java.io.File
import java.io.PrintWriter
import java.io.StringWriter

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

    private var mainProcess: Boolean = false

    val crashLogFile: File
        get() = File(filesDir, "last_crash.log")

    override fun onCreate() {
        super.onCreate()

        // CRITICAL: GeckoView spawns child service processes (:tab0, :gpu, :socket, :crashhelper).
        // Android invokes Application.onCreate() in EVERY child process!
        // Never create GeckoRuntime or browser singletons outside the main UI process.
        mainProcess = checkIsMainProcess()
        if (!mainProcess) {
            return
        }

        installCrashRecorder()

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

    private fun checkIsMainProcess(): Boolean {
        val current = currentProcessName()
        if (current.isNullOrBlank()) return true
        return current == packageName
    }

    private fun currentProcessName(): String? {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            return getProcessName()
        }
        return runCatching {
            File("/proc/self/cmdline").readText().trim('\u0000', ' ', '\n', '\r')
        }.getOrNull()
    }

    private fun installCrashRecorder() {
        val previous = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, throwable ->
            runCatching {
                val sw = StringWriter()
                PrintWriter(sw).use { pw ->
                    pw.println("Thread: ${thread.name}")
                    throwable.printStackTrace(pw)
                }
                crashLogFile.writeText(sw.toString().take(8000))
                Log.e("LittleChromeCrash", "Uncaught exception on ${thread.name}", throwable)
            }
            previous?.uncaughtException(thread, throwable)
        }
    }

    fun consumeLastCrashLog(): String? {
        if (!crashLogFile.exists()) return null
        val text = runCatching { crashLogFile.readText() }.getOrNull()
        runCatching { crashLogFile.delete() }
        return text?.takeIf { it.isNotBlank() }
    }

    @Suppress("DEPRECATION")
    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (!mainProcess) return
        if (level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW && ::tabManager.isInitialized) {
            tabManager.hibernateInactiveTabs()
        }
    }
}
