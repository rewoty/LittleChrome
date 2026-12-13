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

data class DnsPreset(
    val id: String,
    val label: String,
    val subtitle: String,
    val trrMode: Int,
    val dohUri: String,
    val bootstrapAddr: String,
)

data class BrowserSettingsState(
    val themeMode: String = THEME_DARK,
    val urlBarColorHex: String = DEFAULT_URL_BAR_HEX,
    val autoCleanEnabled: Boolean = true,
    val autoCleanIntervalSeconds: Int = 600,
    val autoHibernateBackgroundTabs: Boolean = true,
    val trackerBlockerEnabled: Boolean = true,
    val searchEngine: String = SEARCH_GOOGLE,
    val privateSearchEngine: String = SEARCH_DUCKDUCKGO,
    val dnsProvider: String = DNS_CLOUDFLARE,
    val autoTranslateEnabled: Boolean = true,
    val translateTargetLang: String = "ru",
    val alwaysActiveHosts: Set<String> = emptySet(),
    val vaultServerUrl: String = "",
    val vaultEmail: String = "",
) {
    companion object {
        const val THEME_SYSTEM = "system"
        const val THEME_DARK = "dark"
        const val THEME_LIGHT = "light"
        const val THEME_AMOLED = "amoled"
        const val THEME_MIDNIGHT = "midnight"
        const val THEME_EMERALD = "emerald"

        // Yandex removed; Tor added. Incognito strictly restricted to DuckDuckGo or Tor.
        const val SEARCH_GOOGLE = "google"
        const val SEARCH_DUCKDUCKGO = "duckduckgo"
        const val SEARCH_TOR = "tor"

        const val DNS_SYSTEM = "system"
        const val DNS_CLOUDFLARE = "cloudflare"
        const val DNS_GOOGLE = "google"
        const val DNS_OPENDNS = "opendns"

        const val DEFAULT_URL_BAR_HEX = "#303134"

        val DNS_PRESETS = listOf(
            DnsPreset(DNS_CLOUDFLARE, "Cloudflare", "1.1.1.1 (DoH)", 2, "https://mozilla.cloudflare-dns.com/dns-query", "1.1.1.1"),
            DnsPreset(DNS_GOOGLE, "Google", "8.8.8.8 (DoH)", 2, "https://dns.google/dns-query", "8.8.8.8"),
            DnsPreset(DNS_OPENDNS, "OpenDNS", "208.67.222.222 (DoH)", 2, "https://doh.opendns.com/dns-query", "208.67.222.222"),
            DnsPreset(DNS_SYSTEM, "Системный", "DNS сети", 0, "", ""),
        )

        val URL_BAR_PRESETS = listOf(
            UrlBarColorPreset("default", "Стандарт", "#303134"),
            UrlBarColorPreset("ocean", "Океан", "#1B3B55"),
            UrlBarColorPreset("emerald", "Изумруд", "#173D2E"),
            UrlBarColorPreset("violet", "Аметист", "#34244C"),
            UrlBarColorPreset("ruby", "Рубин", "#4B212A"),
            UrlBarColorPreset("amber", "Янтарь", "#4A3618"),
            UrlBarColorPreset("obsidian", "Обсидиан", "#17181B"),
        )

        val TRANSLATE_LANGS = listOf(
            "ru" to "Русский",
            "en" to "English",
            "uk" to "Українська",
            "de" to "Deutsch",
            "es" to "Español",
        )

        val AUTO_CLEAN_INTERVALS_SEC = listOf(15, 30, 60, 300, 600, 900, 1800, 3600, 7200, 14400)

        fun formatIntervalRu(totalSec: Int): String {
            val s = totalSec.coerceAtLeast(1)
            val h = s / 3600
            val m = (s % 3600) / 60
            val sec = s % 60
            return buildList {
                if (h > 0) add("$h ч")
                if (m > 0) add("$m мин")
                if (sec > 0 || isEmpty()) add("$sec сек")
            }.joinToString(" ")
        }

        fun resolveDns(providerId: String): DnsPreset =
            DNS_PRESETS.firstOrNull { it.id.equals(providerId, ignoreCase = true) }
                ?: DNS_PRESETS.last()

        fun sanitizeNormalSearch(engine: String?): String = when (engine?.trim()?.lowercase()) {
            SEARCH_DUCKDUCKGO -> SEARCH_DUCKDUCKGO
            SEARCH_TOR -> SEARCH_TOR
            else -> SEARCH_GOOGLE // Legacy "yandex" auto-migrated to Google
        }

        fun sanitizePrivateSearch(engine: String?): String = when (engine?.trim()?.lowercase()) {
            SEARCH_TOR -> SEARCH_TOR
            else -> SEARCH_DUCKDUCKGO // Incognito strictly DuckDuckGo or Tor only
        }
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
        autoCleanIntervalSeconds = (
            if (prefs.contains(KEY_AUTO_CLEAN_INTERVAL_SEC)) {
                prefs.getInt(KEY_AUTO_CLEAN_INTERVAL_SEC, 600)
            } else {
                prefs.getInt(KEY_AUTO_CLEAN_INTERVAL, 10).coerceIn(1, 180) * 60
            }
        ).coerceIn(10, 86400),
        autoHibernateBackgroundTabs = prefs.getBoolean(KEY_AUTO_HIBERNATE, true),
        trackerBlockerEnabled = prefs.getBoolean(KEY_TRACKER_BLOCKER, true),
        searchEngine = BrowserSettingsState.sanitizeNormalSearch(
            prefs.getString(KEY_SEARCH_ENGINE, BrowserSettingsState.SEARCH_GOOGLE)
        ),
        privateSearchEngine = BrowserSettingsState.sanitizePrivateSearch(
            prefs.getString(KEY_PRIVATE_SEARCH_ENGINE, BrowserSettingsState.SEARCH_DUCKDUCKGO)
        ),
        dnsProvider = prefs.getString(KEY_DNS_PROVIDER, BrowserSettingsState.DNS_CLOUDFLARE)
            ?: BrowserSettingsState.DNS_CLOUDFLARE,
        autoTranslateEnabled = prefs.getBoolean(KEY_AUTO_TRANSLATE, true),
        translateTargetLang = prefs.getString(KEY_TRANSLATE_LANG, "ru") ?: "ru",
        alwaysActiveHosts = (prefs.getStringSet(KEY_ALWAYS_ACTIVE_HOSTS, emptySet()) ?: emptySet())
            .map { it.trim().lowercase().removePrefix("www.") }
            .filter { it.isNotEmpty() }
            .toSet(),
        vaultServerUrl = prefs.getString(KEY_VAULT_SERVER_URL, "") ?: "",
        vaultEmail = prefs.getString(KEY_VAULT_EMAIL, "") ?: "",
    )

    fun update(transform: (BrowserSettingsState) -> BrowserSettingsState) {
        val next = transform(_state.value).let {
            it.copy(
                autoCleanIntervalSeconds = it.autoCleanIntervalSeconds.coerceIn(10, 86400),
                searchEngine = BrowserSettingsState.sanitizeNormalSearch(it.searchEngine),
                privateSearchEngine = BrowserSettingsState.sanitizePrivateSearch(it.privateSearchEngine),
            )
        }
        _state.value = next
        prefs.edit()
            .putString(KEY_THEME_MODE, next.themeMode)
            .putString(KEY_URL_BAR_COLOR, next.urlBarColorHex)
            .putBoolean(KEY_AUTO_CLEAN_ENABLED, next.autoCleanEnabled)
            .putInt(KEY_AUTO_CLEAN_INTERVAL_SEC, next.autoCleanIntervalSeconds)
            .putBoolean(KEY_AUTO_HIBERNATE, next.autoHibernateBackgroundTabs)
            .putBoolean(KEY_TRACKER_BLOCKER, next.trackerBlockerEnabled)
            .putString(KEY_SEARCH_ENGINE, next.searchEngine)
            .putString(KEY_PRIVATE_SEARCH_ENGINE, next.privateSearchEngine)
            .putString(KEY_DNS_PROVIDER, next.dnsProvider)
            .putBoolean(KEY_AUTO_TRANSLATE, next.autoTranslateEnabled)
            .putString(KEY_TRANSLATE_LANG, next.translateTargetLang)
            .putStringSet(
                KEY_ALWAYS_ACTIVE_HOSTS,
                next.alwaysActiveHosts.map { it.trim().lowercase().removePrefix("www.") }.filter { it.isNotEmpty() }.toSet(),
            )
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
        private const val KEY_AUTO_CLEAN_INTERVAL_SEC = "auto_clean_interval_sec"
        private const val KEY_AUTO_HIBERNATE = "auto_hibernate_bg_tabs"
        private const val KEY_TRACKER_BLOCKER = "tracker_blocker_enabled"
        private const val KEY_SEARCH_ENGINE = "search_engine"
        private const val KEY_PRIVATE_SEARCH_ENGINE = "private_search_engine"
        private const val KEY_DNS_PROVIDER = "dns_provider"
        private const val KEY_AUTO_TRANSLATE = "auto_translate_enabled"
        private const val KEY_TRANSLATE_LANG = "translate_target_lang"
        private const val KEY_ALWAYS_ACTIVE_HOSTS = "always_active_hosts"
        private const val KEY_VAULT_SERVER_URL = "vault_server_url"
        private const val KEY_VAULT_EMAIL = "vault_email"
    }
}
