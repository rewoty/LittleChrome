package com.littlechrome.browser.engine

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Message
import android.os.Parcel
import android.util.Base64
import android.view.View
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.DownloadListener
import android.webkit.GeolocationPermissions
import android.webkit.PermissionRequest
import android.webkit.SslErrorHandler
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import android.webkit.WebViewDatabase
import android.net.http.SslError
import androidx.webkit.ProfileStore
import androidx.webkit.WebSettingsCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import com.littlechrome.browser.vault.VaultItem
import com.littlechrome.browser.vault.VaultManager
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import java.io.ByteArrayInputStream
import java.net.URI
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors

sealed class PendingLoginPrompt {
    data class Select(
        val options: List<VaultItem>,
        val onConfirm: (VaultItem) -> Unit,
        val onDismiss: () -> Unit,
    ) : PendingLoginPrompt()

    data class Save(
        val origin: String,
        val username: String,
        val password: String,
        val onConfirm: () -> Unit,
        val onDismiss: () -> Unit,
    ) : PendingLoginPrompt()
}

data class BrowserTab(
    val id: String = UUID.randomUUID().toString(),
    val title: String = "Новая вкладка",
    val url: String = UrlHelper.HOME_URL,
    val isPrivate: Boolean = false,
    val isTorTab: Boolean = false,
    val isDesktopMode: Boolean = false,
    val isLoading: Boolean = false,
    val progress: Int = 0,
    val canGoBack: Boolean = false,
    val canGoForward: Boolean = false,
    val isSecure: Boolean = false,
    val isHibernated: Boolean = false,
    val isSoftFrozen: Boolean = false,
    val isAlwaysActive: Boolean = false,
    val isPdfHint: Boolean = false,
    val blockedTrackers: Int = 0,
    val savedStateBlob: String? = null,
) {
    val isHome: Boolean
        get() = UrlHelper.isHomeUrl(url)
}

data class TabsUiState(
    val tabs: List<BrowserTab> = emptyList(),
    val activeTabId: String = "",
    val activeWebView: WebView? = null,
    val isFullscreen: Boolean = false,
    val isAtTop: Boolean = true,
    val pendingPrompt: PendingLoginPrompt? = null,
    val pageLoadFinishedSeq: Long = 0L,
) {
    val activeTab: BrowserTab?
        get() = tabs.firstOrNull { it.id == activeTabId } ?: tabs.firstOrNull()
}

data class DownloadRequestInfo(
    val url: String,
    val userAgent: String,
    val contentDisposition: String?,
    val mimeType: String?,
    val contentLength: Long,
    val tabId: String = "",
    val isPrivate: Boolean = false,
)

interface TabUiCallbacks {
    fun onShowCustomView(view: View, callback: WebChromeClient.CustomViewCallback)
    fun onHideCustomView()
    fun onShowFileChooser(
        filePathCallback: ValueCallback<Array<Uri>>,
        fileChooserParams: WebChromeClient.FileChooserParams,
    )
    fun onDownloadOrPdf(info: DownloadRequestInfo)
    fun onExternalScheme(url: String)
}

class TabManager(
    private val context: Context,
    private val settings: BrowserSettings,
    private val vaultManagerProvider: () -> VaultManager,
    private val translator: WebViewTranslator,
    private val tabStateStore: TabStateStore? = null,
    private val isAudioActive: () -> Boolean = { false },
    private val onLiveWebViewsChanged: ((hasLive: Boolean) -> Unit)? = null,
    private val prepareNetworkProxy: ((isTorTab: Boolean, onReady: () -> Unit) -> Unit)? = null,
) {
    constructor(
        context: Context,
        settings: BrowserSettings,
        vaultManager: VaultManager,
        translator: WebViewTranslator,
        tabStateStore: TabStateStore? = null,
        isAudioActive: () -> Boolean = { false },
    ) : this(
        context = context,
        settings = settings,
        vaultManagerProvider = { vaultManager },
        translator = translator,
        tabStateStore = tabStateStore,
        isAudioActive = isAudioActive,
    )

    @Volatile
    var uiCallbacks: TabUiCallbacks? = null
    private val appContext = context.applicationContext
    private val webViews = LinkedHashMap<String, WebView>()
    private val scrollYByTab = HashMap<String, Int>()
    private val defaultUserAgents = HashMap<String, String>()
    private val reclaimExecutor = Executors.newSingleThreadExecutor { r ->
        Thread(r, "lc-tab-reclaim").apply { isDaemon = true }
    }

    // Thread-safe snapshots read on WebView IO / JavaBridge threads (never call WebView methods there!)
    private val tabPrivateMap = ConcurrentHashMap<String, Boolean>()
    private val tabUrlMap = ConcurrentHashMap<String, String>()

    // HTTPS-Only one-shot fallback tracking
    private val pendingHttpsUpgrades = ConcurrentHashMap<String, String>()
    private val httpsDowngradedHosts = ConcurrentHashMap.newKeySet<String>()

    private val _state = MutableStateFlow(TabsUiState())
    val state: StateFlow<TabsUiState> = _state.asStateFlow()

    val hasAnyLiveWebView: Boolean
        get() = webViews.isNotEmpty()

    init {
        restoreInitialTabs()
    }

    private fun restoreInitialTabs() {
        val snapshot = tabStateStore?.load()
        if (snapshot == null || snapshot.tabs.isEmpty()) {
            val homeTab = BrowserTab(
                url = UrlHelper.HOME_URL,
                title = UrlHelper.displayTitleFor(UrlHelper.HOME_URL, null),
            )
            syncTabSnapshotMaps(listOf(homeTab))
            scrollYByTab[homeTab.id] = 0
            _state.value = TabsUiState(
                tabs = listOf(homeTab),
                activeTabId = homeTab.id,
                activeWebView = null,
            )
            return
        }

        val resolvedActiveId = snapshot.tabs.firstOrNull { it.id == snapshot.activeTabId }?.id
            ?: snapshot.tabs.last().id
        val restoredTabs = snapshot.tabs.map { entry ->
            val isHome = UrlHelper.isHomeUrl(entry.url)
            val isActive = entry.id == resolvedActiveId
            BrowserTab(
                id = entry.id,
                title = entry.title,
                url = entry.url,
                isPrivate = false,
                isTorTab = entry.isTorTab,
                isDesktopMode = entry.isDesktopMode,
                isLoading = false,
                progress = 0,
                canGoBack = false,
                canGoForward = false,
                isSecure = entry.url.startsWith("https://", ignoreCase = true),
                isHibernated = !isActive && !isHome,
                isSoftFrozen = false,
                isAlwaysActive = entry.isAlwaysActive,
                isPdfHint = entry.isPdfHint,
                savedStateBlob = entry.sessionState,
            )
        }
        syncTabSnapshotMaps(restoredTabs)
        scrollYByTab[resolvedActiveId] = 0
        _state.value = TabsUiState(
            tabs = restoredTabs,
            activeTabId = resolvedActiveId,
            activeWebView = null,
        )
    }

    /**
     * Called from MainActivity once UI mounts: leaves WebView uninstantiated when the restored
     * active tab is Home (~25-40 MB startup) and otherwise opens/restores ONLY the active tab,
     * routing Tor tabs through the Tor-first connection flow.
     */
    fun activateInitialTabIfNeeded(
        isTorConnected: Boolean = false,
        onTorPending: ((BrowserTab) -> Unit)? = null,
    ) {
        val current = _state.value
        val active = current.activeTab ?: return
        if (active.isHome || active.isHibernated) return

        val existing = webViews[active.id]
        if (existing != null) {
            if (current.activeWebView !== existing) {
                _state.value = current.copy(activeWebView = existing)
            }
            return
        }

        if (active.isTorTab && !isTorConnected) {
            onTorPending?.invoke(active)
            return
        }

        val wv = ensureWebView(active)
        _state.update { state ->
            state.copy(
                tabs = state.tabs.map { t ->
                    if (t.id == active.id) t.copy(isHibernated = false, isSoftFrozen = false) else t
                },
                activeWebView = wv,
                isAtTop = (scrollYByTab[active.id] ?: 0) <= 2,
            )
        }
        val loadBlock = {
            if (webViews[active.id] === wv) {
                restoreWebViewStateOrLoad(active, wv)
            }
        }
        prepareNetworkProxy?.invoke(active.isTorTab, loadBlock) ?: loadBlock()
    }

    fun openNewTab(
        url: String = UrlHelper.HOME_URL,
        isPrivate: Boolean = false,
        switchTo: Boolean = true,
        isPdfHint: Boolean = false,
        isTorTab: Boolean = false,
    ): String {
        val effectiveUrl = maybeUpgradeUrl(url)
        val tab = BrowserTab(
            url = effectiveUrl,
            title = UrlHelper.displayTitleFor(effectiveUrl, null),
            isPrivate = isPrivate,
            isTorTab = isTorTab,
            isPdfHint = isPdfHint,
            isSecure = effectiveUrl.startsWith("https://", ignoreCase = true),
        )
        tabPrivateMap[tab.id] = tab.isPrivate
        tabUrlMap[tab.id] = tab.url

        val prevActiveId = _state.value.activeTabId
        if (switchTo) {
            captureWebViewState(prevActiveId)
            dismissPendingPromptInternal()
        }

        val updatedTabs = _state.value.tabs + tab
        if (switchTo) {
            if (tab.isHome || settings.current.autoHibernateBackgroundTabs) {
                softFreezeOrHibernateExcept(tab.id, updatedTabs)
            }
            val wv = if (!tab.isHome) ensureWebView(tab) else null
            scrollYByTab[tab.id] = 0
            _state.update { st ->
                st.copy(
                    tabs = (st.tabs + tab).map { t ->
                        if (t.id == tab.id) t else markIfHibernated(t)
                    },
                    activeTabId = tab.id,
                    activeWebView = wv,
                    isFullscreen = false,
                    isAtTop = true,
                    pendingPrompt = null,
                )
            }
            if (wv != null) {
                val loadBlock = {
                    if (webViews[tab.id] === wv) {
                        wv.loadUrl(effectiveUrl)
                    }
                }
                prepareNetworkProxy?.invoke(tab.isTorTab, loadBlock) ?: loadBlock()
            } else {
                notifyLiveWebViewsChangedAndReclaim()
            }
        } else {
            _state.update { st -> st.copy(tabs = st.tabs + tab) }
        }
        scheduleSave()
        return tab.id
    }

    fun selectTab(tabId: String, deferLoad: Boolean = false) {
        val prevActiveId = _state.value.activeTabId
        if (prevActiveId.isNotEmpty() && prevActiveId != tabId) {
            captureWebViewState(prevActiveId)
        }
        val currentTabs = _state.value.tabs
        val target = currentTabs.firstOrNull { it.id == tabId } ?: return
        dismissPendingPromptInternal()

        if (target.isHome || settings.current.autoHibernateBackgroundTabs) {
            softFreezeOrHibernateExcept(tabId, currentTabs)
        }

        var newlyCreatedWv: WebView? = null
        val wv = if (target.isHome || deferLoad) {
            if (deferLoad) {
                destroyWebViewForTab(tabId)
            }
            null
        } else {
            val existing = webViews[tabId]
            if (existing != null) {
                existing.onResume()
                existing
            } else {
                ensureWebView(target).also { newlyCreatedWv = it }
            }
        }

        val atTop = if (target.isHome) true else (scrollYByTab[tabId] ?: 0) <= 2
        _state.update { st ->
            st.copy(
                tabs = st.tabs.map { t ->
                    if (t.id == tabId) {
                        t.copy(isHibernated = false, isSoftFrozen = false)
                    } else {
                        markIfHibernated(t)
                    }
                },
                activeTabId = tabId,
                activeWebView = wv,
                isFullscreen = false,
                isAtTop = atTop,
                pendingPrompt = null,
            )
        }
        if (newlyCreatedWv != null) {
            val created = newlyCreatedWv!!
            val loadBlock = {
                if (webViews[tabId] === created) {
                    restoreWebViewStateOrLoad(target, created)
                }
            }
            prepareNetworkProxy?.invoke(target.isTorTab, loadBlock) ?: loadBlock()
        } else if (target.isHome) {
            notifyLiveWebViewsChangedAndReclaim()
        }
        scheduleSave()
    }

    fun closeTab(tabId: String) {
        val closingTab = _state.value.tabs.firstOrNull { it.id == tabId }
        val wasActive = _state.value.activeTabId == tabId
        if (wasActive) {
            dismissPendingPromptInternal()
        }
        scrollYByTab.remove(tabId)
        tabPrivateMap.remove(tabId)
        tabUrlMap.remove(tabId)
        destroyWebViewForTab(tabId, purgeHistory = closingTab?.isPrivate == true)

        val remaining = _state.value.tabs.filterNot { it.id == tabId }
        if (closingTab?.isPrivate == true && remaining.none { it.isPrivate }) {
            cleanupIncognitoAfterClosingLastPrivateTab()
        }

        if (remaining.isEmpty()) {
            _state.update {
                it.copy(
                    tabs = emptyList(),
                    activeTabId = "",
                    activeWebView = null,
                    isFullscreen = false,
                    isAtTop = true,
                    pendingPrompt = null,
                )
            }
            openNewTab(url = UrlHelper.HOME_URL, switchTo = true)
            return
        }
        _state.update { it.copy(tabs = remaining) }
        if (wasActive) {
            selectTab(remaining.last().id)
        } else {
            onLiveWebViewsChanged?.invoke(hasAnyLiveWebView)
            scheduleSave()
        }
    }

    /** Closes all open tabs & WebViews and starts fresh with 1 clean Home tab. */
    fun clearAllTabs() {
        dismissPendingPromptInternal()
        val ids = webViews.keys.toList()
        for (id in ids) {
            destroyWebViewForTab(id, purgeHistory = true)
        }
        webViews.clear()
        scrollYByTab.clear()
        tabPrivateMap.clear()
        tabUrlMap.clear()
        pendingHttpsUpgrades.clear()
        httpsDowngradedHosts.clear()

        cleanupIncognitoProfileOnly()

        val homeTab = BrowserTab(
            url = UrlHelper.HOME_URL,
            title = UrlHelper.displayTitleFor(UrlHelper.HOME_URL, null),
        )
        syncTabSnapshotMaps(listOf(homeTab))
        scrollYByTab[homeTab.id] = 0
        _state.value = TabsUiState(
            tabs = listOf(homeTab),
            activeTabId = homeTab.id,
            activeWebView = null,
        )
        tabStateStore?.clear()
        notifyLiveWebViewsChangedAndReclaim()
    }

    fun setTabTorMode(tabId: String, isTor: Boolean) {
        updateTab(tabId) { it.copy(isTorTab = isTor) }
        scheduleSave()
    }

    fun clearAllTorFlags() {
        val current = _state.value
        if (current.tabs.none { it.isTorTab }) return
        _state.update { st ->
            st.copy(tabs = st.tabs.map { if (it.isTorTab) it.copy(isTorTab = false) else it })
        }
        scheduleSave()
    }

    fun isActiveTabTor(): Boolean = _state.value.activeTab?.isTorTab == true

    fun hasAnyTorTabs(): Boolean = _state.value.tabs.any { it.isTorTab }

    fun navigateTabToUrl(tabId: String, targetUrl: String, isTorTab: Boolean? = null) {
        val target = _state.value.tabs.firstOrNull { it.id == tabId } ?: return
        if (UrlHelper.isHomeUrl(targetUrl)) {
            if (_state.value.activeTabId == tabId) {
                goHome()
            } else {
                destroyWebViewForTab(tabId)
                tabUrlMap[tabId] = UrlHelper.HOME_URL
                updateTab(tabId) {
                    it.copy(
                        url = UrlHelper.HOME_URL,
                        title = "Новая вкладка",
                        isTorTab = false,
                        isLoading = false,
                        progress = 0,
                        canGoBack = false,
                        canGoForward = false,
                        isSecure = false,
                        isHibernated = false,
                        isPdfHint = false,
                        savedStateBlob = null,
                    )
                }
            }
            scheduleSave()
            return
        }

        val effectiveUrl = maybeUpgradeUrl(targetUrl)
        val isActive = _state.value.activeTabId == tabId
        if (isActive) {
            dismissPendingPromptInternal()
        }
        scrollYByTab[tabId] = 0
        tabUrlMap[tabId] = effectiveUrl
        val wv = ensureWebView(target)
        val nextTorFlag = isTorTab ?: target.isTorTab
        _state.update { st ->
            val nextTabs = st.tabs.map { tab ->
                if (tab.id == tabId) {
                    tab.copy(
                        url = effectiveUrl,
                        title = UrlHelper.displayTitleFor(effectiveUrl, tab.title),
                        isTorTab = nextTorFlag,
                        isHibernated = false,
                        isSoftFrozen = false,
                        isPdfHint = UrlHelper.isPdfUrl(effectiveUrl, tab.title),
                        isLoading = true,
                        progress = 10,
                        isSecure = effectiveUrl.startsWith("https://", ignoreCase = true),
                        savedStateBlob = null,
                    )
                } else {
                    tab
                }
            }
            st.copy(
                tabs = nextTabs,
                activeWebView = if (isActive) wv else st.activeWebView,
                isAtTop = if (isActive) true else st.isAtTop,
                pendingPrompt = if (isActive) null else st.pendingPrompt,
            )
        }
        val loadBlock = {
            if (webViews[tabId] === wv) {
                wv.onResume()
                wv.loadUrl(effectiveUrl)
            }
        }
        prepareNetworkProxy?.invoke(nextTorFlag, loadBlock) ?: loadBlock()
        scheduleSave()
    }

    fun navigateActiveTab(input: String) {
        val active = _state.value.activeTab ?: return
        val effectiveSearch = if (active.isPrivate) {
            settings.current.privateSearchEngine
        } else {
            settings.current.searchEngine
        }
        val targetUrl = UrlHelper.normalizeInputToUrl(
            rawInput = input,
            searchEngine = effectiveSearch,
            isPrivate = active.isPrivate,
        )
        navigateTabToUrl(active.id, targetUrl)
    }

    fun goHome() {
        val active = _state.value.activeTab ?: return
        dismissPendingPromptInternal()
        scrollYByTab.remove(active.id)
        destroyWebViewForTab(active.id)
        softFreezeOrHibernateExcept(active.id, _state.value.tabs)
        tabUrlMap[active.id] = UrlHelper.HOME_URL
        updateTab(active.id) {
            it.copy(
                url = UrlHelper.HOME_URL,
                title = "Новая вкладка",
                isTorTab = false,
                isLoading = false,
                progress = 0,
                canGoBack = false,
                canGoForward = false,
                isSecure = false,
                isHibernated = false,
                isPdfHint = false,
                savedStateBlob = null,
            )
        }
        _state.update {
            it.copy(
                activeWebView = null,
                isFullscreen = false,
                isAtTop = true,
                pendingPrompt = null,
            )
        }
        notifyLiveWebViewsChangedAndReclaim()
        scheduleSave()
    }

    private fun notifyLiveWebViewsChangedAndReclaim() {
        val hasLive = hasAnyLiveWebView
        onLiveWebViewsChanged?.invoke(hasLive)
        if (!hasLive && MemoryMonitor.hasLoadedWebView) {
            runCatching {
                reclaimExecutor.execute {
                    LittleChromeNative.reclaimNativeHeap()
                }
            }
        }
    }

    fun exitFullscreen() {
        if (_state.value.isFullscreen) {
            uiCallbacks?.onHideCustomView()
            _state.update { it.copy(isFullscreen = false) }
        }
    }

    fun notifyFullscreenChanged(fullscreen: Boolean) {
        if (_state.value.isFullscreen != fullscreen) {
            _state.update { it.copy(isFullscreen = fullscreen) }
        }
    }

    fun reloadActiveTab() {
        val active = _state.value.activeTab ?: return
        webViews[active.id]?.reload()
    }

    fun goBack(): Boolean {
        val active = _state.value.activeTab ?: return false
        val wv = webViews[active.id]
        if (wv != null && wv.canGoBack()) {
            wv.goBack()
            return true
        }
        if (!active.isHome) {
            goHome()
            return true
        }
        return false
    }

    fun goForward() {
        val active = _state.value.activeTab ?: return
        val wv = webViews[active.id] ?: return
        if (wv.canGoForward()) {
            wv.goForward()
        }
    }

    fun reloadOrStop() {
        val active = _state.value.activeTab ?: return
        val wv = webViews[active.id] ?: return
        if (active.isLoading) {
            wv.stopLoading()
            updateTab(active.id) { it.copy(isLoading = false, progress = 100) }
        } else {
            wv.reload()
        }
    }

    fun toggleDesktopMode() {
        val active = _state.value.activeTab ?: return
        val nextDesktop = !active.isDesktopMode
        updateTab(active.id) { it.copy(isDesktopMode = nextDesktop) }
        scheduleSave()
        val wv = webViews[active.id] ?: return
        applyDesktopSettings(wv, active.id, nextDesktop)
        wv.reload()
    }

    fun applyThemeSettingsToLiveWebViews() {
        val isDark = settings.current.themeMode != BrowserSettingsState.THEME_LIGHT
        for (wv in webViews.values) {
            applyDarkModeToWebView(wv, isDark)
        }
    }

    fun isActiveTabPdf(): Boolean {
        val tab = _state.value.activeTab ?: return false
        return isPdfTab(tab)
    }

    private fun isPdfTab(tab: BrowserTab): Boolean {
        if (tab.isHome) return false
        if (tab.isPdfHint) return true
        return UrlHelper.isPdfUrl(tab.url, tab.title)
    }

    fun isProtectedFromSleep(tab: BrowserTab): Boolean {
        if (tab.isAlwaysActive) return true
        val host = UrlHelper.extractHost(tab.url).lowercase().removePrefix("www.")
        if (host.isEmpty()) return false
        return settings.current.alwaysActiveHosts.any { saved ->
            host == saved || host.endsWith(".$saved")
        }
    }

    fun toggleAlwaysActiveTab(tabId: String) {
        updateTab(tabId) { tab ->
            val next = !tab.isAlwaysActive
            tab.copy(
                isAlwaysActive = next,
                isSoftFrozen = if (next) false else tab.isSoftFrozen,
            )
        }
        scheduleSave()
    }

    fun hibernateTab(tabId: String): Boolean {
        if (tabId == _state.value.activeTabId) return false
        val tab = _state.value.tabs.firstOrNull { it.id == tabId } ?: return false
        if (isProtectedFromSleep(tab)) return false
        if (!webViews.containsKey(tabId)) return false
        captureWebViewState(tabId)
        destroyWebViewForTab(tabId)
        updateTab(tabId) {
            it.copy(
                isHibernated = !it.isHome,
                isSoftFrozen = false,
                isLoading = false,
                progress = 0,
            )
        }
        scheduleSave()
        return true
    }

    fun hibernateInactiveTabs(): Int {
        if (webViews.isEmpty()) return 0
        val activeId = _state.value.activeTabId
        return softFreezeOrHibernateExcept(activeId, _state.value.tabs)
    }

    fun onAppBackgrounded() {
        val activeId = _state.value.activeTabId
        if (activeId.isNotEmpty()) {
            captureWebViewState(activeId)
        }
        softFreezeOrHibernateExcept(activeId, _state.value.tabs)
        val activeTab = _state.value.activeTab
        val activeWv = _state.value.activeWebView ?: webViews[activeId]
        if (activeWv != null &&
            activeTab != null &&
            !activeTab.isHome &&
            !isAudioActive() &&
            !isProtectedFromSleep(activeTab)
        ) {
            runCatching {
                activeWv.onPause()
                activeWv.pauseTimers()
            }
        }
        tabStateStore?.flushNow(_state.value.tabs, _state.value.activeTabId)
    }

    fun onAppForegrounded() {
        val activeId = _state.value.activeTabId
        val activeTab = _state.value.activeTab
        val activeWv = _state.value.activeWebView ?: webViews[activeId]
        if (activeWv != null && activeTab != null && !activeTab.isHome) {
            runCatching {
                activeWv.resumeTimers()
                activeWv.onResume()
            }
        }
    }

    fun dismissPrompt() {
        dismissPendingPromptInternal()
    }

    private fun dismissPendingPromptInternal() {
        val existing = _state.value.pendingPrompt ?: return
        _state.update { it.copy(pendingPrompt = null) }
        runCatching {
            when (existing) {
                is PendingLoginPrompt.Select -> existing.onDismiss()
                is PendingLoginPrompt.Save -> existing.onDismiss()
            }
        }
    }

    fun closeAllWebViews() {
        for (id in webViews.keys.toList()) {
            destroyWebViewForTab(id)
        }
        webViews.clear()
        onLiveWebViewsChanged?.invoke(false)
    }

    private fun softFreezeOrHibernateExcept(keepTabId: String, tabs: List<BrowserTab>): Int {
        var count = 0
        for (tab in tabs.asReversed()) {
            if (tab.id == keepTabId || tab.isHome) continue
            if (isProtectedFromSleep(tab)) continue
            if (!webViews.containsKey(tab.id)) continue
            captureWebViewState(tab.id)
            destroyWebViewForTab(tab.id)
            count++
        }
        if (count > 0) {
            _state.update { st ->
                st.copy(
                    tabs = st.tabs.map { t ->
                        if (t.id == keepTabId) t else markIfHibernated(t)
                    }
                )
            }
            scheduleSave()
        }
        return count
    }

    private fun markIfHibernated(tab: BrowserTab): BrowserTab {
        if (tab.isHome) return tab
        if (isProtectedFromSleep(tab)) return tab.copy(isHibernated = false, isSoftFrozen = false)
        val hasLive = webViews.containsKey(tab.id)
        return if (!hasLive) {
            tab.copy(isHibernated = true, isSoftFrozen = false, isLoading = false, progress = 0)
        } else {
            tab.copy(isHibernated = false, isSoftFrozen = false)
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    private fun ensureWebView(tab: BrowserTab): WebView {
        webViews[tab.id]?.let { return it }

        MemoryMonitor.markWebViewLoaded()
        val wv = WebView(appContext)
        if (tab.isPrivate && WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) {
            runCatching {
                WebViewCompat.setProfile(wv, INCOGNITO_PROFILE_NAME)
            }
        }

        val ws = wv.settings
        defaultUserAgents[tab.id] = ws.userAgentString
        ws.javaScriptEnabled = true
        ws.domStorageEnabled = !tab.isPrivate || WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)
        ws.mediaPlaybackRequiresUserGesture = false
        ws.setSupportMultipleWindows(true)
        ws.javaScriptCanOpenWindowsAutomatically = true
        ws.builtInZoomControls = true
        ws.displayZoomControls = false
        ws.allowFileAccess = false
        ws.allowContentAccess = true
        ws.mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
        ws.setGeolocationEnabled(false)

        if (tab.isPrivate) {
            ws.cacheMode = WebSettings.LOAD_NO_CACHE
            @Suppress("DEPRECATION")
            ws.saveFormData = false
            ws.databaseEnabled = false
        } else {
            ws.cacheMode = WebSettings.LOAD_DEFAULT
        }

        applyDesktopSettings(wv, tab.id, tab.isDesktopMode)
        applyDarkModeToWebView(wv, settings.current.themeMode != BrowserSettingsState.THEME_LIGHT)

        // Disable Android Autofill heuristics in Incognito
        if (tab.isPrivate && Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            wv.importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
        }

        val cookieManager = CookieManager.getInstance()
        cookieManager.setAcceptCookie(true)
        cookieManager.setAcceptThirdPartyCookies(wv, !tab.isPrivate)

        // Attach Vault & Translator JS bridges (safe: VaultWebBridge never touches WebView on JavaBridge)
        val vaultBridge = VaultWebBridge(
            tabId = tab.id,
            isPrivate = tab.isPrivate,
            vaultManager = vaultManagerProvider(),
            currentTabUrl = { tabUrlMap[tab.id] },
            webViewProvider = { webViews[tab.id] },
            onShowPrompt = { prompt ->
                if (_state.value.activeTabId == tab.id) {
                    _state.update { it.copy(pendingPrompt = prompt) }
                }
            },
        )
        wv.addJavascriptInterface(vaultBridge, VaultWebBridge.JS_BRIDGE_NAME)

        val translatorBridge = translator.createBridge(webViewProvider = { webViews[tab.id] })
        wv.addJavascriptInterface(translatorBridge, WebViewTranslator.JS_BRIDGE_NAME)

        val downloadBridge = WebViewDownloadHelper.DownloadJsBridge(context)
        wv.addJavascriptInterface(downloadBridge, WebViewDownloadHelper.JS_BRIDGE_NAME)

        wv.setOnScrollChangeListener { _, _, scrollY, _, _ ->
            scrollYByTab[tab.id] = scrollY
            if (tab.id == _state.value.activeTabId) {
                val atTop = scrollY <= 2
                if (_state.value.isAtTop != atTop) {
                    _state.update { it.copy(isAtTop = atTop) }
                }
            }
        }

        wv.setDownloadListener(
            DownloadListener { url, userAgent, contentDisposition, mimeType, contentLength ->
                if (url.isNullOrBlank()) return@DownloadListener
                uiCallbacks?.onDownloadOrPdf(
                    DownloadRequestInfo(
                        url = url,
                        userAgent = userAgent.orEmpty(),
                        contentDisposition = contentDisposition,
                        mimeType = mimeType,
                        contentLength = contentLength,
                        tabId = tab.id,
                        isPrivate = tabPrivateMap[tab.id] ?: tab.isPrivate,
                    )
                )
            }
        )

        attachWebClients(tab.id, tab.isPrivate, wv)
        webViews[tab.id] = wv
        return wv
    }

    fun getWebViewForTab(tabId: String): WebView? {
        if (tabId.isNotBlank()) {
            webViews[tabId]?.let { return it }
        }
        return _state.value.activeWebView
    }

    private fun applyDesktopSettings(wv: WebView, tabId: String, isDesktop: Boolean) {
        val ws = wv.settings
        val mobileUa = defaultUserAgents[tabId] ?: ws.userAgentString
        ws.userAgentString = if (isDesktop) DESKTOP_USER_AGENT else mobileUa
        ws.useWideViewPort = true
        ws.loadWithOverviewMode = true
    }

    private fun applyDarkModeToWebView(wv: WebView, isDark: Boolean) {
        if (WebViewFeature.isFeatureSupported(WebViewFeature.ALGORITHMIC_DARKENING)) {
            runCatching {
                WebSettingsCompat.setAlgorithmicDarkeningAllowed(wv.settings, isDark)
            }
        }
    }

    private fun attachWebClients(tabId: String, isPrivateTab: Boolean, webView: WebView) {
        webView.webViewClient = object : WebViewClient() {
            override fun shouldInterceptRequest(
                view: WebView?,
                request: WebResourceRequest?,
            ): WebResourceResponse? {
                val reqUrl = request?.url?.toString() ?: return null
                if (request.isForMainFrame) return null
                val privateFlag = tabPrivateMap[tabId] ?: isPrivateTab
                if ((settings.current.trackerBlockerEnabled || privateFlag) &&
                    UrlHelper.isBlockedTrackerUrl(reqUrl, privateFlag)
                ) {
                    _state.update { st ->
                        st.copy(
                            tabs = st.tabs.map { t ->
                                if (t.id == tabId) t.copy(blockedTrackers = t.blockedTrackers + 1) else t
                            }
                        )
                    }
                    return WebResourceResponse("text/plain", "utf-8", ByteArrayInputStream(ByteArray(0)))
                }
                return null
            }

            override fun shouldOverrideUrlLoading(
                view: WebView?,
                request: WebResourceRequest?,
            ): Boolean {
                val uri = request?.url ?: return false
                val urlStr = uri.toString()
                val scheme = (uri.scheme ?: "").lowercase()

                if (scheme == "about" || scheme == "data" || scheme == "blob") {
                    return false
                }
                if (scheme == "http" || scheme == "https") {
                    if (!request.isForMainFrame) {
                        return false
                    }
                    val upgraded = maybeUpgradeUrl(urlStr)
                    if (upgraded != urlStr && view != null) {
                        view.loadUrl(upgraded)
                        return true
                    }
                    return false
                }

                // Custom schemes: intent://, mailto:, tel:, geo:, market://, etc.
                uiCallbacks?.onExternalScheme(urlStr)
                return true
            }

            override fun onPageStarted(view: WebView?, url: String?, favicon: Bitmap?) {
                val cleanUrl = url ?: return
                scrollYByTab[tabId] = 0
                val prevUrl = tabUrlMap.put(tabId, cleanUrl)
                if (tabId == _state.value.activeTabId) {
                    if (prevUrl != null && extractHostAndPath(prevUrl) != extractHostAndPath(cleanUrl)) {
                        dismissPendingPromptInternal()
                    }
                    if (!_state.value.isAtTop) {
                        _state.update { it.copy(isAtTop = true) }
                    }
                }
                updateTab(tabId) {
                    it.copy(
                        url = cleanUrl,
                        title = UrlHelper.displayTitleFor(cleanUrl, it.title),
                        isLoading = true,
                        progress = 12,
                        isSecure = cleanUrl.startsWith("https://", ignoreCase = true),
                        isPdfHint = UrlHelper.isPdfUrl(cleanUrl, it.title),
                    )
                }
                WebViewDownloadHelper.injectBlobGuardHook(view, cleanUrl)
            }

            override fun onPageFinished(view: WebView?, url: String?) {
                val cleanUrl = url ?: tabUrlMap[tabId] ?: return
                tabUrlMap[tabId] = cleanUrl
                pendingHttpsUpgrades.remove(cleanUrl)

                val canBack = view?.canGoBack() == true
                val canFwd = view?.canGoForward() == true
                val pageTitle = view?.title?.trim().orEmpty()

                updateTab(tabId) { tab ->
                    val nextTitle = if (pageTitle.isNotEmpty()) pageTitle else UrlHelper.displayTitleFor(cleanUrl, tab.title)
                    tab.copy(
                        url = cleanUrl,
                        title = nextTitle,
                        isLoading = false,
                        progress = 100,
                        canGoBack = canBack,
                        canGoForward = canFwd,
                        isSecure = cleanUrl.startsWith("https://", ignoreCase = true),
                        isPdfHint = UrlHelper.isPdfUrl(cleanUrl, nextTitle),
                    )
                }

                if (!isPrivateTab && view != null) {
                    captureWebViewState(tabId, view)
                    view.evaluateJavascript(VaultWebBridge.INJECT_HOOK_JS, null)
                }

                if (view != null && UrlHelper.isPdfUrl(cleanUrl, pageTitle)) {
                    view.evaluateJavascript(PDF_SCROLL_FIX_JS, null)
                }

                if (view != null && !UrlHelper.isHomeUrl(cleanUrl)) {
                    WebViewDownloadHelper.injectBlobGuardHook(view, cleanUrl)
                    if (tabId == _state.value.activeTabId) {
                        _state.update { it.copy(pageLoadFinishedSeq = it.pageLoadFinishedSeq + 1L) }
                    }
                    translator.maybeAutoTranslate(view, cleanUrl, pageTitle)
                }
                scheduleSave()
            }

            override fun onReceivedError(
                view: WebView?,
                request: WebResourceRequest?,
                error: WebResourceError?,
            ) {
                if (request?.isForMainFrame != true || view == null) return
                val failedUrl = request.url?.toString() ?: return
                val originalHttp = pendingHttpsUpgrades.remove(failedUrl)
                if (originalHttp != null) {
                    val host = UrlHelper.extractHost(failedUrl)
                    if (host.isNotEmpty()) {
                        httpsDowngradedHosts.add(host)
                    }
                    view.loadUrl(originalHttp)
                }
            }

            override fun onReceivedSslError(
                view: WebView?,
                handler: SslErrorHandler?,
                error: SslError?,
            ) {
                // Fail closed on invalid SSL certificates
                handler?.cancel()
            }
        }

        webView.webChromeClient = object : WebChromeClient() {
            override fun onProgressChanged(view: WebView?, newProgress: Int) {
                val p = newProgress.coerceIn(0, 100)
                updateTab(tabId) {
                    it.copy(
                        progress = p,
                        isLoading = p in 1..99,
                        canGoBack = view?.canGoBack() == true,
                        canGoForward = view?.canGoForward() == true,
                    )
                }
            }

            override fun onReceivedTitle(view: WebView?, title: String?) {
                if (!title.isNullOrBlank()) {
                    updateTab(tabId) { it.copy(title = title.trim()) }
                    scheduleSave()
                }
            }

            override fun onShowCustomView(view: View?, callback: CustomViewCallback?) {
                if (view == null || callback == null) {
                    callback?.onCustomViewHidden()
                    return
                }
                notifyFullscreenChanged(true)
                uiCallbacks?.onShowCustomView(view, callback)
            }

            override fun onHideCustomView() {
                notifyFullscreenChanged(false)
                uiCallbacks?.onHideCustomView()
            }

            override fun onShowFileChooser(
                webView: WebView?,
                filePathCallback: ValueCallback<Array<Uri>>?,
                fileChooserParams: FileChooserParams?,
            ): Boolean {
                if (filePathCallback == null) return false
                val cb = uiCallbacks
                if (fileChooserParams == null || cb == null) {
                    filePathCallback.onReceiveValue(null)
                    return false
                }
                cb.onShowFileChooser(filePathCallback, fileChooserParams)
                return true
            }

            override fun onCreateWindow(
                view: WebView?,
                isDialog: Boolean,
                isUserGesture: Boolean,
                resultMsg: Message?,
            ): Boolean {
                val transport = resultMsg?.obj as? WebView.WebViewTransport ?: return false
                val parentTab = _state.value.tabs.firstOrNull { it.id == tabId }
                val childPrivate = parentTab?.isPrivate == true
                val childTor = parentTab?.isTorTab == true

                captureWebViewState(tabId)
                dismissPendingPromptInternal()

                val newTab = BrowserTab(
                    url = "about:blank",
                    title = "Новая вкладка",
                    isPrivate = childPrivate,
                    isTorTab = childTor,
                    isDesktopMode = parentTab?.isDesktopMode == true,
                )
                tabPrivateMap[newTab.id] = newTab.isPrivate
                tabUrlMap[newTab.id] = newTab.url
                scrollYByTab[newTab.id] = 0

                val newWv = ensureWebView(newTab)
                _state.update { st ->
                    val nextTabs = (st.tabs + newTab).map { t ->
                        if (t.id == newTab.id) t else markIfHibernated(t)
                    }
                    st.copy(
                        tabs = nextTabs,
                        activeTabId = newTab.id,
                        activeWebView = newWv,
                        isFullscreen = false,
                        isAtTop = true,
                        pendingPrompt = null,
                    )
                }
                transport.webView = newWv
                resultMsg.sendToTarget()
                scheduleSave()
                return true
            }

            override fun onPermissionRequest(request: PermissionRequest?) {
                if (request == null) return
                val resources = request.resources ?: emptyArray()
                if (resources.contains(PermissionRequest.RESOURCE_PROTECTED_MEDIA_ID)) {
                    request.grant(arrayOf(PermissionRequest.RESOURCE_PROTECTED_MEDIA_ID))
                } else {
                    request.deny()
                }
            }

            override fun onGeolocationPermissionsShowPrompt(
                origin: String?,
                callback: GeolocationPermissions.Callback?,
            ) {
                callback?.invoke(origin, false, false)
            }
        }
    }

    private fun maybeUpgradeUrl(url: String): String {
        if (!settings.current.httpsOnlyMode) return url
        if (!url.startsWith("http://", ignoreCase = true)) return url
        val upgraded = UrlHelper.upgradeHttpToHttps(url, httpsDowngradedHosts)
        if (upgraded != url) {
            pendingHttpsUpgrades[upgraded] = url
        }
        return upgraded
    }

    private fun captureWebViewState(tabId: String, explicitWebView: WebView? = null) {
        val tab = _state.value.tabs.firstOrNull { it.id == tabId } ?: return
        if (tab.isPrivate || tab.isHome) return
        val wv = explicitWebView ?: webViews[tabId] ?: return
        val blob = serializeWebViewState(wv) ?: return
        updateTab(tabId) { it.copy(savedStateBlob = blob) }
    }

    private fun restoreWebViewStateOrLoad(tab: BrowserTab, webView: WebView) {
        val blob = tab.savedStateBlob
        if (!blob.isNullOrBlank()) {
            val bundle = deserializeWebViewState(blob)
            if (bundle != null) {
                val restored = runCatching { webView.restoreState(bundle) != null }.getOrDefault(false)
                if (restored) {
                    return
                }
            }
        }
        webView.loadUrl(tab.url)
    }

    private fun destroyWebViewForTab(tabId: String, purgeHistory: Boolean = false) {
        val wv = webViews.remove(tabId) ?: return
        defaultUserAgents.remove(tabId)
        runCatching {
            wv.stopLoading()
            wv.onPause()
            if (purgeHistory) {
                wv.clearHistory()
                wv.clearCache(true)
            }
            (wv.parent as? ViewGroup)?.removeView(wv)
            wv.removeAllViews()
            wv.destroy()
        }
    }

    private fun cleanupIncognitoAfterClosingLastPrivateTab() {
        if (!MemoryMonitor.hasLoadedWebView) return
        cleanupIncognitoProfileOnly()
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) {
            runCatching {
                CookieManager.getInstance().removeAllCookies(null)
                CookieManager.getInstance().flush()
                WebStorage.getInstance().deleteAllData()
                WebViewDatabase.getInstance(appContext).clearFormData()
            }
        }
    }

    private fun cleanupIncognitoProfileOnly() {
        if (!MemoryMonitor.hasLoadedWebView) return
        if (WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) {
            runCatching {
                ProfileStore.getInstance().deleteProfile(INCOGNITO_PROFILE_NAME)
            }
        }
    }

    private fun syncTabSnapshotMaps(tabs: List<BrowserTab>) {
        tabPrivateMap.clear()
        tabUrlMap.clear()
        for (t in tabs) {
            tabPrivateMap[t.id] = t.isPrivate
            tabUrlMap[t.id] = t.url
        }
    }

    private fun extractHostAndPath(url: String): String {
        return try {
            val uri = URI(url)
            val host = (uri.host ?: "").lowercase()
            val path = uri.rawPath ?: ""
            "$host$path"
        } catch (_: Exception) {
            url.substringBefore('?').substringBefore('#')
        }
    }

    private fun updateTab(tabId: String, transform: (BrowserTab) -> BrowserTab) {
        _state.update { current ->
            current.copy(tabs = current.tabs.map { if (it.id == tabId) transform(it) else it })
        }
    }

    private fun scheduleSave() {
        tabStateStore?.saveAsync(_state.value.tabs, _state.value.activeTabId)
    }

    companion object {
        const val INCOGNITO_PROFILE_NAME = "littlechrome_incognito"
        const val DESKTOP_USER_AGENT =
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"

        private val PDF_SCROLL_FIX_JS = """
            (function() {
              try {
                if (document.getElementById('lc-pdf-scroll-fix')) return;
                var st = document.createElement('style');
                st.id = 'lc-pdf-scroll-fix';
                st.textContent = '#viewerContainer, #viewer, .pdfViewer, .page { overflow-anchor: none !important; }';
                (document.head || document.documentElement).appendChild(st);
              } catch (_) {}
            })();
        """.trimIndent()

        internal fun serializeWebViewState(webView: WebView): String? {
            return runCatching {
                val bundle = Bundle()
                if (webView.saveState(bundle) == null) return@runCatching null
                val parcel = Parcel.obtain()
                try {
                    bundle.writeToParcel(parcel, 0)
                    val bytes = parcel.marshall()
                    if (bytes.isEmpty()) return@runCatching null
                    val encoded = Base64.encodeToString(bytes, Base64.NO_WRAP)
                    encoded.takeIf { it.length <= TabStateStore.MAX_SESSION_STATE_LENGTH }
                } finally {
                    parcel.recycle()
                }
            }.getOrNull()
        }

        /**
         * Safely decodes a Base64-marshalled `Bundle` from `WebView.saveState`,
         * rejecting legacy v1.1.9 GeckoView JSON blobs (`{...}`) or corrupt parcels.
         */
        internal fun deserializeWebViewState(blob: String?): Bundle? {
            if (blob.isNullOrBlank()) return null
            val trimmed = blob.trim()
            // v1.1.9 -> v1.2.0 upgrade safety: GeckoView sessionState was JSON starting with '{'
            if (trimmed.startsWith("{") || trimmed.length > TabStateStore.MAX_SESSION_STATE_LENGTH) {
                return null
            }
            return runCatching {
                val bytes = Base64.decode(trimmed, Base64.DEFAULT)
                if (bytes.isEmpty()) return@runCatching null
                val parcel = Parcel.obtain()
                try {
                    parcel.unmarshall(bytes, 0, bytes.size)
                    parcel.setDataPosition(0)
                    val bundle = Bundle()
                    bundle.readFromParcel(parcel)
                    if (bundle.isEmpty) null else bundle
                } finally {
                    parcel.recycle()
                }
            }.getOrNull()
        }
    }
}
