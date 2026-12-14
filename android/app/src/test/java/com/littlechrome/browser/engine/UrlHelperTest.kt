package com.littlechrome.browser.engine

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class UrlHelperTest {

    @Test
    fun normalizesOnionDomainsToHttp() {
        assertEquals(
            "http://duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion",
            UrlHelper.normalizeInputToUrl(
                "duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion",
                BrowserSettingsState.SEARCH_TOR,
                isPrivate = true,
                torOnionProxyEnabled = true,
            )
        )
        assertTrue(UrlHelper.isOnionUrl("http://example1234.onion/path"))
        assertFalse(UrlHelper.isOnionUrl("https://example.com"))
    }

    @Test
    fun torSearchUsesOnionDuckDuckGoWhenProxyEnabledAndAhmiaOtherwise() {
        val withProxy = UrlHelper.normalizeInputToUrl(
            "privacy news",
            BrowserSettingsState.SEARCH_TOR,
            isPrivate = true,
            torOnionProxyEnabled = true,
        )
        assertTrue(withProxy.contains(".onion/?q=privacy+news"))

        val withoutProxy = UrlHelper.normalizeInputToUrl(
            "privacy news",
            BrowserSettingsState.SEARCH_TOR,
            isPrivate = true,
            torOnionProxyEnabled = false,
        )
        assertTrue(withoutProxy.startsWith("https://ahmia.fi/search/?q="))
    }
}
