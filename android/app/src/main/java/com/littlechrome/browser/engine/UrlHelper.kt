package com.littlechrome.browser.engine

import org.json.JSONArray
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

    fun isSearchQueryInput(rawInput: String): Boolean {
        val trimmed = rawInput.trim()
        if (trimmed.isEmpty()) return false
        if (SCHEME_RE.matches(trimmed) || ABOUT_RE.matches(trimmed)) return false
        if (!trimmed.contains(' ')) {
            if (IP_OR_LOCAL_RE.matches(trimmed) || HOST_RE.matches(trimmed)) {
                return false
            }
        }
        return true
    }

    fun normalizeInputToUrl(
        rawInput: String,
        searchEngine: String,
        isPrivate: Boolean = false,
    ): String {
        val trimmed = rawInput.trim()
        if (trimmed.isEmpty()) return HOME_URL

        LittleChromeNative.normalizeUrl(rawInput, searchEngine, isPrivate)?.let { return it }

        if (SCHEME_RE.matches(trimmed) || ABOUT_RE.matches(trimmed)) {
            return trimmed
        }

        if (!trimmed.contains(' ')) {
            if (IP_OR_LOCAL_RE.matches(trimmed)) {
                return "http://$trimmed"
            }
            val hostNoPort = trimmed.substringBefore('/').substringBefore(':')
            if (hostNoPort.endsWith(".onion", ignoreCase = true) && HOST_RE.matches(trimmed)) {
                return "http://$trimmed"
            }
            if (HOST_RE.matches(trimmed)) {
                return "https://$trimmed"
            }
        }

        val effectiveEngine = if (isPrivate) {
            BrowserSettingsState.sanitizePrivateSearch(searchEngine)
        } else {
            BrowserSettingsState.sanitizeNormalSearch(searchEngine)
        }
        if (effectiveEngine == BrowserSettingsState.SEARCH_TOR) {
            val encoded = URLEncoder.encode(trimmed, StandardCharsets.UTF_8.name())
            // Executed through built-in on-demand Tor SOCKS5 once TorEngine reaches CONNECTED
            return "https://duckduckgo.com/?q=$encoded"
        }

        val encoded = URLEncoder.encode(trimmed, StandardCharsets.UTF_8.name())
        return when (effectiveEngine) {
            BrowserSettingsState.SEARCH_DUCKDUCKGO -> "https://duckduckgo.com/?q=$encoded"
            else -> "https://www.google.com/search?q=$encoded"
        }
    }

    fun extractHost(url: String?): String {
        if (url.isNullOrBlank()) return ""
        LittleChromeNative.extractHost(url)?.let { return it }
        return try {
            val uri = URI(url)
            (uri.host ?: "").lowercase().removePrefix("www.")
        } catch (_: Exception) {
            ""
        }
    }

    fun extractOrigin(url: String?): String {
        if (url.isNullOrBlank()) return ""
        LittleChromeNative.extractOrigin(url)?.let { return it }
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

    fun isLocalOrPrivateHost(rawHost: String): Boolean {
        val host = rawHost.trim().lowercase().removePrefix("[").removeSuffix("]").removePrefix("www.")
        if (host.isEmpty()) return true
        if (host == "localhost" || host == "::1" || host == "0.0.0.0" || host.endsWith(".localhost")) {
            return true
        }
        if (host.endsWith(".local") || host.endsWith(".onion")) {
            return true
        }
        val parts = host.split('.')
        if (parts.size == 4 && parts.all { p -> p.toIntOrNull()?.let { it in 0..255 } == true }) {
            val a = parts[0].toInt()
            val b = parts[1].toInt()
            if (a == 127 || a == 10 || a == 0) return true
            if (a == 192 && b == 168) return true
            if (a == 172 && b in 16..31) return true
            if (a == 169 && b == 254) return true
        }
        return false
    }

    fun upgradeHttpToHttps(url: String, exceptions: Set<String> = emptySet()): String {
        val trimmed = url.trim()
        if (!trimmed.startsWith("http://", ignoreCase = true)) {
            return url
        }
        if (LittleChromeNative.isLoaded) {
            val arr = JSONArray()
            for (ex in exceptions) {
                val clean = ex.trim().lowercase().removePrefix("www.")
                if (clean.isNotEmpty()) arr.put(clean)
            }
            LittleChromeNative.upgradeHttpToHttps(trimmed, arr.toString())?.let { return it }
        }
        val host = extractHost(trimmed)
        if (host.isEmpty() || isLocalOrPrivateHost(host)) {
            return url
        }
        if (exceptions.any { ex ->
                val norm = ex.trim().lowercase().removePrefix("www.")
                norm.isNotEmpty() && (host == norm || host.endsWith(".$norm"))
            }
        ) {
            return url
        }
        return "https://" + trimmed.substring(7)
    }

    fun isPdfUrl(url: String?, title: String? = null): Boolean {
        val u = url?.trim().orEmpty()
        val t = title?.trim().orEmpty()
        if (u.isEmpty() || isHomeUrl(u)) return false
        LittleChromeNative.isPdfUrl(u, t)?.let { return it }
        val lowerUrl = u.lowercase()
        val lowerTitle = t.lowercase()
        val pathPart = lowerUrl.substringBefore('#').substringBefore('?')
        if (pathPart.endsWith(".pdf") || lowerUrl.endsWith(".pdf")) return true
        if (lowerUrl.contains("pdf.js") || lowerUrl.contains("application/pdf")) return true
        if (lowerUrl.startsWith("content://") && (lowerUrl.contains(".pdf") || lowerUrl.contains("pdf"))) {
            return true
        }
        if (lowerUrl.contains(".pdf?") ||
            lowerUrl.contains(".pdf#") ||
            lowerUrl.contains(".pdf&") ||
            lowerUrl.contains("%2epdf")
        ) {
            return true
        }
        if (lowerTitle.endsWith(".pdf")) return true
        return false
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
        for (frag in BLOCKED_PATH_FRAGMENTS) {
            if (path.contains(frag) && !host.endsWith("google.com") && !host.endsWith("googleapis.com")) {
                return true
            }
        }
        return false
    }
}
