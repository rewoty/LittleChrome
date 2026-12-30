package com.littlechrome.browser.engine

import android.content.Context
import android.content.ContextWrapper
import android.content.pm.ApplicationInfo
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class TorEngineTest {

    @get:Rule
    val tempFolder = TemporaryFolder()

    private class FakeNativeLibContext(
        private val filesRoot: File,
        private val nativeLibDirPath: String,
    ) : ContextWrapper(null) {
        private val appInfo = ApplicationInfo().apply {
            nativeLibraryDir = nativeLibDirPath
        }

        override fun getApplicationContext(): Context = this
        override fun getApplicationInfo(): ApplicationInfo = appInfo
        override fun getFilesDir(): File = filesRoot
        override fun getCacheDir(): File = filesRoot
    }

    @Test
    fun parseCustomBridgesSupportsObfs4SnowflakeWebtunnelAndMeekLite() {
        val raw = """
            # Comments and blank lines should be ignored
            // Slash comment

            Bridge obfs4 37.218.245.14:38224 D9A82D2F9C2F65A18407B1D2B764F130847F8B5D cert=abc iat-mode=0
            SNOWFLAKE 192.0.2.3:80 2B280B23E1107BB62ABFC40DDCC8824814F80A72 url=https://example.org/
            Bridge WebTunnel [2001:db8::1]:443 7B1234567890ABCDEF1234567890ABCDEF123456 url=https://example.com/wt
            meek_lite 192.0.2.20:80 url=https://1603026938.rsc.cdn77.org front=www.phpmyadmin.net utls=HelloRandomizedALPN
            # Duplicate should be deduplicated
            obfs4 37.218.245.14:38224 D9A82D2F9C2F65A18407B1D2B764F130847F8B5D cert=abc iat-mode=0

            # Invalid / direct entries must be rejected
            direct 1.2.3.4:9001 abc
            webtunnel 1.2.3.4:0 FINGERPRINT url=https://example.com/
            meek_lite missing-port url=https://example.com/
            obfs4 1.2.3.4:443
        """.trimIndent()

        val parsed = TorEngine.parseCustomBridges(raw)
        assertEquals(
            listOf(
                "obfs4 37.218.245.14:38224 D9A82D2F9C2F65A18407B1D2B764F130847F8B5D cert=abc iat-mode=0",
                "snowflake 192.0.2.3:80 2B280B23E1107BB62ABFC40DDCC8824814F80A72 url=https://example.org/",
                "webtunnel [2001:db8::1]:443 7B1234567890ABCDEF1234567890ABCDEF123456 url=https://example.com/wt",
                "meek_lite 192.0.2.20:80 url=https://1603026938.rsc.cdn77.org front=www.phpmyadmin.net utls=HelloRandomizedALPN",
            ),
            parsed,
        )
    }

    @Test
    fun parseCustomBridgesHandlesUtf8BareCrUnicodeWhitespaceAndRejectsSignedPort() {
        val raw =
            "1бвгд obfs4 1.2.3.4:443 FP cert=abc\n" +
                "Bridge 1бвгд:443 FP cert=abc\n" +
                "obfs4 1.2.3.4:+443 FP cert=abc\n" +
                "webtunnel [2001:db8::1]:+443 FP url=https://example.org/wt\n" +
                "obfs4 198.51.100.1:443 FP1 cert=cr1\r" +
                "Bridge\u00A0snowflake\u00A0192.0.2.3:80\u00A0FP2\u00A0fingerprint=FP2\r" +
                "\u00A0webtunnel\u00A0[2001:db8::2]:443\u00A0FP3\u00A0url=https://example.org/wt\r\n"

        val parsed = TorEngine.parseCustomBridges(raw)
        assertEquals(
            listOf(
                "obfs4 198.51.100.1:443 FP1 cert=cr1",
                "snowflake 192.0.2.3:80 FP2 fingerprint=FP2",
                "webtunnel [2001:db8::2]:443 FP3 url=https://example.org/wt",
            ),
            parsed,
        )
    }

    @Test
    fun buildTransportPlanEnforcesBridgesOnly() {
        assertEquals(emptyList<String>(), TorEngine.buildTransportPlan("obfs4", hasLyrebird = false, hasCustomBridges = true))
        assertEquals(emptyList<String>(), TorEngine.buildTransportPlan("snowflake", hasLyrebird = false, hasCustomBridges = false))
        assertEquals(
            listOf(TorEngine.TRANSPORT_OBFS4, TorEngine.TRANSPORT_SNOWFLAKE),
            TorEngine.buildTransportPlan("direct", hasLyrebird = true, hasCustomBridges = false),
        )
        assertEquals(
            listOf(TorEngine.TRANSPORT_CUSTOM, TorEngine.TRANSPORT_SNOWFLAKE, TorEngine.TRANSPORT_OBFS4),
            TorEngine.buildTransportPlan(TorEngine.TRANSPORT_SNOWFLAKE, hasLyrebird = true, hasCustomBridges = true),
        )
    }

    @Test
    fun buildBridgeTorCommandArgsRequiresLyrebirdAndBridges() {
        assertNull(
            TorEngine.buildBridgeTorCommandArgs(
                torPath = "/lib/libtor.so",
                lyrebirdPath = "",
                dataDirPath = "/data/tor",
                socksPort = 9150,
                bridges = listOf("obfs4 1.2.3.4:443 FP cert=abc"),
            )
        )
        assertNull(
            TorEngine.buildBridgeTorCommandArgs(
                torPath = "/lib/libtor.so",
                lyrebirdPath = "/lib/liblyrebird.so",
                dataDirPath = "/data/tor",
                socksPort = 9150,
                bridges = emptyList(),
            )
        )

        val cmd = TorEngine.buildBridgeTorCommandArgs(
            torPath = "/lib/libtor.so",
            lyrebirdPath = "/lib/liblyrebird.so",
            dataDirPath = "/data/tor",
            socksPort = 9150,
            bridges = listOf(
                "webtunnel 192.0.2.3:443 FP url=https://example.com/wt",
                "meek_lite 192.0.2.20:80 url=https://cdn.example/ front=example.org",
            ),
            geoipPath = "/assets/tor/geoip",
            geoip6Path = "/assets/tor/geoip6",
        )
        assertNotNull(cmd)
        cmd!!
        assertTrue(cmd.contains("--UseBridges"))
        val useBridgesIdx = cmd.indexOf("--UseBridges")
        assertEquals("1", cmd[useBridgesIdx + 1])

        val ptIdx = cmd.indexOf("--ClientTransportPlugin")
        assertTrue(ptIdx >= 0)
        val ptArg = cmd[ptIdx + 1]
        assertTrue(ptArg.contains("obfs4"))
        assertTrue(ptArg.contains("snowflake"))
        assertTrue(ptArg.contains("meek_lite"))
        assertTrue(ptArg.contains("webtunnel"))
        assertTrue(ptArg.endsWith("exec /lib/liblyrebird.so"))

        assertTrue(cmd.contains("--GeoIPFile"))
        assertTrue(cmd.contains("--GeoIPv6File"))
        assertEquals(2, cmd.count { it == "--Bridge" })
    }

    @Test
    fun isAvailableRequiresBothTorAndLyrebirdBinaries() {
        val filesDir = tempFolder.newFolder("files")
        val libDir = tempFolder.newFolder("jni")
        val ctx = FakeNativeLibContext(filesDir, libDir.absolutePath)
        val engine = TorEngine(ctx)

        assertFalse("Missing both binaries -> unavailable", engine.isAvailable())

        File(libDir, "libtor.so").writeText("stub-tor")
        assertFalse("Missing liblyrebird.so -> unavailable (bridges-only)", engine.isAvailable())

        File(libDir, "liblyrebird.so").writeText("stub-lyrebird")
        assertTrue("Both libtor.so and liblyrebird.so present -> available", engine.isAvailable())
    }

    @Test
    fun ptConfigAssetIsValidAndAllBridgesParseCleanly() {
        val ptConfig = resolveProjectFile("src/main/assets/tor/pt_config.json")
        assertTrue("pt_config.json must exist at ${ptConfig.path}", ptConfig.isFile)

        val text = ptConfig.readText(Charsets.UTF_8)
        val root = JSONObject(text)
        assertEquals("obfs4", root.optString("recommendedDefault"))

        val transports = root.optJSONObject("pluggableTransports")
        assertNotNull(transports)
        assertTrue(transports!!.optString("lyrebird").contains("obfs4"))
        assertTrue(transports.optString("lyrebird").contains("webtunnel"))
        assertTrue(transports.optString("lyrebird").contains("meek_lite"))
        assertTrue(transports.optString("snowflake").contains("snowflake"))

        val obfs4 = TorEngine.parseBridgesFromJson(text, "obfs4")
        val snowflake = TorEngine.parseBridgesFromJson(text, "snowflake")
        val meek = TorEngine.parseBridgesFromJson(text, "meek")

        assertTrue("pt_config.json must define obfs4 bridges", obfs4.isNotEmpty())
        assertTrue("pt_config.json must define snowflake bridges", snowflake.isNotEmpty())
        assertTrue("pt_config.json must define meek bridges", meek.isNotEmpty())

        for (line in obfs4 + snowflake + meek) {
            assertEquals(
                "Bridge line in pt_config.json must parse cleanly: $line",
                1,
                TorEngine.parseCustomBridges(line).size,
            )
        }
    }

    private fun resolveProjectFile(relativeToAppModule: String): File {
        val candidates = listOf(
            File(relativeToAppModule),
            File("app", relativeToAppModule),
            File("android/app", relativeToAppModule),
        )
        return candidates.firstOrNull { it.exists() } ?: candidates.first()
    }
}
