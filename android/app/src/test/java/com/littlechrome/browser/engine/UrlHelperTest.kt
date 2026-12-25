package com.littlechrome.browser.engine

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UrlHelperTest {

    @Test
    fun torSearchRoutesToDuckDuckGoInNormalAndPrivateModes() {
        val normalTor = UrlHelper.normalizeInputToUrl(
            rawInput = "privacy news",
            searchEngine = BrowserSettingsState.SEARCH_TOR,
            isPrivate = false,
        )
        assertEquals("https://duckduckgo.com/?q=privacy+news", normalTor)

        val privateTor = UrlHelper.normalizeInputToUrl(
            rawInput = "privacy news",
            searchEngine = BrowserSettingsState.SEARCH_TOR,
            isPrivate = true,
        )
        assertEquals("https://duckduckgo.com/?q=privacy+news", privateTor)
    }

    @Test
    fun distinguishesSearchQueriesFromDirectUrls() {
        assertTrue(UrlHelper.isSearchQueryInput("privacy news"))
        assertTrue(UrlHelper.isSearchQueryInput("weather"))
        assertFalse(UrlHelper.isSearchQueryInput("example.com"))
        assertFalse(UrlHelper.isSearchQueryInput("https://duckduckgo.com/?q=test"))
        assertFalse(UrlHelper.isSearchQueryInput("127.0.0.1:8765"))
        assertFalse(UrlHelper.isSearchQueryInput("   "))
    }

    @Test
    fun torEngineParsesBootstrapTlsBlocksAndBridges() {
        assertEquals(
            45,
            TorEngine.parseBootstrapPct(
                "Dec 15 12:00:00.000 [notice] Bootstrapped 45% (requesting_descriptors): Asking for relay descriptors"
            ),
        )
        assertEquals(100, TorEngine.parseBootstrapPct("[notice] Bootstrapped 100% (done): Done"))
        assertNull(TorEngine.parseBootstrapPct("[notice] Opening Socks listener on 127.0.0.1:9150"))

        assertTrue(TorEngine.isTlsOrDpiBlockLine("[warn] Problem bootstrapping. Stuck at 10% (conn_done): TLS_ERROR"))
        assertTrue(TorEngine.isTlsOrDpiBlockLine("[notice] Bootstrapped 10% (conn_done): handshaking (TLS) with a relay"))
        assertTrue(TorEngine.isTlsOrDpiBlockLine("[warn] unexpected eof while reading"))
        assertFalse(TorEngine.isTlsOrDpiBlockLine("[notice] Bootstrapped 85% (finishing): Finishing handshake"))

        // Bridges-only mode: legacy "direct" auto-migrates to obfs4 -> snowflake
        assertEquals(
            listOf(TorEngine.TRANSPORT_OBFS4, TorEngine.TRANSPORT_SNOWFLAKE),
            TorEngine.buildTransportPlan("direct", hasLyrebird = true),
        )
        assertEquals(
            listOf(TorEngine.TRANSPORT_OBFS4, TorEngine.TRANSPORT_SNOWFLAKE),
            TorEngine.buildTransportPlan(TorEngine.TRANSPORT_OBFS4, hasLyrebird = true),
        )
        assertEquals(
            listOf(TorEngine.TRANSPORT_SNOWFLAKE, TorEngine.TRANSPORT_OBFS4),
            TorEngine.buildTransportPlan(TorEngine.TRANSPORT_SNOWFLAKE, hasLyrebird = true),
        )
        assertEquals(
            listOf(TorEngine.TRANSPORT_CUSTOM, TorEngine.TRANSPORT_OBFS4, TorEngine.TRANSPORT_SNOWFLAKE),
            TorEngine.buildTransportPlan(
                TorEngine.TRANSPORT_OBFS4,
                hasLyrebird = true,
                hasCustomBridges = true,
            ),
        )
        assertEquals(
            emptyList<String>(),
            TorEngine.buildTransportPlan(TorEngine.TRANSPORT_OBFS4, hasLyrebird = false),
        )

        val sampleJson = """
            {
              "bridges": {
                "obfs4": ["obfs4 1.2.3.4:443 FINGERPRINT cert=abc iat-mode=0"],
                "snowflake": ["snowflake 192.0.2.3:80 FP"]
              }
            }
        """.trimIndent()
        assertEquals(
            listOf("obfs4 1.2.3.4:443 FINGERPRINT cert=abc iat-mode=0"),
            TorEngine.parseBridgesFromJson(sampleJson, TorEngine.TRANSPORT_OBFS4),
        )
        assertEquals(
            listOf("snowflake 192.0.2.3:80 FP"),
            TorEngine.parseBridgesFromJson(sampleJson, TorEngine.TRANSPORT_SNOWFLAKE),
        )
    }

    @Test
    fun torEngineParsesCustomBridgesCleanly() {
        val raw = """
            # Fresh bridges from @GetBridgesBot

            Bridge obfs4 1.2.3.4:443 AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA cert=xyz iat-mode=0
            OBFS4   5.6.7.8:9001 BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB cert=123 iat-mode=1
            Bridge snowflake 192.0.2.3:80 CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC url=https://example.org/
            // comment ignored
            invalid line
            obfs4 incomplete
            Bridge obfs4 1.2.3.4:443 AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA cert=xyz iat-mode=0
        """.trimIndent()

        val parsed = TorEngine.parseCustomBridges(raw)
        assertEquals(
            listOf(
                "obfs4 1.2.3.4:443 AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA cert=xyz iat-mode=0",
                "obfs4 5.6.7.8:9001 BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB cert=123 iat-mode=1",
                "snowflake 192.0.2.3:80 CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC url=https://example.org/",
            ),
            parsed,
        )
        assertEquals(emptyList<String>(), TorEngine.parseCustomBridges("   \n# only comment"))
    }

    @Test
    fun appUpdaterComparesSemverAndFindsArm64Apk() {
        assertTrue(AppUpdater.compareSemver("v1.1.8", "1.1.7") > 0)
        assertTrue(AppUpdater.compareSemver("1.1.10", "1.1.7") > 0)
        assertTrue(AppUpdater.compareSemver("1.2.0", "1.1.9") > 0)
        assertTrue(AppUpdater.compareSemver("2.0.0", "1.9.9") > 0)
        assertEquals(0, AppUpdater.compareSemver("v1.1.7", "1.1.7"))
        assertEquals(0, AppUpdater.compareSemver("1.1.7", "1.1.7-debug"))
        assertTrue(AppUpdater.compareSemver("1.1.6", "1.1.7") < 0)

        val releaseJson = JSONObject(
            """
            {
              "tag_name": "v1.1.8",
              "assets": [
                {"name": "LittleChrome-Setup-1.1.8.exe", "browser_download_url": "https://example.com/setup.exe"},
                {"name": "LittleChrome-android-arm64.apk", "browser_download_url": "https://example.com/LittleChrome-android-arm64.apk"}
              ]
            }
            """.trimIndent()
        )
        assertEquals(
            "https://example.com/LittleChrome-android-arm64.apk",
            AppUpdater.findAndroidApkUrl(releaseJson),
        )
    }

    @Test
    fun browserSettingsDefaultsAndIntervalHelpers() {
        val defaults = BrowserSettingsState()
        assertTrue(defaults.httpsOnlyMode)
        assertEquals(120, defaults.tabSleepIdleSeconds)
        assertEquals(2, defaults.tabSleepIdleMinutes)
        assertFalse(defaults.torUseCustomBridges)
        assertEquals("", defaults.torCustomBridges)
        assertEquals(30 to "sec", BrowserSettingsState.splitIntervalToUnit(30))
        assertEquals(5 to "min", BrowserSettingsState.splitIntervalToUnit(300))
        assertEquals(2 to "hour", BrowserSettingsState.splitIntervalToUnit(7200))
        assertEquals("30 сек", BrowserSettingsState.formatIntervalRu(30))
        assertEquals("2 мин", BrowserSettingsState.formatIntervalRu(120))
        assertEquals("1 ч", BrowserSettingsState.formatIntervalRu(3600))
    }

    @Test
    fun homeUrlHostAndTitleHelpersBehaveConsistently() {
        assertTrue(UrlHelper.isHomeUrl(null))
        assertTrue(UrlHelper.isHomeUrl(""))
        assertTrue(UrlHelper.isHomeUrl(UrlHelper.HOME_URL))
        assertTrue(UrlHelper.isHomeUrl("about:blank"))
        assertFalse(UrlHelper.isHomeUrl("https://lens.google.com/search?p=abc"))

        assertEquals("lens.google.com", UrlHelper.extractHost("https://lens.google.com/search?p=abc"))
        assertEquals("example.org", UrlHelper.extractHost("https://www.example.org/test"))
        assertEquals("Новая вкладка", UrlHelper.displayTitleFor(UrlHelper.HOME_URL, "Ignored"))
        assertEquals("Example", UrlHelper.displayTitleFor("https://example.org", "  Example  "))
        assertEquals("example.org", UrlHelper.displayTitleFor("https://www.example.org", null))
    }
}
