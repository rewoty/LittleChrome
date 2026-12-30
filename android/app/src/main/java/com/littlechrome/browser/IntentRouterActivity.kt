package com.littlechrome.browser

import android.app.Activity
import android.app.SearchManager
import android.content.Intent
import android.os.Bundle
import androidx.browser.customtabs.CustomTabsIntent
import com.littlechrome.browser.engine.BrowserSettings
import com.littlechrome.browser.engine.BrowserSettingsState
import com.littlechrome.browser.engine.UrlHelper

enum class IntentRouteTarget {
    CUSTOM_TAB,
    MAIN_BROWSER,
    IGNORE,
}

/**
 * Translucent no-display router owning external `ACTION_VIEW` (`http`/`https` scheme + HTML/text MIME)
 * and `ACTION_WEB_SEARCH` filters.
 *
 * - Intents carrying `EXTRA_SESSION` (`android.support.customtabs.extra.SESSION`) route directly to
 *   `CustomTabActivity` in the caller's task stack (without `FLAG_ACTIVITY_NEW_TASK`) so Back
 *   returns seamlessly to Telegram or the calling app.
 * - Regular external link and search intents forward to `MainActivity` in LittleChrome's main task.
 */
class IntentRouterActivity : Activity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        try {
            val incoming = intent
            when (resolveRouteTarget(incoming)) {
                IntentRouteTarget.CUSTOM_TAB -> {
                    val forward = buildCustomTabIntent(this, incoming!!)
                    startActivity(forward)
                }
                IntentRouteTarget.MAIN_BROWSER -> {
                    val forward = buildMainBrowserIntent(this, incoming!!)
                    startActivity(forward)
                }
                IntentRouteTarget.IGNORE -> Unit
            }
        } catch (_: Throwable) {
            // Avoid crashing caller if an external intent carries malformed extras
        } finally {
            finish()
        }
    }

    companion object {
        const val EXTRA_CUSTOM_TABS_SESSION = CustomTabsIntent.EXTRA_SESSION
        const val EXTRA_LC_DNS_PROVIDER = "com.littlechrome.browser.extra.DNS_PROVIDER"
        const val EXTRA_LC_CUSTOM_DOH_URI = "com.littlechrome.browser.extra.CUSTOM_DOH_URI"
        const val EXTRA_LC_HTTPS_ONLY = "com.littlechrome.browser.extra.HTTPS_ONLY"
        const val EXTRA_LC_TRACKER_BLOCKER = "com.littlechrome.browser.extra.TRACKER_BLOCKER"
        const val EXTRA_LC_DNT = "com.littlechrome.browser.extra.DNT"
        const val EXTRA_LC_THEME_MODE = "com.littlechrome.browser.extra.THEME_MODE"

        fun isCustomTabSessionIntent(intent: Intent?): Boolean {
            if (intent == null) return false
            return runCatching { intent.hasExtra(EXTRA_CUSTOM_TABS_SESSION) }.getOrDefault(false)
        }

        fun isHttpOrHttpsUrl(url: String?): Boolean {
            val trimmed = url?.trim() ?: return false
            return trimmed.startsWith("http://", ignoreCase = true) ||
                trimmed.startsWith("https://", ignoreCase = true)
        }

        fun isSafeExternalViewUri(url: String?, mimeType: String? = null): Boolean {
            val trimmed = url?.trim() ?: return false
            if (trimmed.isEmpty()) return false
            if (isHttpOrHttpsUrl(trimmed)) return true
            if (trimmed.startsWith("intent://", ignoreCase = true)) return true
            val isPdf = mimeType.equals("application/pdf", ignoreCase = true) ||
                UrlHelper.isPdfUrl(trimmed, null)
            if (isPdf &&
                (trimmed.startsWith("content://", ignoreCase = true) ||
                    trimmed.startsWith("file://", ignoreCase = true))
            ) {
                return true
            }
            return false
        }

        fun resolveRouteTarget(intent: Intent?): IntentRouteTarget {
            if (intent == null) return IntentRouteTarget.IGNORE
            val action = intent.action.orEmpty()
            if (action == Intent.ACTION_VIEW) {
                val dataStr = intent.dataString
                if (isCustomTabSessionIntent(intent) && isHttpOrHttpsUrl(dataStr)) {
                    return IntentRouteTarget.CUSTOM_TAB
                }
                return if (!dataStr.isNullOrBlank()) {
                    IntentRouteTarget.MAIN_BROWSER
                } else {
                    IntentRouteTarget.IGNORE
                }
            }
            if (action == Intent.ACTION_WEB_SEARCH) {
                val q = extractSearchQuery(intent)
                return if (!q.isNullOrBlank()) IntentRouteTarget.MAIN_BROWSER else IntentRouteTarget.IGNORE
            }
            return IntentRouteTarget.IGNORE
        }

        fun extractSearchQuery(intent: Intent?): String? {
            if (intent == null) return null
            val fromQuery = runCatching { intent.getStringExtra(SearchManager.QUERY) }.getOrNull()
                ?.trim()
                ?.takeIf { it.isNotEmpty() }
            if (fromQuery != null) return fromQuery

            val fromRawQuery = runCatching { intent.getStringExtra("query") }.getOrNull()
                ?.trim()
                ?.takeIf { it.isNotEmpty() }
            if (fromRawQuery != null) return fromRawQuery

            return intent.dataString?.trim()?.takeIf { it.isNotEmpty() }
        }

        fun extractNavigableUrl(
            intent: Intent?,
            searchEngine: String = BrowserSettingsState.SEARCH_GOOGLE,
        ): String? {
            if (intent == null) return null
            val action = intent.action.orEmpty()
            if (action == Intent.ACTION_VIEW) {
                val dataStr = intent.dataString?.trim()
                return if (isHttpOrHttpsUrl(dataStr)) dataStr else null
            }
            if (action == Intent.ACTION_WEB_SEARCH) {
                val query = extractSearchQuery(intent) ?: return null
                return UrlHelper.normalizeInputToUrl(
                    rawInput = query,
                    searchEngine = searchEngine,
                    isPrivate = false,
                )
            }
            return null
        }

        internal fun buildCustomTabIntent(activity: Activity, incoming: Intent): Intent {
            val currentSettings = runCatching { BrowserSettings(activity).current }.getOrNull()
            return Intent(activity, CustomTabActivity::class.java).apply {
                action = Intent.ACTION_VIEW
                data = incoming.data
                runCatching { incoming.extras?.let { putExtras(it) } }
                if (currentSettings != null) {
                    putExtra(EXTRA_LC_DNS_PROVIDER, currentSettings.dnsProvider)
                    putExtra(EXTRA_LC_CUSTOM_DOH_URI, currentSettings.customDohUri)
                    putExtra(EXTRA_LC_HTTPS_ONLY, currentSettings.httpsOnlyMode)
                    putExtra(EXTRA_LC_TRACKER_BLOCKER, currentSettings.trackerBlockerEnabled)
                    putExtra(EXTRA_LC_DNT, currentSettings.doNotTrackEnabled)
                    putExtra(EXTRA_LC_THEME_MODE, currentSettings.themeMode)
                }
                // Intentionally omit FLAG_ACTIVITY_NEW_TASK so CustomTabActivity stays in caller's task stack
            }
        }

        internal fun buildMainBrowserIntent(activity: Activity, incoming: Intent): Intent {
            return Intent(activity, MainActivity::class.java).apply {
                action = incoming.action ?: Intent.ACTION_VIEW
                if (incoming.data != null || !incoming.type.isNullOrBlank()) {
                    setDataAndType(incoming.data, incoming.type)
                }
                runCatching { incoming.extras?.let { putExtras(it) } }
                addFlags(
                    Intent.FLAG_ACTIVITY_NEW_TASK or
                        Intent.FLAG_ACTIVITY_SINGLE_TOP or
                        Intent.FLAG_ACTIVITY_CLEAR_TOP
                )
            }
        }
    }
}
