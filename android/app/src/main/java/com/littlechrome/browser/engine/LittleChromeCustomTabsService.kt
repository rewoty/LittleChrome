package com.littlechrome.browser.engine

import android.net.Uri
import android.os.Bundle
import androidx.browser.customtabs.CustomTabsService
import androidx.browser.customtabs.CustomTabsSessionToken
import java.util.Collections

/**
 * Lightweight Custom Tabs service allowing third-party apps (e.g. Telegram) to bind and open
 * external links in LittleChrome's isolated Custom Tab window (`CustomTabActivity`).
 *
 * Strictly avoids initializing `WebView`, `CookieManager`, `WebStorage`, `ProxyController`,
 * or `WebViewFeature` in service callbacks so background pre-warm uses ~0 MB Chromium overhead.
 */
class LittleChromeCustomTabsService : CustomTabsService() {

    private val activeSessions = Collections.synchronizedSet(HashSet<CustomTabsSessionToken>())

    override fun warmup(flags: Long): Boolean {
        // Intentionally a lightweight no-op: defer WebView/Chromium loading until a page actually opens.
        return true
    }

    override fun newSession(sessionToken: CustomTabsSessionToken): Boolean {
        if (activeSessions.size >= MAX_TRACKED_SESSIONS) {
            activeSessions.clear()
        }
        activeSessions.add(sessionToken)
        return true
    }

    override fun mayLaunchUrl(
        sessionToken: CustomTabsSessionToken,
        url: Uri?,
        extras: Bundle?,
        otherLikelyBundles: MutableList<Bundle>?,
    ): Boolean {
        return true
    }

    override fun extraCommand(commandName: String, args: Bundle?): Bundle? = null

    override fun updateVisuals(sessionToken: CustomTabsSessionToken, bundle: Bundle?): Boolean = false

    override fun requestPostMessageChannel(
        sessionToken: CustomTabsSessionToken,
        postMessageOrigin: Uri,
    ): Boolean = false

    override fun postMessage(
        sessionToken: CustomTabsSessionToken,
        message: String,
        extras: Bundle?,
    ): Int = RESULT_FAILURE_DISALLOWED

    override fun validateRelationship(
        sessionToken: CustomTabsSessionToken,
        relation: Int,
        origin: Uri,
        extras: Bundle?,
    ): Boolean = false

    override fun receiveFile(
        sessionToken: CustomTabsSessionToken,
        uri: Uri,
        purpose: Int,
        extras: Bundle?,
    ): Boolean = false

    override fun cleanUpSession(sessionToken: CustomTabsSessionToken): Boolean {
        activeSessions.remove(sessionToken)
        return super.cleanUpSession(sessionToken)
    }

    companion object {
        private const val MAX_TRACKED_SESSIONS = 32
    }
}
