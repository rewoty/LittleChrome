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
    }

    @Test
    fun blocksTrackersWithoutBreakingSpotifyOrGoogle() {
        assertTrue(UrlHelper.isBlockedTrackerUrl("https://canvaz.scdn.co/video/123"))
        assertTrue(UrlHelper.isBlockedTrackerUrl("https://adeventtracker.spotify.com/v1/event"))
        assertTrue(UrlHelper.isBlockedTrackerUrl("https://googleads.g.doubleclick.net/pagead/ads"))
        assertTrue(UrlHelper.isBlockedTrackerUrl("https://o1234.ingest.sentry.io/api/1/envelope/"))

        assertFalse(UrlHelper.isBlockedTrackerUrl("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M"))
        assertFalse(UrlHelper.isBlockedTrackerUrl("https://accounts.google.com/signin"))
        assertFalse(UrlHelper.isBlockedTrackerUrl("https://www.google.com/search?q=spotify"))
    }
}
