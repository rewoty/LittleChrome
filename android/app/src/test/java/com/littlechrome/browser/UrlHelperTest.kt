package com.littlechrome.browser

import com.littlechrome.browser.engine.BrowserSettingsState
import com.littlechrome.browser.engine.UrlHelper
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class UrlHelperTest {

    @Test
    fun normalizesDomainsIpsAndSearchQueries() {
        assertEquals("https://open.spotify.com", UrlHelper.normalizeInputToUrl("open.spotify.com", BrowserSettingsState.SEARCH_GOOGLE))
        assertEquals("http://192.168.1.5:8765", UrlHelper.normalizeInputToUrl("192.168.1.5:8765", BrowserSettingsState.SEARCH_GOOGLE))
        assertEquals("https://www.google.com/search?q=little+chrome", UrlHelper.normalizeInputToUrl("little chrome", BrowserSettingsState.SEARCH_GOOGLE))
        assertEquals("https://duckduckgo.com/?q=rust+gecko", UrlHelper.normalizeInputToUrl("rust gecko", BrowserSettingsState.SEARCH_DUCKDUCKGO))
        assertEquals("https://search.brave.com/search?q=onion+news", UrlHelper.normalizeInputToUrl("onion news", BrowserSettingsState.SEARCH_TOR))
    }

    @Test
    fun yandexIsRemovedAndIncognitoAllowsOnlyDuckDuckGoOrTor() {
        assertEquals("https://www.google.com/search?q=test", UrlHelper.normalizeInputToUrl("test", "yandex", isPrivate = false))
        assertEquals("https://duckduckgo.com/?q=test", UrlHelper.normalizeInputToUrl("test", BrowserSettingsState.SEARCH_GOOGLE, isPrivate = true))
        assertEquals("https://duckduckgo.com/?q=test", UrlHelper.normalizeInputToUrl("test", "yandex", isPrivate = true))
        assertEquals("https://search.brave.com/search?q=test", UrlHelper.normalizeInputToUrl("test", BrowserSettingsState.SEARCH_TOR, isPrivate = true))
    }

    @Test
    fun dnsPresetsResolveCloudflareGoogleOpenDnsAndSystem() {
        assertEquals("1.1.1.1", BrowserSettingsState.resolveDns(BrowserSettingsState.DNS_CLOUDFLARE).bootstrapAddr)
        assertEquals("8.8.8.8", BrowserSettingsState.resolveDns(BrowserSettingsState.DNS_GOOGLE).bootstrapAddr)
        assertEquals("208.67.222.222", BrowserSettingsState.resolveDns(BrowserSettingsState.DNS_OPENDNS).bootstrapAddr)
        assertEquals(0, BrowserSettingsState.resolveDns(BrowserSettingsState.DNS_SYSTEM).trrMode)
    }

    @Test
    fun blocksTrackersWithoutBreakingSpotifyOrGoogle() {
        assertTrue(UrlHelper.isBlockedTrackerUrl("https://canvaz.scdn.co/video/123"))
        assertTrue(UrlHelper.isBlockedTrackerUrl("https://adeventtracker.spotify.com/v1/event"))
        assertTrue(UrlHelper.isBlockedTrackerUrl("https://googleads.g.doubleclick.net/pagead/ads"))
        assertTrue(UrlHelper.isBlockedTrackerUrl("https://o1234.ingest.sentry.io/api/1/envelope/"))
        assertTrue(UrlHelper.isBlockedTrackerUrl("https://app-measurement.com/a", isPrivate = true))

        assertFalse(UrlHelper.isBlockedTrackerUrl("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M"))
        assertFalse(UrlHelper.isBlockedTrackerUrl("https://audio-ak-spotify-com.akamaized.net/audio/123"))
        assertFalse(UrlHelper.isBlockedTrackerUrl("https://accounts.google.com/signin"))
        assertFalse(UrlHelper.isBlockedTrackerUrl("https://clients5.google.com/translate_a/t?client=dict-chrome-ex&q=hi"))
    }
}
