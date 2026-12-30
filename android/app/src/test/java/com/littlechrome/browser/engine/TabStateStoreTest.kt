package com.littlechrome.browser.engine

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

class TabStateStoreTest {

    @get:Rule
    val tempFolder = TemporaryFolder()

    @Test
    fun flushNowAndLoadRoundTripsTabsAndCleansTmpFile() {
        val dir = tempFolder.newFolder("tabs-roundtrip")
        val store = TabStateStore(dir)

        val tabs = listOf(
            BrowserTab(
                id = "tab-home",
                title = "Новая вкладка",
                url = UrlHelper.HOME_URL,
            ),
            BrowserTab(
                id = "tab-active",
                title = "Example Domain",
                url = "https://example.com/path?q=1",
                isDesktopMode = true,
                isAlwaysActive = true,
                savedStateBlob = """{"history":["https://example.com/path?q=1"]}""",
            ),
            BrowserTab(
                id = "tab-bg-tor",
                title = "DuckDuckGo Onion",
                url = "https://duckduckgo.com/?q=privacy",
                isTorTab = true,
                isPdfHint = true,
                savedStateBlob = """{"history":["https://duckduckgo.com/?q=privacy"]}""",
            ),
        )

        store.flushNow(tabs, activeTabId = "tab-active")

        val stateFile = File(dir, TabStateStore.STATE_FILE_NAME)
        val tmpFile = File(dir, TabStateStore.TMP_FILE_NAME)
        assertTrue(stateFile.isFile)
        assertFalse(tmpFile.exists())

        val loaded = store.load()
        assertNotNull(loaded)
        loaded!!
        assertEquals(TabStateStore.SCHEMA_VERSION, loaded.version)
        assertEquals("tab-active", loaded.activeTabId)
        assertEquals(3, loaded.tabs.size)

        val home = loaded.tabs[0]
        assertEquals("tab-home", home.id)
        assertFalse(home.wasHibernated)
        assertNull(home.sessionState)

        val active = loaded.tabs[1]
        assertEquals("tab-active", active.id)
        assertEquals("Example Domain", active.title)
        assertEquals("https://example.com/path?q=1", active.url)
        assertTrue(active.isDesktopMode)
        assertTrue(active.isAlwaysActive)
        assertFalse(active.wasHibernated)
        assertEquals("""{"history":["https://example.com/path?q=1"]}""", active.sessionState)

        val bg = loaded.tabs[2]
        assertEquals("tab-bg-tor", bg.id)
        assertTrue(bg.isTorTab)
        assertTrue(bg.isPdfHint)
        assertTrue(bg.wasHibernated)
        assertEquals("""{"history":["https://duckduckgo.com/?q=privacy"]}""", bg.sessionState)
    }

    @Test
    fun privateTabsAreNeverSerializedAndActiveTabIdIsRemapped() {
        val dir = tempFolder.newFolder("tabs-privacy")
        val store = TabStateStore(dir)

        val tabs = listOf(
            BrowserTab(id = "pub-1", title = "Public One", url = "https://example.org"),
            BrowserTab(id = "priv-1", title = "Secret Page", url = "https://secret.example", isPrivate = true),
            BrowserTab(id = "pub-2", title = "Public Two", url = "https://mozilla.org"),
            BrowserTab(id = "priv-2", title = "Active Secret", url = "https://private.example", isPrivate = true),
        )

        store.flushNow(tabs, activeTabId = "priv-2")

        val rawJson = File(dir, TabStateStore.STATE_FILE_NAME).readText(Charsets.UTF_8)
        assertFalse(rawJson.contains("priv-1"))
        assertFalse(rawJson.contains("priv-2"))
        assertFalse(rawJson.contains("secret.example"))
        assertFalse(rawJson.contains("private.example"))

        val loaded = store.load()!!
        assertEquals(listOf("pub-1", "pub-2"), loaded.tabs.map { it.id })
        assertEquals("pub-2", loaded.activeTabId)
    }

    @Test
    fun allPrivateTabsSerializeEmptyWithBlankActiveTabId() {
        val dir = tempFolder.newFolder("tabs-all-private")
        val store = TabStateStore(dir)

        val tabs = listOf(
            BrowserTab(id = "priv-only", title = "Private", url = "https://example.com", isPrivate = true),
        )
        store.flushNow(tabs, activeTabId = "priv-only")

        val loaded = store.load()!!
        assertEquals("", loaded.activeTabId)
        assertTrue(loaded.tabs.isEmpty())
    }

    @Test
    fun oversizedSessionStateIsOmittedAndNeverTruncated() {
        val dir = tempFolder.newFolder("tabs-oversized")
        val store = TabStateStore(dir)

        val exactLimitState = "a".repeat(TabStateStore.MAX_SESSION_STATE_LENGTH)
        val oversizedState = "b".repeat(TabStateStore.MAX_SESSION_STATE_LENGTH + 1)

        val tabs = listOf(
            BrowserTab(
                id = "tab-exact",
                title = "Exact",
                url = "https://exact.example",
                savedStateBlob = exactLimitState,
            ),
            BrowserTab(
                id = "tab-over",
                title = "Over",
                url = "https://over.example",
                savedStateBlob = oversizedState,
            ),
        )

        store.flushNow(tabs, activeTabId = "tab-exact")

        val root = JSONObject(File(dir, TabStateStore.STATE_FILE_NAME).readText(Charsets.UTF_8))
        val arr = root.getJSONArray("tabs")
        val objExact = arr.getJSONObject(0)
        val objOver = arr.getJSONObject(1)

        assertTrue(objExact.has("sessionState"))
        assertEquals(TabStateStore.MAX_SESSION_STATE_LENGTH, objExact.getString("sessionState").length)
        assertFalse(objOver.has("sessionState"))

        val loaded = store.load()!!
        assertEquals(exactLimitState, loaded.tabs[0].sessionState)
        assertNull(loaded.tabs[1].sessionState)
    }

    @Test
    fun corruptMissingOrUnsupportedVersionReturnsNullWithoutThrowing() {
        val dir = tempFolder.newFolder("tabs-corrupt")
        val store = TabStateStore(dir)

        // Missing file
        assertNull(store.load())

        val stateFile = File(dir, TabStateStore.STATE_FILE_NAME)

        // Empty file
        stateFile.writeText("", Charsets.UTF_8)
        assertNull(store.load())

        // Invalid JSON
        stateFile.writeText("{corrupt-json", Charsets.UTF_8)
        assertNull(store.load())

        // Wrong schema version
        stateFile.writeText("""{"version":99,"activeTabId":"a","tabs":[]}""", Charsets.UTF_8)
        assertNull(store.load())

        // All entries invalid
        stateFile.writeText("""{"version":1,"activeTabId":"a","tabs":[{"id":"","url":""}]}""", Charsets.UTF_8)
        assertNull(store.load())
    }

    @Test
    fun clearAndFlushNowCancelPendingDebouncedSaveAsync() {
        val dir = tempFolder.newFolder("tabs-cancel")
        val store = TabStateStore(dir, debounceMs = 120L)

        val staleTabs = listOf(BrowserTab(id = "stale", title = "Stale", url = "https://stale.example"))
        val freshTabs = listOf(BrowserTab(id = "fresh", title = "Fresh", url = "https://fresh.example"))

        // flushNow supersedes pending saveAsync
        store.saveAsync(staleTabs, "stale")
        store.flushNow(freshTabs, "fresh")
        Thread.sleep(240L)

        val afterFlush = store.load()
        assertNotNull(afterFlush)
        assertEquals(listOf("fresh"), afterFlush!!.tabs.map { it.id })
        assertEquals("fresh", afterFlush.activeTabId)

        // clear supersedes pending saveAsync and deletes state file
        store.saveAsync(staleTabs, "stale")
        store.clear()
        Thread.sleep(240L)

        assertFalse(File(dir, TabStateStore.STATE_FILE_NAME).exists())
        assertNull(store.load())
    }

    @Test
    fun saveAsyncPersistsAfterDebounce() {
        val dir = tempFolder.newFolder("tabs-debounce")
        val store = TabStateStore(dir, debounceMs = 60L)

        val first = listOf(BrowserTab(id = "t1", title = "One", url = "https://one.example"))
        val second = listOf(BrowserTab(id = "t2", title = "Two", url = "https://two.example"))

        store.saveAsync(first, "t1")
        store.saveAsync(second, "t2")
        Thread.sleep(220L)

        val loaded = store.load()
        assertNotNull(loaded)
        assertEquals("t2", loaded!!.activeTabId)
        assertEquals(listOf("t2"), loaded.tabs.map { it.id })
    }

    @Test
    fun legacyV119GeckoJsonSessionStateIsRejectedCleanlyByWebViewDeserializer() {
        val dir = tempFolder.newFolder("tabs-v119-upgrade")
        val store = TabStateStore(dir)
        val stateFile = File(dir, TabStateStore.STATE_FILE_NAME)
        stateFile.writeText(
            """{"version":1,"activeTabId":"t1","tabs":[{"id":"t1","title":"Legacy","url":"https://example.com","sessionState":"{\"history\":[\"https://example.com\"]}"}]}""",
            Charsets.UTF_8,
        )

        val loaded = store.load()
        assertNotNull(loaded)
        assertEquals(1, loaded!!.tabs.size)
        val legacyBlob = loaded.tabs[0].sessionState
        assertNotNull(legacyBlob)

        // v1.1.9 -> v1.2.0 upgrade guard: JSON sessionState and corrupt Base64 must return null cleanly
        assertNull(TabManager.deserializeWebViewState(legacyBlob))
        assertNull(TabManager.deserializeWebViewState("not-valid-base64!!!"))
        assertNull(TabManager.deserializeWebViewState("   "))
    }
}
