package com.littlechrome.browser.engine

import android.content.Context
import android.content.SharedPreferences
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

data class UrlBarColorPreset(
    val id: String,
    val label: String,
    val hex: String,
)

data class BrowserSettingsState(
    val themeMode: String = THEME_DARK,
    val urlBarColorHex: String = DEFAULT_URL_BAR_HEX,
    val autoCleanEnabled: Boolean = true,
    val autoCleanIntervalMinutes: Int = 10,
    val autoHibernateBackgroundTabs: Boolean = true,
    val trackerBlockerEnabled: Boolean = true,
    val searchEngine: String = SEARCH_GOOGLE,
    val vaultServerUrl: String = "",
    val vaultEmail: String = "",
) {
    companion object {
        const val THEME_SYSTEM = "system"
        const val THEME_DARK = "dark"
        const val THEME_LIGHT = "light"

        const val SEARCH_GOOGLE = "google"
        const val SEARCH_DUCKDUCKGO = "duckduckgo"
        const val SEARCH_YANDEX = "yandex"

        const val DEFAULT_URL_BAR_HEX = "#303134"

        val URL_BAR_PRESETS = listOf(
            UrlBarColorPreset("default", "Стандарт", "#303134"),
            UrlBarColorPreset("ocean", "Океан", "#1B3B55"),
            UrlBarColorPreset("emerald", "Изумруд", "#173D2E"),
            UrlBarColorPreset("violet", "Аметист", "#34244C"),
            UrlBarColorPreset("ruby", "Рубин", "#4B212A"),
            UrlBarColorPreset("amber", "Янтарь", "#4A3618"),
            UrlBarColorPreset("obsidian", "Обсидиан", "#17181B"),
        )

        val AUTO_CLEAN_INTERVALS = listOf(1, 5, 10, 15, 30, 60, 120, 180)
    }
}

class BrowserSettings(context: Context) {
    private val prefs: SharedPreferences =
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    private val _state = MutableStateFlow(load())
    val state: StateFlow<BrowserSettingsState> = _state.asStateFlow()

    val current: BrowserSettingsState
        get() = _state.value

    private fun load(): BrowserSettingsState = BrowserSettingsState(
        themeMode = prefs.getString(KEY_THEME_MODE, BrowserSettingsState.THEME_DARK)
            ?: BrowserSettingsState.THEME_DARK,
        urlBarColorHex = prefs.getString(KEY_URL_BAR_COLOR, BrowserSettingsState.DEFAULT_URL_BAR_HEX)
            ?: BrowserSettingsState.DEFAULT_URL_BAR_HEX,
        autoCleanEnabled = prefs.getBoolean(KEY_AUTO_CLEAN_ENABLED, true),
        autoCleanIntervalMinutes = prefs.getInt(KEY_AUTO_CLEAN_INTERVAL, 10).coerceIn(1, 180),
        autoHibernateBackgroundTabs = prefs.getBoolean(KEY_AUTO_HIBERNATE, true),
        trackerBlockerEnabled = prefs.getBoolean(KEY_TRACKER_BLOCKER, true),
        searchEngine = prefs.getString(KEY_SEARCH_ENGINE, BrowserSettingsState.SEARCH_GOOGLE)
            ?: BrowserSettingsState.SEARCH_GOOGLE,
        vaultServerUrl = prefs.getString(KEY_VAULT_SERVER_URL, "") ?: "",
        vaultEmail = prefs.getString(KEY_VAULT_EMAIL, "") ?: "",
    )

    fun update(transform: (BrowserSettingsState) -> BrowserSettingsState) {
        val next = transform(_state.value).let {
            it.copy(autoCleanIntervalMinutes = it.autoCleanIntervalMinutes.coerceIn(1, 180))
        }
        _state.value = next
        prefs.edit()
            .putString(KEY_THEME_MODE, next.themeMode)
            .putString(KEY_URL_BAR_COLOR, next.urlBarColorHex)
            .putBoolean(KEY_AUTO_CLEAN_ENABLED, next.autoCleanEnabled)
            .putInt(KEY_AUTO_CLEAN_INTERVAL, next.autoCleanIntervalMinutes)
            .putBoolean(KEY_AUTO_HIBERNATE, next.autoHibernateBackgroundTabs)
            .putBoolean(KEY_TRACKER_BLOCKER, next.trackerBlockerEnabled)
            .putString(KEY_SEARCH_ENGINE, next.searchEngine)
            .putString(KEY_VAULT_SERVER_URL, next.vaultServerUrl.trim())
            .putString(KEY_VAULT_EMAIL, next.vaultEmail.trim().lowercase())
            .apply()
    }

    companion object {
        private const val PREFS_NAME = "littlechrome_prefs"
        private const val KEY_THEME_MODE = "theme_mode"
        private const val KEY_URL_BAR_COLOR = "url_bar_color"
        private const val KEY_AUTO_CLEAN_ENABLED = "auto_clean_enabled"
        private const val KEY_AUTO_CLEAN_INTERVAL = "auto_clean_interval_min"
        private const val KEY_AUTO_HIBERNATE = "auto_hibernate_bg_tabs"
        private const val KEY_TRACKER_BLOCKER = "tracker_blocker_enabled"
        private const val KEY_SEARCH_ENGINE = "search_engine"
        private const val KEY_VAULT_SERVER_URL = "vault_server_url"
        private const val KEY_VAULT_EMAIL = "vault_email"
    }
}
