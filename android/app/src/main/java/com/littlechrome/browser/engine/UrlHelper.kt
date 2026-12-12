package com.littlechrome.browser.engine

import java.net.URI
import java.net.URLEncoder
import java.nio.charset.StandardCharsets

object UrlHelper {
    const val HOME_URL = "littlechrome://home"

    private val SCHEME_RE = Regex("^[a-zA-Z][a-zA-Z0-9+.-]*://.*")
    private val ABOUT_RE = Regex("^about:[a-zA-Z0-9_-]+.*")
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
        "log2.spotify.com",
        "audio-ak-spotify-com.akamaized.net",
        "mc.yandex.ru",
        "an.yandex.ru",
        "ads.yahoo.com",
        "analytics.tiktok.com",
        "connect.facebook.net",
        "pixel.facebook.com",
        "bat.bing.com",
        "hotjar.com",
        "segment.io",
        "mixpanel.com",
        "amplitude.com",
        "branch.io",
        "appsflyer.com",
        "criteo.com",
        "outbrain.com",
        "taboola.com",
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

    fun normalizeInputToUrl(rawInput: String, searchEngine: String): String {
        val trimmed = rawInput.trim()
        if (trimmed.isEmpty()) return HOME_URL

        if (SCHEME_RE.matches(trimmed) || ABOUT_RE.matches(trimmed)) {
            return trimmed
        }

        if (!trimmed.contains(' ')) {
            if (IP_OR_LOCAL_RE.matches(trimmed)) {
                return "http://$trimmed"
            }
            if (HOST_RE.matches(trimmed)) {
                return "https://$trimmed"
            }
        }

        val encoded = URLEncoder.encode(trimmed, StandardCharsets.UTF_8.name())
        return when (searchEngine) {
            BrowserSettingsState.SEARCH_DUCKDUCKGO -> "https://duckduckgo.com/?q=$encoded"
            BrowserSettingsState.SEARCH_YANDEX -> "https://yandex.ru/search/?text=$encoded"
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

    fun isBlockedTrackerUrl(url: String): Boolean {
        val lower = url.lowercase()
        val uri = try {
            URI(lower)
        } catch (_: Exception) {
            return false
        }
        val host = uri.host ?: return false
        for (suffix in BLOCKED_HOST_SUFFIXES) {
            if (host == suffix || host.endsWith(".$suffix")) {
                return true
            }
        }
        val path = uri.rawPath ?: ""
        if (host.endsWith("spotify.com") && (path.contains("/ads/") || path.contains("/ad-logic/"))) {
            return true
        }
        for (frag in BLOCKED_PATH_FRAGMENTS) {
            if (path.contains(frag) && !host.contains("google.com")) {
                return true
            }
        }
        return false
    }
}
