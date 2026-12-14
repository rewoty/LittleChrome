package com.littlechrome.browser.engine

import java.net.URI
import java.net.URLEncoder
import java.nio.charset.StandardCharsets

object UrlHelper {
    const val HOME_URL = "littlechrome://home"

    private val SCHEME_RE = Regex("^[a-zA-Z][a-zA-Z0-9+.-]*://.*")
    private val ABOUT_RE = Regex("^about:[a-zA-Z0-9_-]+.*")
    private val ONION_RE = Regex("^([a-zA-Z0-9-]+\\.)+onion(:\\d+)?(/.*)?$", RegexOption.IGNORE_CASE)
    private val HOST_RE = Regex("^([a-zA-Z0-9-]+\\.)+[a-zA-Z]{2,}(:\\d+)?(/.*)?$")
    private val IP_OR_LOCAL_RE = Regex("^(localhost|\\d{1,3}(\\.\\d{1,3}){3})(:\\d+)?(/.*)?$")

    private val BLOCKED_HOST_SUFFIXES = listOf(
        "doubleclick.net",
        "googlesyndication.com",
        "googleadservices.com",
        "adservice.google.com",
        "googletagmanager.com",
        "google-analytics.com",
        "pagead2.googlesyndication.com",
        "sentry.io",
        "canvaz.scdn.co",
        "adeventtracker.spotify.com",
        "analytics.spotify.com",
        "log.spotify.com",
        "log2.spotify.com",
        "pixel.spotify.com",
        "crashdump.spotify.com",
        "bloodhound.spotify.com",
        "mc.yandex.ru",
        "an.yandex.ru",
        "ads.adfox.ru",
        "ads.yahoo.com",
        "analytics.tiktok.com",
        "connect.facebook.net",
        "pixel.facebook.com",
        "bat.bing.com",
        "hotjar.com",
        "clarity.ms",
        "segment.io",
        "mixpanel.com",
        "amplitude.com",
        "branch.io",
        "appsflyer.com",
        "criteo.com",
        "outbrain.com",
        "taboola.com",
    )

    private val INCOGNITO_EXTRA_SUFFIXES = listOf(
        "app-measurement.com",
        "crashlytics.com",
        "demdex.net",
        "firebaseinstallations.googleapis.com",
        "firebaselogging-pa.googleapis.com",
        "omtrdc.net",
        "optimizely.com",
    )

    private val BLOCKED_PATH_FRAGMENTS = listOf(
        "/ads/",
        "/ad-logic/",
        "/pagead/",
        "/gampad/",
        "/pixel/track",
    )

    fun isHomeUrl(url: String?): Boolean {
        if (url.isNullOrBlank()) return true
        return url == HOME_URL || url == "about:blank" || url == "about:home" || url == "about:newtab"
    }

    fun isOnionUrl(url: String?): Boolean {
        if (url.isNullOrBlank()) return false
        val host = extractHost(url).ifEmpty {
            url.trim().removePrefix("http://").removePrefix("https://").substringBefore("/").substringBefore(":").lowercase()
        }
        return host.endsWith(".onion")
    }

    fun normalizeInputToUrl(
        rawInput: String,
        searchEngine: String,
        isPrivate: Boolean = false,
        torOnionProxyEnabled: Boolean = false,
    ): String {
        val trimmed = rawInput.trim()
        if (trimmed.isEmpty()) return HOME_URL

        if (SCHEME_RE.matches(trimmed) || ABOUT_RE.matches(trimmed)) {
            return trimmed
        }

        if (!trimmed.contains(' ')) {
            if (ONION_RE.matches(trimmed)) {
                return "http://$trimmed"
            }
            if (IP_OR_LOCAL_RE.matches(trimmed)) {
                return "http://$trimmed"
            }
            if (HOST_RE.matches(trimmed)) {
                return "https://$trimmed"
            }
        }

        // Prefer zero-allocation Rust native engine for normal clearnet queries when Tor SOCKS5 isn't forcing .onion DDG
        val effectiveEngine = if (isPrivate) {
            BrowserSettingsState.sanitizePrivateSearch(searchEngine)
        } else {
            BrowserSettingsState.sanitizeNormalSearch(searchEngine)
        }
        if (effectiveEngine == BrowserSettingsState.SEARCH_TOR) {
            val encoded = URLEncoder.encode(trimmed, StandardCharsets.UTF_8.name())
            return if (torOnionProxyEnabled) {
                // Real .onion DuckDuckGo hidden service over Tor SOCKS5 (Orbot / local Tor)
                "https://duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion/?q=$encoded"
            } else {
                // Ahmia indexes real .onion hidden services even without active Orbot
                "https://ahmia.fi/search/?q=$encoded"
            }
        }

        LittleChromeNative.normalizeUrl(rawInput, searchEngine, isPrivate)?.let { return it }

        val encoded = URLEncoder.encode(trimmed, StandardCharsets.UTF_8.name())
        return when (effectiveEngine) {
            BrowserSettingsState.SEARCH_DUCKDUCKGO -> "https://duckduckgo.com/?q=$encoded"
            else -> "https://www.google.com/search?q=$encoded"
        }
    }

    fun extractHost(url: String?): String {
        if (url.isNullOrBlank()) return ""
        return try {
            val uri = URI(url)
            (uri.host ?: "").lowercase().removePrefix("www.")
        } catch (_: Exception) {
            ""
        }
    }

    fun extractOrigin(url: String?): String {
        if (url.isNullOrBlank()) return ""
        return try {
            val uri = URI(url)
            val scheme = uri.scheme ?: return ""
            val host = uri.host ?: return ""
            val port = if (uri.port > 0) ":${uri.port}" else ""
            "$scheme://$host$port"
        } catch (_: Exception) {
            ""
        }
    }

    fun displayTitleFor(url: String?, title: String?): String {
        if (isHomeUrl(url)) return "Новая вкладка"
        if (!title.isNullOrBlank()) return title.trim()
        val host = extractHost(url)
        return host.ifEmpty { url ?: "Вкладка" }
    }

    fun isBlockedTrackerUrl(url: String, isPrivate: Boolean = false): Boolean {
        // Fast path via native Rust binary-search domain matcher (< 250 ns)
        LittleChromeNative.isBlockedUrl(url, isPrivate)?.let { return it }

        val lower = url.lowercase()
        val uri = try {
            URI(lower)
        } catch (_: Exception) {
            return false
        }
        val host = uri.host ?: return false
        if (host == "127.0.0.1" || host == "localhost") return false

        for (suffix in BLOCKED_HOST_SUFFIXES) {
            if (host == suffix || host.endsWith(".$suffix")) {
                return true
            }
        }
        if (isPrivate) {
            for (suffix in INCOGNITO_EXTRA_SUFFIXES) {
                if (host == suffix || host.endsWith(".$suffix")) {
                    return true
                }
            }
        }
        val path = uri.rawPath ?: ""
        if (host.endsWith("spotify.com") && (path.contains("/ads/") || path.contains("/ad-logic/"))) {
            return true
        }
        for (frag in BLOCKED_PATH_FRAGMENTS) {
            if (path.contains(frag) && !host.endsWith("google.com") && !host.endsWith("googleapis.com")) {
                return true
            }
        }
        return false
    }
}
