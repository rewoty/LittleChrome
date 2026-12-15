package com.littlechrome.browser.engine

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

        assertEquals(
            listOf(TorEngine.TRANSPORT_DIRECT, TorEngine.TRANSPORT_OBFS4, TorEngine.TRANSPORT_SNOWFLAKE),
            TorEngine.buildTransportPlan(TorEngine.TRANSPORT_DIRECT, hasLyrebird = true),
        )
        assertEquals(
            listOf(TorEngine.TRANSPORT_OBFS4, TorEngine.TRANSPORT_SNOWFLAKE, TorEngine.TRANSPORT_DIRECT),
            TorEngine.buildTransportPlan(TorEngine.TRANSPORT_OBFS4, hasLyrebird = true),
        )
        assertEquals(
            listOf(TorEngine.TRANSPORT_DIRECT),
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
}
