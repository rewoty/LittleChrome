package com.littlechrome.browser.engine

import android.app.SearchManager
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.SharedPreferences
import com.littlechrome.browser.IntentRouteTarget
import com.littlechrome.browser.IntentRouterActivity
import com.littlechrome.browser.vault.VaultManager
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.w3c.dom.Element
import java.io.File
import java.util.concurrent.atomic.AtomicInteger
import javax.xml.parsers.DocumentBuilderFactory

class BrowserRoutingAndMemoryTest {

    @get:Rule
    val tempFolder = TemporaryFolder()

    private class InMemorySharedPreferences : SharedPreferences {
        private val map = HashMap<String, Any?>()
        override fun getAll(): MutableMap<String, *> = HashMap(map)
        override fun getString(key: String?, defValue: String?): String? =
            (map[key] as? String) ?: defValue
        @Suppress("UNCHECKED_CAST")
        override fun getStringSet(key: String?, defValues: MutableSet<String>?): MutableSet<String>? =
            (map[key] as? Set<String>)?.toMutableSet() ?: defValues
        override fun getInt(key: String?, defValue: Int): Int = (map[key] as? Int) ?: defValue
        override fun getLong(key: String?, defValue: Long): Long = (map[key] as? Long) ?: defValue
        override fun getFloat(key: String?, defValue: Float): Float = (map[key] as? Float) ?: defValue
        override fun getBoolean(key: String?, defValue: Boolean): Boolean = (map[key] as? Boolean) ?: defValue
        override fun contains(key: String?): Boolean = key != null && map.containsKey(key)
        override fun edit(): SharedPreferences.Editor = object : SharedPreferences.Editor {
            private val pending = HashMap<String, Any?>()
            private var clearAll = false
            override fun putString(key: String?, value: String?) = apply { if (key != null) pending[key] = value }
            override fun putStringSet(key: String?, values: MutableSet<String>?) =
                apply { if (key != null) pending[key] = values?.toSet() }
            override fun putInt(key: String?, value: Int) = apply { if (key != null) pending[key] = value }
            override fun putLong(key: String?, value: Long) = apply { if (key != null) pending[key] = value }
            override fun putFloat(key: String?, value: Float) = apply { if (key != null) pending[key] = value }
            override fun putBoolean(key: String?, value: Boolean) = apply { if (key != null) pending[key] = value }
            override fun remove(key: String?) = apply { if (key != null) pending[key] = null }
            override fun clear() = apply { clearAll = true }
            override fun commit(): Boolean { apply(); return true }
            override fun apply() {
                if (clearAll) map.clear()
                for ((k, v) in pending) {
                    if (v == null) map.remove(k) else map[k] = v
                }
            }
        }
        override fun registerOnSharedPreferenceChangeListener(listener: SharedPreferences.OnSharedPreferenceChangeListener?) {}
        override fun unregisterOnSharedPreferenceChangeListener(listener: SharedPreferences.OnSharedPreferenceChangeListener?) {}
    }

    private class FakeAppContext(private val rootDir: File) : ContextWrapper(null) {
        private val prefs = InMemorySharedPreferences()
        override fun getApplicationContext(): Context = this
        override fun getFilesDir(): File = rootDir
        override fun getCacheDir(): File = rootDir
        override fun getSharedPreferences(name: String?, mode: Int): SharedPreferences = prefs
        override fun getPackageName(): String = "com.littlechrome.browser"
    }

    private class FakeIntent(
        private val actionValue: String? = null,
        private val dataValue: String? = null,
        private val stringExtras: Map<String, String> = emptyMap(),
        private val presentExtras: Set<String> = emptySet(),
    ) : Intent() {
        override fun getAction(): String? = actionValue
        override fun getDataString(): String? = dataValue
        override fun hasExtra(name: String?): Boolean =
            name != null && (presentExtras.contains(name) || stringExtras.containsKey(name))
        override fun getStringExtra(name: String?): String? =
            if (name != null) stringExtras[name] else null
    }

    @Before
    fun resetStaticFlagsBefore() {
        MemoryMonitor.resetWebViewLoadedForTest()
    }

    @After
    fun resetStaticFlagsAfter() {
        MemoryMonitor.resetWebViewLoadedForTest()
    }

    // --- R4: External Link & Custom Tabs Routing ---

    @Test
    fun customTabSessionDetectionAndRouteResolution() {
        assertFalse(IntentRouterActivity.isCustomTabSessionIntent(null))
        assertEquals(IntentRouteTarget.IGNORE, IntentRouterActivity.resolveRouteTarget(null))

        val regularView = FakeIntent(
            actionValue = Intent.ACTION_VIEW,
            dataValue = "https://example.com/article",
        )
        assertFalse(IntentRouterActivity.isCustomTabSessionIntent(regularView))
        assertEquals(IntentRouteTarget.MAIN_BROWSER, IntentRouterActivity.resolveRouteTarget(regularView))
        assertEquals("https://example.com/article", IntentRouterActivity.extractNavigableUrl(regularView))

        val customTabHttps = FakeIntent(
            actionValue = Intent.ACTION_VIEW,
            dataValue = "https://t.me/s/littlechrome",
            presentExtras = setOf(IntentRouterActivity.EXTRA_CUSTOM_TABS_SESSION),
        )
        assertTrue(IntentRouterActivity.isCustomTabSessionIntent(customTabHttps))
        assertEquals(IntentRouteTarget.CUSTOM_TAB, IntentRouterActivity.resolveRouteTarget(customTabHttps))

        val customTabHttp = FakeIntent(
            actionValue = Intent.ACTION_VIEW,
            dataValue = "http://example.org/login",
            presentExtras = setOf(IntentRouterActivity.EXTRA_CUSTOM_TABS_SESSION),
        )
        assertEquals(IntentRouteTarget.CUSTOM_TAB, IntentRouterActivity.resolveRouteTarget(customTabHttp))

        // Non-http(s) schemes must never route to CustomTabActivity
        val customTabFile = FakeIntent(
            actionValue = Intent.ACTION_VIEW,
            dataValue = "file:///data/local/tmp/test.html",
            presentExtras = setOf(IntentRouterActivity.EXTRA_CUSTOM_TABS_SESSION),
        )
        assertFalse(IntentRouterActivity.isHttpOrHttpsUrl("file:///data/local/tmp/test.html"))
        assertFalse(IntentRouterActivity.isHttpOrHttpsUrl("javascript:alert(1)"))
        assertEquals(IntentRouteTarget.MAIN_BROWSER, IntentRouterActivity.resolveRouteTarget(customTabFile))

        val blankView = FakeIntent(actionValue = Intent.ACTION_VIEW, dataValue = "   ")
        assertEquals(IntentRouteTarget.IGNORE, IntentRouterActivity.resolveRouteTarget(blankView))
    }

    @Test
    fun webSearchIntentExtractionAndUrlNormalization() {
        val searchByManagerQuery = FakeIntent(
            actionValue = Intent.ACTION_WEB_SEARCH,
            stringExtras = mapOf(SearchManager.QUERY to "littlechrome android"),
        )
        assertEquals(IntentRouteTarget.MAIN_BROWSER, IntentRouterActivity.resolveRouteTarget(searchByManagerQuery))
        assertEquals("littlechrome android", IntentRouterActivity.extractSearchQuery(searchByManagerQuery))
        val googleUrl = IntentRouterActivity.extractNavigableUrl(
            searchByManagerQuery,
            searchEngine = BrowserSettingsState.SEARCH_GOOGLE,
        )
        assertNotNull(googleUrl)
        assertTrue(googleUrl!!.startsWith("https://www.google.com/search?q="))

        val searchByRawQuery = FakeIntent(
            actionValue = Intent.ACTION_WEB_SEARCH,
            stringExtras = mapOf("query" to "privacy browser"),
        )
        assertEquals("privacy browser", IntentRouterActivity.extractSearchQuery(searchByRawQuery))
        val ddgUrl = IntentRouterActivity.extractNavigableUrl(
            searchByRawQuery,
            searchEngine = BrowserSettingsState.SEARCH_DUCKDUCKGO,
        )
        assertNotNull(ddgUrl)
        assertTrue(ddgUrl!!.startsWith("https://duckduckgo.com/?q="))

        val emptySearch = FakeIntent(actionValue = Intent.ACTION_WEB_SEARCH, stringExtras = emptyMap())
        assertEquals(IntentRouteTarget.IGNORE, IntentRouterActivity.resolveRouteTarget(emptySearch))
        assertNull(IntentRouterActivity.extractNavigableUrl(emptySearch))
    }

    @Test
    fun manifestDeclaresDefaultBrowserRouterIsolatedCustomTabAndService() {
        val manifestFile = resolveProjectFile("src/main/AndroidManifest.xml")
        assertTrue("AndroidManifest.xml not found from working directory", manifestFile.isFile)

        val doc = DocumentBuilderFactory.newInstance().apply {
            isNamespaceAware = true
        }.newDocumentBuilder().parse(manifestFile)
        doc.documentElement.normalize()

        val activities = elementsByTag(doc, "activity")
        val services = elementsByTag(doc, "service")

        val mainAct = activities.firstOrNull { attr(it, "name") == ".MainActivity" }
        assertNotNull("MainActivity missing", mainAct)
        assertEquals("true", attr(mainAct!!, "exported"))
        assertEquals("singleTask", attr(mainAct, "launchMode"))
        val mainFilters = childElements(mainAct, "intent-filter")
        assertTrue(
            "MainActivity must declare ACTION_MAIN + CATEGORY_APP_BROWSER for ROLE_BROWSER",
            mainFilters.any { f ->
                childAttrs(f, "action", "name").contains("android.intent.action.MAIN") &&
                    childAttrs(f, "category", "name").contains("android.intent.category.APP_BROWSER")
            }
        )

        val routerAct = activities.firstOrNull { attr(it, "name") == ".IntentRouterActivity" }
        assertNotNull("IntentRouterActivity missing", routerAct)
        assertEquals("true", attr(routerAct!!, "exported"))
        assertEquals("true", attr(routerAct, "excludeFromRecents"))
        assertEquals("", attr(routerAct, "taskAffinity"))
        assertEquals("@android:style/Theme.NoDisplay", attr(routerAct, "theme"))

        val routerFilters = childElements(routerAct, "intent-filter")
        // Scheme-only http/https VIEW filter
        assertTrue(
            "IntentRouterActivity missing scheme-only VIEW http/https filter",
            routerFilters.any { f ->
                childAttrs(f, "action", "name").contains("android.intent.action.VIEW") &&
                    childAttrs(f, "data", "scheme").containsAll(listOf("http", "https")) &&
                    childAttrs(f, "data", "mimeType").isEmpty()
            }
        )
        // Explicit HTML/XHTML/text MIME VIEW filter
        assertTrue(
            "IntentRouterActivity missing HTML/text MIME VIEW filter",
            routerFilters.any { f ->
                childAttrs(f, "action", "name").contains("android.intent.action.VIEW") &&
                    childAttrs(f, "data", "scheme").containsAll(listOf("http", "https")) &&
                    childAttrs(f, "data", "mimeType").containsAll(
                        listOf("text/html", "text/plain", "application/xhtml+xml", "application/vnd.wap.xhtml+xml")
                    )
            }
        )
        // WEB_SEARCH filter
        assertTrue(
            "IntentRouterActivity missing ACTION_WEB_SEARCH filter",
            routerFilters.any { f ->
                childAttrs(f, "action", "name").contains("android.intent.action.WEB_SEARCH")
            }
        )

        val customTabAct = activities.firstOrNull { attr(it, "name") == ".CustomTabActivity" }
        assertNotNull("CustomTabActivity missing", customTabAct)
        assertEquals("false", attr(customTabAct!!, "exported"))
        assertEquals(":customtab", attr(customTabAct, "process"))

        val ctService = services.firstOrNull { attr(it, "name") == ".engine.LittleChromeCustomTabsService" }
        assertNotNull("LittleChromeCustomTabsService missing", ctService)
        assertEquals("true", attr(ctService!!, "exported"))
        assertEquals("true", attr(ctService, "enabled"))
        val svcFilters = childElements(ctService, "intent-filter")
        assertTrue(
            "LittleChromeCustomTabsService missing CustomTabsService action",
            svcFilters.any { f ->
                childAttrs(f, "action", "name").contains("android.support.customtabs.action.CustomTabsService")
            }
        )
    }

    @Test
    fun customTabsServiceWarmupDoesNotLoadWebViewInMainProcess() {
        val service = LittleChromeCustomTabsService()
        assertFalse(MemoryMonitor.hasLoadedWebView)
        val warmupMethod = LittleChromeCustomTabsService::class.java
            .getDeclaredMethod("warmup", Long::class.javaPrimitiveType)
        warmupMethod.isAccessible = true
        val warmed = warmupMethod.invoke(service, 0L) as Boolean
        assertTrue(warmed)
        assertFalse("CustomTabsService.warmup must not load WebView/Chromium", MemoryMonitor.hasLoadedWebView)
    }

    // --- R5: In-App DoH DNS Presets & No System Private DNS Redirect ---

    @Test
    fun browserSettingsResolvesInAppDohPresetsAndCustomUrls() {
        val cf = BrowserSettingsState.resolveDns(BrowserSettingsState.DNS_CLOUDFLARE)
        assertEquals("cloudflare", cf.id)
        assertEquals("https://mozilla.cloudflare-dns.com/dns-query", cf.dohUri)
        assertEquals("1.1.1.1", cf.bootstrapAddr)

        val gg = BrowserSettingsState.resolveDns(BrowserSettingsState.DNS_GOOGLE)
        assertEquals("google", gg.id)
        assertEquals("https://dns.google/dns-query", gg.dohUri)
        assertEquals("8.8.8.8", gg.bootstrapAddr)

        val od = BrowserSettingsState.resolveDns(BrowserSettingsState.DNS_OPENDNS)
        assertEquals("opendns", od.id)
        assertEquals("https://doh.opendns.com/dns-query", od.dohUri)
        assertEquals("208.67.222.222", od.bootstrapAddr)

        val sys = BrowserSettingsState.resolveDns(BrowserSettingsState.DNS_SYSTEM)
        assertEquals("system", sys.id)
        assertEquals("", sys.dohUri)
        assertEquals("", sys.bootstrapAddr)

        val customValid = BrowserSettingsState.resolveDns(
            BrowserSettingsState.DNS_CUSTOM,
            "  https://dns.quad9.net/dns-query  ",
        )
        assertEquals(BrowserSettingsState.DNS_CUSTOM, customValid.id)
        assertEquals("https://dns.quad9.net/dns-query", customValid.dohUri)
        assertEquals("", customValid.bootstrapAddr)

        // Plain HTTP custom DoH URI must be rejected and fall back safely to system DNS
        val customInvalid = BrowserSettingsState.resolveDns(
            BrowserSettingsState.DNS_CUSTOM,
            "http://insecure.example/dns-query",
        )
        assertEquals(BrowserSettingsState.DNS_SYSTEM, customInvalid.id)
    }

    @Test
    fun settingsScreenUsesInAppDohWithoutSystemPrivateDnsRedirect() {
        val settingsUi = resolveProjectFile("src/main/java/com/littlechrome/browser/ui/SettingsScreen.kt")
        assertTrue("SettingsScreen.kt not found from working directory", settingsUi.isFile)
        val source = settingsUi.readText(Charsets.UTF_8)

        assertFalse(
            "SettingsScreen must not redirect to ACTION_INTERNET_CONNECTIVITY Private DNS panel",
            source.contains("ACTION_INTERNET_CONNECTIVITY"),
        )
        assertFalse(
            "SettingsScreen must not redirect to ACTION_WIRELESS_SETTINGS for DNS",
            source.contains("ACTION_WIRELESS_SETTINGS"),
        )
        assertTrue(source.contains("BrowserSettingsState.DNS_PRESETS"))
        assertTrue(source.contains("BrowserSettingsState.DNS_CUSTOM"))
        assertTrue(source.contains("RoleManager.ROLE_BROWSER"))
    }

    // --- R2-Android: Lazy WebView Guard & Proxy Precedence State Machine ---

    @Test
    fun proxyPrecedenceEnforcesTorOverDohOverNoneAndSkipsWhenNoLiveWebView() {
        val cfSettings = BrowserSettingsState(dnsProvider = BrowserSettingsState.DNS_CLOUDFLARE)
        val sysSettings = BrowserSettingsState(dnsProvider = BrowserSettingsState.DNS_SYSTEM)
        val customSettings = BrowserSettingsState(
            dnsProvider = BrowserSettingsState.DNS_CUSTOM,
            customDohUri = "https://dns.quad9.net/dns-query",
        )

        // 1. Tor takes precedence over DoH
        val torWins = MemoryMonitor.resolveDesiredProxyConfig(
            torEnabled = true,
            torHttpPort = 8118,
            settings = cfSettings,
            hasLiveWebView = true,
        )
        assertEquals(ProxyMode.TOR, torWins.mode)
        assertEquals(8118, torWins.torPort)

        // 2. Local tabs (hasLiveWebView = false) must NOT start DoH bridge / WebKit ProxyController
        val localTabNoWebView = MemoryMonitor.resolveDesiredProxyConfig(
            torEnabled = false,
            torHttpPort = 0,
            settings = cfSettings,
            hasLiveWebView = false,
        )
        assertEquals(ProxyMode.NONE, localTabNoWebView.mode)

        // 3. Active WebView with Cloudflare / Custom DoH -> ProxyMode.DOH
        val activeCf = MemoryMonitor.resolveDesiredProxyConfig(
            torEnabled = false,
            torHttpPort = 0,
            settings = cfSettings,
            hasLiveWebView = true,
        )
        assertEquals(ProxyMode.DOH, activeCf.mode)
        assertEquals("https://mozilla.cloudflare-dns.com/dns-query", activeCf.dohUri)
        assertEquals("1.1.1.1", activeCf.dohBootstrapAddr)

        val activeCustom = MemoryMonitor.resolveDesiredProxyConfig(
            torEnabled = false,
            torHttpPort = 0,
            settings = customSettings,
            hasLiveWebView = true,
        )
        assertEquals(ProxyMode.DOH, activeCustom.mode)
        assertEquals("https://dns.quad9.net/dns-query", activeCustom.dohUri)
        assertEquals("", activeCustom.dohBootstrapAddr)

        // 4. Active WebView with System DNS -> ProxyMode.NONE
        val activeSystem = MemoryMonitor.resolveDesiredProxyConfig(
            torEnabled = false,
            torHttpPort = 0,
            settings = sysSettings,
            hasLiveWebView = true,
        )
        assertEquals(ProxyMode.NONE, activeSystem.mode)
    }

    @Test
    fun memoryMonitorSystemModeAndHomeTabContractAvoidLoadingWebView() {
        val monitor = MemoryMonitor(ContextWrapper(null))
        assertFalse(monitor.hasLoadedWebView)
        assertEquals(ProxyMode.NONE, monitor.appliedProxyMode.value)

        // Applying NONE/system or local-tab state while WebView is unloaded must remain a no-op
        val ok = monitor.applyProxyState(
            torEnabled = false,
            torHttpPort = 0,
            settings = BrowserSettingsState(dnsProvider = BrowserSettingsState.DNS_CLOUDFLARE),
            hasLiveWebView = false,
        )
        assertTrue(ok)
        assertEquals(ProxyMode.NONE, monitor.appliedProxyMode.value)
        assertFalse("Applying local-tab proxy state must not mark WebView loaded", monitor.hasLoadedWebView)

        val homeTab = BrowserTab()
        assertTrue(homeTab.isHome)
        assertEquals(UrlHelper.HOME_URL, homeTab.url)

        val webTab = BrowserTab(url = "https://example.com")
        assertFalse(webTab.isHome)
    }

    @Test
    fun tabManagerLocalHomeTabsHibernationAndClearNeverLoadWebView() {
        val dir = tempFolder.newFolder("tab-mgr-local")
        val ctx = FakeAppContext(dir)
        val settings = BrowserSettings(ctx)
        val store = TabStateStore(dir)

        // Persist a Home active tab + a background web tab
        store.flushNow(
            listOf(
                BrowserTab(id = "home-1", url = UrlHelper.HOME_URL, title = "Новая вкладка"),
                BrowserTab(id = "bg-web", url = "https://example.org", title = "Example"),
            ),
            activeTabId = "home-1",
        )

        val liveCallbacks = AtomicInteger(0)
        val mgr = TabManager(
            context = ctx,
            settings = settings,
            vaultManagerProvider = { VaultManager(ctx) },
            translator = WebViewTranslator(settings),
            tabStateStore = store,
            onLiveWebViewsChanged = { liveCallbacks.incrementAndGet() },
        )

        // Initial Home restore + activateInitialTabIfNeeded must NOT load WebView
        assertFalse(mgr.hasAnyLiveWebView)
        assertNull(mgr.state.value.activeWebView)
        assertTrue(mgr.state.value.tabs.first { it.id == "bg-web" }.isHibernated)
        mgr.activateInitialTabIfNeeded()
        assertFalse(MemoryMonitor.hasLoadedWebView)
        assertFalse(mgr.hasAnyLiveWebView)

        // Opening another Home tab keeps zero live WebViews
        val home2 = mgr.openNewTab(url = UrlHelper.HOME_URL, switchTo = true)
        assertEquals(home2, mgr.state.value.activeTabId)
        assertFalse(mgr.hasAnyLiveWebView)
        assertNull(mgr.state.value.activeWebView)
        assertFalse(MemoryMonitor.hasLoadedWebView)
        assertTrue(liveCallbacks.get() >= 1)

        // goHome() & clearAllTabs() never touch WebKit singletons when WebView was never loaded
        mgr.goHome()
        assertFalse(mgr.hasAnyLiveWebView)
        assertFalse(MemoryMonitor.hasLoadedWebView)

        mgr.clearAllTabs()
        assertEquals(1, mgr.state.value.tabs.size)
        assertTrue(mgr.state.value.activeTab?.isHome == true)
        assertFalse(mgr.hasAnyLiveWebView)
        assertFalse(MemoryMonitor.hasLoadedWebView)
    }

    @Test
    fun safeExternalViewUriBlocksJavascriptAndNonPdfLocalContent() {
        assertTrue(IntentRouterActivity.isSafeExternalViewUri("https://example.com/page"))
        assertTrue(IntentRouterActivity.isSafeExternalViewUri("http://example.com/page"))
        assertTrue(IntentRouterActivity.isSafeExternalViewUri("intent://host/#Intent;scheme=https;end"))
        assertTrue(IntentRouterActivity.isSafeExternalViewUri("content://org.example.files/report.pdf"))
        assertTrue(IntentRouterActivity.isSafeExternalViewUri("content://org.example.files/doc/42", "application/pdf"))
        assertTrue(IntentRouterActivity.isSafeExternalViewUri("file:///sdcard/Download/manual.pdf"))
        assertTrue(IntentRouterActivity.isSafeExternalViewUri("file:///sdcard/Download/blob", "application/pdf"))

        assertFalse(IntentRouterActivity.isSafeExternalViewUri("javascript:alert(1)"))
        assertFalse(IntentRouterActivity.isSafeExternalViewUri("data:text/html,<h1>x</h1>"))
        assertFalse(IntentRouterActivity.isSafeExternalViewUri("file:///etc/hosts"))
        assertFalse(IntentRouterActivity.isSafeExternalViewUri("file:///data/user/0/app/shared_prefs/a.xml", "text/xml"))
        assertFalse(IntentRouterActivity.isSafeExternalViewUri("content://com.example.secret/row/1"))
        assertFalse(IntentRouterActivity.isSafeExternalViewUri("content://com.example.secret/row/1", "text/html"))
        assertFalse(IntentRouterActivity.isSafeExternalViewUri(""))
        assertFalse(IntentRouterActivity.isSafeExternalViewUri("   "))
        assertFalse(IntentRouterActivity.isSafeExternalViewUri(null))
    }

    @Test
    fun memoryMonitorCrossThreadTorPrecedenceAndDohClearStateMachine() {
        val dir = tempFolder.newFolder("mem-mon-proxy")
        val ctx = FakeAppContext(dir)
        val monitor = MemoryMonitor(ctx)
        val cfSettings = BrowserSettingsState(dnsProvider = BrowserSettingsState.DNS_CLOUDFLARE)
        val sysSettings = BrowserSettingsState(dnsProvider = BrowserSettingsState.DNS_SYSTEM)

        try {
            // 1. Tor override enabled from Tor thread must suppress DoH bridge startup when DNS runtime
            //    is concurrently re-evaluated with torEnabled=false before TorEngine status propagates.
            monitor.applyTorProxy(enabled = true, httpPort = 18118)
            val t = Thread {
                monitor.applyDnsRuntime(
                    settings = cfSettings,
                    torEnabled = false,
                    torHttpPort = 0,
                    hasLiveWebView = true,
                )
            }
            t.start()
            t.join(2_000)

            val dohBridgeField = MemoryMonitor::class.java.getDeclaredField("dohBridge")
            dohBridgeField.isAccessible = true
            assertNull("DoH bridge must stay stopped while Tor override is active", dohBridgeField.get(monitor))

            // 2. Disabling Tor override and planning DoH with live WebView starts DoH bridge
            //    and schedules ProxyTransition.Apply (note: on JVM stub WebViewFeature returns false,
            //    so executeProxyTransition rolls back the bridge cleanly; we inspect the planned state
            //    machine directly before execution as well).
            monitor.applyTorProxy(enabled = false, httpPort = 0)
            val planMethod = MemoryMonitor::class.java.getDeclaredMethod(
                "planProxyTransitionLocked",
                Boolean::class.javaPrimitiveType,
                Int::class.javaPrimitiveType,
                BrowserSettingsState::class.java,
                Boolean::class.javaPrimitiveType,
            )
            planMethod.isAccessible = true
            val applyTransition = planMethod.invoke(monitor, false, 0, cfSettings, true)
            assertEquals("Apply", applyTransition.javaClass.simpleName)
            val startedBridge = dohBridgeField.get(monitor) as? DohHttpBridge
            assertNotNull("DoH bridge should start when Tor is off, DNS != SYSTEM, and WebView is live", startedBridge)
            assertTrue(startedBridge!!.isRunning)

            // 3. Rapid DOH -> NONE transition (even while pendingOrAppliedProxyMode or _appliedProxyMode is transitioning)
            //    must stop the DoH bridge and schedule ProxyTransition.Clear when hasEverAppliedProxyOverride=true.
            val everField = MemoryMonitor::class.java.getDeclaredField("hasEverAppliedProxyOverride")
            everField.isAccessible = true
            val everFlag = everField.get(null) as java.util.concurrent.atomic.AtomicBoolean
            everFlag.set(true)
            MemoryMonitor.markWebViewLoaded()

            val clearTransition = planMethod.invoke(monitor, false, 0, sysSettings, true)
            assertEquals(
                "Rapid DOH -> NONE with hasEverAppliedProxyOverride=true must schedule ProxyTransition.Clear",
                "Clear",
                clearTransition.javaClass.simpleName,
            )
            assertNull("DoH bridge must be stopped when planning NONE", dohBridgeField.get(monitor))

            monitor.applyDnsRuntime(
                settings = sysSettings,
                torEnabled = false,
                torHttpPort = 0,
                hasLiveWebView = true,
            )
            assertNull("DoH bridge must stay stopped after switching to DNS_SYSTEM", dohBridgeField.get(monitor))
            assertEquals(0, monitor.appliedDohPort.value)
        } finally {
            monitor.stopDohBridge()
        }
    }

    @Test
    fun customTabProcessSuffixAndPdfViewerCookieGateAreEnforced() {
        val appSrc = resolveProjectFile("src/main/java/com/littlechrome/browser/LittleChromeApp.kt")
            .readText(Charsets.UTF_8)
        assertTrue(
            "LittleChromeApp must isolate WebView data directory strictly for :customtab",
            appSrc.contains("procName.endsWith(\":customtab\")") &&
                appSrc.contains("WebView.setDataDirectorySuffix(\"customtab\")"),
        )

        val pdfSrc = resolveProjectFile("src/main/java/com/littlechrome/browser/ui/PdfViewerScreen.kt")
            .readText(Charsets.UTF_8)
        assertTrue(
            "PdfViewerScreen must gate CookieManager.getInstance() behind MemoryMonitor.hasLoadedWebView",
            pdfSrc.contains("if (MemoryMonitor.hasLoadedWebView)") &&
                pdfSrc.contains("CookieManager.getInstance()"),
        )
    }

    private fun resolveProjectFile(relativeToAppModule: String): File {
        val candidates = listOf(
            File(relativeToAppModule),
            File("app", relativeToAppModule),
            File("android/app", relativeToAppModule),
        )
        return candidates.firstOrNull { it.exists() } ?: candidates.first()
    }

    private fun elementsByTag(doc: org.w3c.dom.Document, tag: String): List<Element> {
        val list = doc.getElementsByTagName(tag)
        return (0 until list.length).mapNotNull { list.item(it) as? Element }
    }

    private fun childElements(parent: Element, tag: String): List<Element> {
        val out = ArrayList<Element>()
        val children = parent.childNodes
        for (i in 0 until children.length) {
            val node = children.item(i)
            if (node is Element && node.tagName == tag) {
                out.add(node)
            }
        }
        return out
    }

    private fun attr(el: Element, localName: String): String {
        val ns = el.getAttributeNS("http://schemas.android.com/apk/res/android", localName)
        if (ns.isNotEmpty() || el.hasAttributeNS("http://schemas.android.com/apk/res/android", localName)) {
            return ns
        }
        return el.getAttribute(localName)
    }

    private fun childAttrs(parent: Element, childTag: String, attrLocalName: String): List<String> =
        childElements(parent, childTag).map { attr(it, attrLocalName) }.filter { it.isNotEmpty() }
}
