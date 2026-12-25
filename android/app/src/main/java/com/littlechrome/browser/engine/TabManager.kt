package com.littlechrome.browser.engine

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.mozilla.geckoview.AllowOrDeny
import org.mozilla.geckoview.Autocomplete
import org.mozilla.geckoview.ContentBlocking
import org.mozilla.geckoview.GeckoResult
import org.mozilla.geckoview.GeckoRuntime
import org.mozilla.geckoview.GeckoSession
import org.mozilla.geckoview.GeckoSessionSettings
import java.net.URI
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean

sealed class PendingLoginPrompt {
    data class Select(
        val options: List<Autocomplete.LoginSelectOption>,
        val onConfirm: (Autocomplete.LoginSelectOption) -> Unit,
        val onDismiss: () -> Unit,
    ) : PendingLoginPrompt()

    data class Save(
        val option: Autocomplete.LoginSaveOption,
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
    val savedState: GeckoSession.SessionState? = null,
    val pendingSerializedState: String? = null,
) {
    val isHome: Boolean
        get() = UrlHelper.isHomeUrl(url)
}

data class TabsUiState(
    val tabs: List<BrowserTab> = emptyList(),
    val activeTabId: String = "",
    val activeSession: GeckoSession? = null,
    val isFullscreen: Boolean = false,
    val isAtTop: Boolean = true,
    val pendingPrompt: PendingLoginPrompt? = null,
    val pageLoadFinishedSeq: Long = 0L,
) {
    val activeTab: BrowserTab?
        get() = tabs.firstOrNull { it.id == activeTabId } ?: tabs.firstOrNull()
}

class TabManager(
    private val runtimeProvider: () -> GeckoRuntime,
    private val isRuntimeInitialized: () -> Boolean = { true },
    private val settings: BrowserSettings,
    private val tabStateStore: TabStateStore? = null,
    private val isAudioActive: () -> Boolean = { false },
) {
    private val sessions = LinkedHashMap<String, GeckoSession>()
    private val scrollYByTab = HashMap<String, Int>()

    private val _state = MutableStateFlow(TabsUiState())
    val state: StateFlow<TabsUiState> = _state.asStateFlow()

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
            scrollYByTab[homeTab.id] = 0
            _state.value = TabsUiState(
                tabs = listOf(homeTab),
                activeTabId = homeTab.id,
                activeSession = null,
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
                pendingSerializedState = entry.sessionState,
            )
        }
        scrollYByTab[resolvedActiveId] = 0
        _state.value = TabsUiState(
            tabs = restoredTabs,
            activeTabId = resolvedActiveId,
            activeSession = null,
        )
    }

    /**
     * Called from MainActivity once UI mounts: leaves GeckoRuntime uninitialized when the restored
     * active tab is Home (~35-50 MB startup) and otherwise opens/restores ONLY the active tab,
     * routing Tor tabs through the Tor-first connection flow.
     */
    fun activateInitialTabIfNeeded(
        isTorConnected: Boolean = false,
        onTorPending: ((BrowserTab) -> Unit)? = null,
    ) {
        val current = _state.value
        val active = current.activeTab ?: return
        if (active.isHome || active.isHibernated) return

        val existing = sessions[active.id]
        if (existing != null && existing.isOpen) {
            if (current.activeSession !== existing) {
                _state.value = current.copy(activeSession = existing)
                updateSessionActiveFlags(active.id)
            }
            return
        }

        if (active.isTorTab && !isTorConnected) {
            onTorPending?.invoke(active)
            return
        }

        val session = ensureSession(active)
        val restoredState = restoreTabSessionOrLoad(active, session)
        _state.value = _state.value.copy(
            tabs = _state.value.tabs.map { t ->
                if (t.id == active.id) {
                    t.copy(
                        isHibernated = false,
                        isSoftFrozen = false,
                        pendingSerializedState = null,
                        savedState = restoredState ?: t.savedState,
                    )
                } else {
                    t
                }
            },
            activeSession = session,
            isAtTop = (scrollYByTab[active.id] ?: 0) <= 2,
        )
        updateSessionActiveFlags(active.id)
    }

    private fun restoreTabSessionOrLoad(
        tab: BrowserTab,
        session: GeckoSession,
    ): GeckoSession.SessionState? {
        val existingSaved = tab.savedState
        if (existingSaved != null) {
            session.restoreState(existingSaved)
            return existingSaved
        }
        val serialized = tab.pendingSerializedState
        if (!serialized.isNullOrBlank()) {
            val parsed = runCatching {
                GeckoSession.SessionState.fromString(serialized)
            }.getOrNull()
            if (parsed != null) {
                session.restoreState(parsed)
                return parsed
            }
        }
        session.loadUri(tab.url)
        return null
    }

    fun openNewTab(
        url: String = UrlHelper.HOME_URL,
        isPrivate: Boolean = false,
        switchTo: Boolean = true,
        isPdfHint: Boolean = false,
        isTorTab: Boolean = false,
    ): String {
        val tab = BrowserTab(
            url = url,
            title = UrlHelper.displayTitleFor(url, null),
            isPrivate = isPrivate,
            isTorTab = isTorTab,
            isPdfHint = isPdfHint,
        )
        val updatedTabs = _state.value.tabs + tab

        if (switchTo) {
            dismissPendingPromptInternal()
            if (settings.current.autoHibernateBackgroundTabs) {
                softFreezeOrHibernateExcept(tab.id, updatedTabs, hard = false)
            }
            val session = if (!tab.isHome) ensureSession(tab) else null
            if (session != null) {
                session.loadUri(url)
            }
            scrollYByTab[tab.id] = 0
            _state.value = _state.value.copy(
                tabs = updatedTabs.map { t ->
                    if (t.id == tab.id) t else markIfHibernated(t)
                },
                activeTabId = tab.id,
                activeSession = session,
                isFullscreen = false,
                isAtTop = true,
                pendingPrompt = null,
            )
            updateSessionActiveFlags(tab.id)
        } else {
            _state.value = _state.value.copy(tabs = updatedTabs)
        }
        scheduleSave()
        return tab.id
    }

    fun selectTab(tabId: String, deferLoad: Boolean = false) {
        val currentTabs = _state.value.tabs
        val target = currentTabs.firstOrNull { it.id == tabId } ?: return
        dismissPendingPromptInternal()

        if (settings.current.autoHibernateBackgroundTabs) {
            softFreezeOrHibernateExcept(tabId, currentTabs, hard = false)
        }

        var restoredState: GeckoSession.SessionState? = target.savedState
        var consumedPending = false
        val session = if (target.isHome || deferLoad) {
            if (deferLoad) {
                sessions.remove(tabId)?.let { runCatching { it.close() } }
            }
            null
        } else {
            val existing = sessions[tabId]
            if (existing != null && existing.isOpen) {
                existing
            } else {
                val created = ensureSession(target)
                restoredState = restoreTabSessionOrLoad(target, created)
                consumedPending = true
                created
            }
        }

        val atTop = if (target.isHome) true else (scrollYByTab[tabId] ?: 0) <= 2
        _state.value = _state.value.copy(
            tabs = _state.value.tabs.map { t ->
                when {
                    t.id == tabId -> t.copy(
                        isHibernated = false,
                        isSoftFrozen = false,
                        savedState = restoredState ?: t.savedState,
                        pendingSerializedState = if (consumedPending) null else t.pendingSerializedState,
                    )
                    else -> markIfHibernated(t)
                }
            },
            activeTabId = tabId,
            activeSession = session,
            isFullscreen = false,
            isAtTop = atTop,
            pendingPrompt = null,
        )
        updateSessionActiveFlags(tabId)
        scheduleSave()
    }

    fun closeTab(tabId: String) {
        val wasActive = _state.value.activeTabId == tabId
        if (wasActive) {
            dismissPendingPromptInternal()
        }
        scrollYByTab.remove(tabId)
        sessions.remove(tabId)?.let { s ->
            runCatching {
                s.purgeHistory()
                s.close()
            }
        }
        val remaining = _state.value.tabs.filterNot { it.id == tabId }
        if (remaining.isEmpty()) {
            _state.value = _state.value.copy(
                tabs = emptyList(),
                activeTabId = "",
                activeSession = null,
                isFullscreen = false,
                isAtTop = true,
                pendingPrompt = null,
            )
            openNewTab(url = UrlHelper.HOME_URL, switchTo = true)
            return
        }
        _state.value = _state.value.copy(tabs = remaining)
        if (wasActive) {
            selectTab(remaining.last().id)
        } else {
            scheduleSave()
        }
    }

    /** Closes all open tabs & sessions and starts fresh with 1 clean Home tab. */
    fun clearAllTabs() {
        dismissPendingPromptInternal()
        for (s in sessions.values) {
            runCatching {
                s.purgeHistory()
                s.close()
            }
        }
        sessions.clear()
        scrollYByTab.clear()
        val homeTab = BrowserTab(
            url = UrlHelper.HOME_URL,
            title = UrlHelper.displayTitleFor(UrlHelper.HOME_URL, null),
        )
        scrollYByTab[homeTab.id] = 0
        _state.value = TabsUiState(
            tabs = listOf(homeTab),
            activeTabId = homeTab.id,
            activeSession = null,
        )
        tabStateStore?.clear()
    }

    fun setTabTorMode(tabId: String, isTor: Boolean) {
        updateTab(tabId) { it.copy(isTorTab = isTor) }
        scheduleSave()
    }

    fun clearAllTorFlags() {
        val current = _state.value
        if (current.tabs.none { it.isTorTab }) return
        _state.value = current.copy(
            tabs = current.tabs.map { if (it.isTorTab) it.copy(isTorTab = false) else it }
        )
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
                sessions.remove(tabId)?.let { runCatching { it.close() } }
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
                        savedState = null,
                        pendingSerializedState = null,
                    )
                }
            }
            scheduleSave()
            return
        }

        val isActive = _state.value.activeTabId == tabId
        if (isActive) {
            dismissPendingPromptInternal()
        }
        scrollYByTab[tabId] = 0
        val session = ensureSession(target)
        val nextTorFlag = isTorTab ?: target.isTorTab
        val nextTabs = _state.value.tabs.map { tab ->
            if (tab.id == tabId) {
                tab.copy(
                    url = targetUrl,
                    title = UrlHelper.displayTitleFor(targetUrl, tab.title),
                    isTorTab = nextTorFlag,
                    isHibernated = false,
                    isSoftFrozen = false,
                    isPdfHint = false,
                    isLoading = true,
                    progress = 10,
                    savedState = null,
                    pendingSerializedState = null,
                )
            } else {
                tab
            }
        }
        _state.value = _state.value.copy(
            tabs = nextTabs,
            activeSession = if (isActive) session else _state.value.activeSession,
            isAtTop = if (isActive) true else _state.value.isAtTop,
            pendingPrompt = if (isActive) null else _state.value.pendingPrompt,
        )
        session.setActive(isActive)
        session.loadUri(targetUrl)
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
        sessions.remove(active.id)?.let { runCatching { it.close() } }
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
                savedState = null,
                pendingSerializedState = null,
            )
        }
        _state.value = _state.value.copy(
            activeSession = null,
            isFullscreen = false,
            isAtTop = true,
            pendingPrompt = null,
        )
        scheduleSave()
    }

    fun exitFullscreen() {
        val active = _state.value.activeTab
        if (active != null) {
            runCatching { sessions[active.id]?.exitFullScreen() }
        }
        if (_state.value.isFullscreen) {
            _state.value = _state.value.copy(isFullscreen = false)
        }
    }

    fun reloadActiveTab() {
        val active = _state.value.activeTab ?: return
        val session = sessions[active.id] ?: return
        session.reload()
    }

    fun goBack(): Boolean {
        val active = _state.value.activeTab ?: return false
        val session = sessions[active.id]
        if (session != null && active.canGoBack) {
            session.goBack()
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
        sessions[active.id]?.goForward()
    }

    fun reloadOrStop() {
        val active = _state.value.activeTab ?: return
        val session = sessions[active.id] ?: return
        if (active.isLoading) {
            session.stop()
        } else {
            session.reload()
        }
    }

    fun toggleDesktopMode() {
        val active = _state.value.activeTab ?: return
        val nextDesktop = !active.isDesktopMode
        updateTab(active.id) { it.copy(isDesktopMode = nextDesktop) }
        scheduleSave()
        val session = sessions[active.id] ?: return
        session.settings.userAgentMode = if (nextDesktop) {
            GeckoSessionSettings.USER_AGENT_MODE_DESKTOP
        } else {
            GeckoSessionSettings.USER_AGENT_MODE_MOBILE
        }
        session.settings.viewportMode = if (nextDesktop) {
            GeckoSessionSettings.VIEWPORT_MODE_DESKTOP
        } else {
            GeckoSessionSettings.VIEWPORT_MODE_MOBILE
        }
        session.reload()
    }

    fun isActiveTabPdf(): Boolean {
        val tab = _state.value.activeTab ?: return false
        return isPdfTab(tab)
    }

    private fun isPdfTab(tab: BrowserTab): Boolean {
        if (tab.isHome) return false
        if (tab.isPdfHint) return true

        val lowerUrl = tab.url.trim().lowercase()
        val lowerTitle = tab.title.trim().lowercase()
        val pathPart = lowerUrl.substringBefore('#').substringBefore('?')

        if (pathPart.endsWith(".pdf") || lowerUrl.endsWith(".pdf")) return true
        if (lowerUrl.contains("pdf.js") || lowerUrl.contains("application/pdf")) return true
        if (lowerUrl.startsWith("content://") && (lowerUrl.contains(".pdf") || lowerUrl.contains("pdf"))) {
            return true
        }
        if (lowerUrl.contains(".pdf?") ||
            lowerUrl.contains(".pdf#") ||
            lowerUrl.contains(".pdf&") ||
            lowerUrl.contains("%2epdf")
        ) {
            return true
        }
        if (lowerTitle.endsWith(".pdf")) return true

        return false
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
        val session = sessions.remove(tabId) ?: return false
        runCatching {
            session.setActive(false)
            session.close()
        }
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
        if (!isRuntimeInitialized()) return 0
        val activeId = _state.value.activeTabId
        return softFreezeOrHibernateExcept(activeId, _state.value.tabs, hard = true)
    }

    fun onAppBackgrounded() {
        if (isRuntimeInitialized()) {
            val activeId = _state.value.activeTabId
            softFreezeOrHibernateExcept(activeId, _state.value.tabs, hard = true)
            val activeTab = _state.value.activeTab
            val activeSession = _state.value.activeSession ?: sessions[activeId]
            if (activeSession != null &&
                activeSession.isOpen &&
                activeTab != null &&
                !activeTab.isHome &&
                !isAudioActive() &&
                !isProtectedFromSleep(activeTab)
            ) {
                runCatching {
                    activeSession.setActive(false)
                    activeSession.setPriorityHint(GeckoSession.PRIORITY_DEFAULT)
                }
            }
        }
        tabStateStore?.flushNow(_state.value.tabs, _state.value.activeTabId)
    }

    fun onAppForegrounded() {
        if (!isRuntimeInitialized()) return
        val activeId = _state.value.activeTabId
        val activeTab = _state.value.activeTab
        val activeSession = _state.value.activeSession ?: sessions[activeId]
        if (activeSession != null &&
            activeSession.isOpen &&
            activeTab != null &&
            !activeTab.isHome
        ) {
            runCatching {
                activeSession.setActive(true)
                activeSession.setPriorityHint(GeckoSession.PRIORITY_HIGH)
            }
        }
        updateSessionActiveFlags(activeId)
    }

    fun dismissPrompt() {
        dismissPendingPromptInternal()
    }

    private fun dismissPendingPromptInternal() {
        val existing = _state.value.pendingPrompt ?: return
        _state.value = _state.value.copy(pendingPrompt = null)
        runCatching {
            when (existing) {
                is PendingLoginPrompt.Select -> existing.onDismiss()
                is PendingLoginPrompt.Save -> existing.onDismiss()
            }
        }
    }

    fun closeAllSessions() {
        for (s in sessions.values) {
            runCatching { s.close() }
        }
        sessions.clear()
    }

    private fun softFreezeOrHibernateExcept(keepTabId: String, tabs: List<BrowserTab>, hard: Boolean): Int {
        var count = 0
        var keptSoft = 0
        for (tab in tabs.asReversed()) {
            if (tab.id == keepTabId || tab.isHome) continue
            val protectedTab = isProtectedFromSleep(tab)
            if (protectedTab) continue
            val maxSoftFrozen = if (hard || !protectedTab) 0 else 1
            val s = sessions[tab.id] ?: continue
            if (keptSoft < maxSoftFrozen && s.isOpen) {
                runCatching {
                    s.setActive(false)
                    s.setPriorityHint(GeckoSession.PRIORITY_DEFAULT)
                }
                keptSoft++
                count++
            } else {
                sessions.remove(tab.id)
                runCatching {
                    s.setActive(false)
                    s.close()
                }
                count++
            }
        }
        if (count > 0) {
            _state.value = _state.value.copy(
                tabs = _state.value.tabs.map { t ->
                    if (t.id == keepTabId) t else markIfHibernated(t)
                }
            )
            scheduleSave()
        }
        return count
    }

    private fun markIfHibernated(tab: BrowserTab): BrowserTab {
        if (tab.isHome) return tab
        if (isProtectedFromSleep(tab)) return tab.copy(isHibernated = false, isSoftFrozen = false)
        val hasOpenSession = sessions[tab.id]?.isOpen == true
        return if (!hasOpenSession) {
            tab.copy(isHibernated = true, isSoftFrozen = false, isLoading = false, progress = 0)
        } else {
            tab.copy(isHibernated = false, isSoftFrozen = true)
        }
    }

    private fun updateSessionActiveFlags(activeId: String) {
        val tabsById = _state.value.tabs.associateBy { it.id }
        for ((id, session) in sessions) {
            val tab = tabsById[id]
            val keepActive = id == activeId || (tab != null && isProtectedFromSleep(tab))
            runCatching {
                session.setActive(keepActive)
                session.setPriorityHint(
                    if (keepActive) GeckoSession.PRIORITY_HIGH else GeckoSession.PRIORITY_DEFAULT
                )
            }
        }
    }

    private fun ensureSession(tab: BrowserTab): GeckoSession {
        val existing = sessions[tab.id]
        if (existing != null && existing.isOpen) {
            return existing
        }
        val sessionSettings = GeckoSessionSettings.Builder()
            .usePrivateMode(tab.isPrivate)
            .useTrackingProtection(settings.current.trackerBlockerEnabled)
            .suspendMediaWhenInactive(!isProtectedFromSleep(tab))
            .userAgentMode(
                if (tab.isDesktopMode) GeckoSessionSettings.USER_AGENT_MODE_DESKTOP
                else GeckoSessionSettings.USER_AGENT_MODE_MOBILE
            )
            .viewportMode(
                if (tab.isDesktopMode) GeckoSessionSettings.VIEWPORT_MODE_DESKTOP
                else GeckoSessionSettings.VIEWPORT_MODE_MOBILE
            )
            .build()

        val session = GeckoSession(sessionSettings)
        attachDelegates(tab.id, tab.isPrivate, session)
        session.open(runtimeProvider())
        sessions[tab.id] = session
        return session
    }

    private fun attachDelegates(tabId: String, isPrivateTab: Boolean, session: GeckoSession) {
        session.navigationDelegate = object : GeckoSession.NavigationDelegate {
            override fun onLocationChange(
                session: GeckoSession,
                url: String?,
                perms: List<GeckoSession.PermissionDelegate.ContentPermission>,
                hasUserGesture: Boolean,
            ) {
                if (url.isNullOrBlank()) return
                val prevUrl = _state.value.tabs.firstOrNull { it.id == tabId }?.url
                if (tabId == _state.value.activeTabId &&
                    prevUrl != null &&
                    extractHostAndPath(prevUrl) != extractHostAndPath(url)
                ) {
                    dismissPendingPromptInternal()
                }
                updateTab(tabId) {
                    it.copy(
                        url = url,
                        title = UrlHelper.displayTitleFor(url, it.title),
                        isPdfHint = if (it.url == url) it.isPdfHint else false,
                    )
                }
                if (prevUrl != url) {
                    scheduleSave()
                }
            }

            override fun onCanGoBack(session: GeckoSession, canGoBack: Boolean) {
                updateTab(tabId) { it.copy(canGoBack = canGoBack) }
            }

            override fun onCanGoForward(session: GeckoSession, canGoForward: Boolean) {
                updateTab(tabId) { it.copy(canGoForward = canGoForward) }
            }

            override fun onLoadRequest(
                session: GeckoSession,
                request: GeckoSession.NavigationDelegate.LoadRequest,
            ): GeckoResult<AllowOrDeny> {
                if ((settings.current.trackerBlockerEnabled || isPrivateTab) &&
                    UrlHelper.isBlockedTrackerUrl(request.uri, isPrivateTab)
                ) {
                    updateTab(tabId) { it.copy(blockedTrackers = it.blockedTrackers + 1) }
                    return GeckoResult.fromValue(AllowOrDeny.DENY)
                }
                return GeckoResult.fromValue(AllowOrDeny.ALLOW)
            }

            override fun onSubframeLoadRequest(
                session: GeckoSession,
                request: GeckoSession.NavigationDelegate.LoadRequest,
            ): GeckoResult<AllowOrDeny> {
                if ((settings.current.trackerBlockerEnabled || isPrivateTab) &&
                    UrlHelper.isBlockedTrackerUrl(request.uri, isPrivateTab)
                ) {
                    updateTab(tabId) { it.copy(blockedTrackers = it.blockedTrackers + 1) }
                    return GeckoResult.fromValue(AllowOrDeny.DENY)
                }
                return GeckoResult.fromValue(AllowOrDeny.ALLOW)
            }

            override fun onNewSession(
                session: GeckoSession,
                uri: String,
            ): GeckoResult<GeckoSession> {
                val parentTab = _state.value.tabs.firstOrNull { it.id == tabId }
                val childPrivate = parentTab?.isPrivate == true
                val childTor = parentTab?.isTorTab == true
                val newTab = BrowserTab(
                    url = uri,
                    title = UrlHelper.displayTitleFor(uri, null),
                    isPrivate = childPrivate,
                    isTorTab = childTor,
                )
                val newSession = GeckoSession(
                    GeckoSessionSettings.Builder()
                        .usePrivateMode(childPrivate)
                        .useTrackingProtection(settings.current.trackerBlockerEnabled)
                        .suspendMediaWhenInactive(!isProtectedFromSleep(newTab))
                        .build()
                )
                dismissPendingPromptInternal()
                attachDelegates(newTab.id, childPrivate, newSession)
                sessions[newTab.id] = newSession
                scrollYByTab[newTab.id] = 0
                _state.value = _state.value.copy(
                    tabs = _state.value.tabs + newTab,
                    activeTabId = newTab.id,
                    activeSession = newSession,
                    isFullscreen = false,
                    isAtTop = true,
                    pendingPrompt = null,
                )
                updateSessionActiveFlags(newTab.id)
                scheduleSave()
                return GeckoResult.fromValue(newSession)
            }
        }

        session.progressDelegate = object : GeckoSession.ProgressDelegate {
            override fun onPageStart(session: GeckoSession, url: String) {
                scrollYByTab[tabId] = 0
                if (tabId == _state.value.activeTabId) {
                    dismissPendingPromptInternal()
                    if (!_state.value.isAtTop) {
                        _state.value = _state.value.copy(isAtTop = true)
                    }
                }
                updateTab(tabId) { it.copy(isLoading = true, progress = 12, url = url) }
            }

            override fun onPageStop(session: GeckoSession, success: Boolean) {
                updateTab(tabId) { it.copy(isLoading = false, progress = 100) }
                if (tabId == _state.value.activeTabId) {
                    val active = _state.value.activeTab
                    if (active != null && !active.isHome) {
                        _state.value = _state.value.copy(
                            pageLoadFinishedSeq = _state.value.pageLoadFinishedSeq + 1L
                        )
                    }
                }
            }

            override fun onProgressChange(session: GeckoSession, progress: Int) {
                updateTab(tabId) { it.copy(progress = progress, isLoading = progress in 1..99) }
            }

            override fun onSecurityChange(
                session: GeckoSession,
                securityInfo: GeckoSession.ProgressDelegate.SecurityInformation,
            ) {
                updateTab(tabId) { it.copy(isSecure = securityInfo.isSecure) }
            }

            override fun onSessionStateChange(
                session: GeckoSession,
                sessionState: GeckoSession.SessionState,
            ) {
                // Never cache private tab session state
                if (!isPrivateTab) {
                    updateTab(tabId) {
                        it.copy(
                            savedState = sessionState,
                            pendingSerializedState = null,
                        )
                    }
                    scheduleSave()
                }
            }
        }

        session.contentDelegate = object : GeckoSession.ContentDelegate {
            override fun onTitleChange(session: GeckoSession, title: String?) {
                if (!title.isNullOrBlank()) {
                    updateTab(tabId) { it.copy(title = title.trim()) }
                    scheduleSave()
                }
            }

            override fun onFullScreen(session: GeckoSession, fullScreen: Boolean) {
                if (tabId == _state.value.activeTabId) {
                    _state.value = _state.value.copy(isFullscreen = fullScreen)
                }
            }

            override fun onCrash(session: GeckoSession) {
                sessions.remove(tabId)
                updateTab(tabId) { it.copy(isHibernated = true, isLoading = false) }
                scheduleSave()
            }

            override fun onKill(session: GeckoSession) {
                sessions.remove(tabId)
                updateTab(tabId) { it.copy(isHibernated = true, isLoading = false) }
                scheduleSave()
            }
        }

        session.contentBlockingDelegate = object : ContentBlocking.Delegate {
            override fun onContentBlocked(
                session: GeckoSession,
                event: ContentBlocking.BlockEvent,
            ) {
                updateTab(tabId) { it.copy(blockedTrackers = it.blockedTrackers + 1) }
            }
        }

        session.scrollDelegate = object : GeckoSession.ScrollDelegate {
            override fun onScrollChanged(session: GeckoSession, scrollX: Int, scrollY: Int) {
                scrollYByTab[tabId] = scrollY
                if (tabId == _state.value.activeTabId) {
                    val atTop = scrollY <= 2
                    if (_state.value.isAtTop != atTop) {
                        _state.value = _state.value.copy(isAtTop = atTop)
                    }
                }
            }
        }

        // Privacy-safe permissions: allow DRM (Widevine), media autoplay & storage access
        // (including in Private Mode so video players & VK work cleanly), while denying
        // location, camera, microphone, notifications and all other sensitive permissions.
        session.permissionDelegate = object : GeckoSession.PermissionDelegate {
            override fun onAndroidPermissionsRequest(
                session: GeckoSession,
                permissions: Array<out String>?,
                callback: GeckoSession.PermissionDelegate.Callback,
            ) {
                callback.reject()
            }

            override fun onMediaPermissionRequest(
                session: GeckoSession,
                uri: String,
                video: Array<out GeckoSession.PermissionDelegate.MediaSource>?,
                audio: Array<out GeckoSession.PermissionDelegate.MediaSource>?,
                callback: GeckoSession.PermissionDelegate.MediaCallback,
            ) {
                callback.reject()
            }

            override fun onContentPermissionRequest(
                session: GeckoSession,
                perm: GeckoSession.PermissionDelegate.ContentPermission,
            ): GeckoResult<Int> {
                val decision = when (perm.permission) {
                    GeckoSession.PermissionDelegate.PERMISSION_MEDIA_KEY_SYSTEM_ACCESS,
                    GeckoSession.PermissionDelegate.PERMISSION_AUTOPLAY_AUDIBLE,
                    GeckoSession.PermissionDelegate.PERMISSION_AUTOPLAY_INAUDIBLE,
                    GeckoSession.PermissionDelegate.PERMISSION_STORAGE_ACCESS ->
                        GeckoSession.PermissionDelegate.ContentPermission.VALUE_ALLOW
                    else ->
                        GeckoSession.PermissionDelegate.ContentPermission.VALUE_DENY
                }
                return GeckoResult.fromValue(decision)
            }
        }

        session.promptDelegate = object : GeckoSession.PromptDelegate {
            override fun onLoginSelect(
                session: GeckoSession,
                request: GeckoSession.PromptDelegate.AutocompleteRequest<Autocomplete.LoginSelectOption>,
            ): GeckoResult<GeckoSession.PromptDelegate.PromptResponse> {
                // Always resolve any stale prompt cleanly so GeckoView's prompt actor never wedges
                // during multi-step logins (e.g. Google email -> password).
                dismissPendingPromptInternal()
                val result = GeckoResult<GeckoSession.PromptDelegate.PromptResponse>()
                val opts = request.options.toList()
                if (opts.isEmpty()) {
                    result.complete(request.dismiss())
                    return result
                }
                val completed = AtomicBoolean(false)
                _state.value = _state.value.copy(
                    pendingPrompt = PendingLoginPrompt.Select(
                        options = opts,
                        onConfirm = { chosen ->
                            if (completed.compareAndSet(false, true)) {
                                _state.value = _state.value.copy(pendingPrompt = null)
                                result.complete(request.confirm(chosen))
                            }
                        },
                        onDismiss = {
                            if (completed.compareAndSet(false, true)) {
                                _state.value = _state.value.copy(pendingPrompt = null)
                                result.complete(request.dismiss())
                            }
                        },
                    )
                )
                return result
            }

            override fun onLoginSave(
                session: GeckoSession,
                request: GeckoSession.PromptDelegate.AutocompleteRequest<Autocomplete.LoginSaveOption>,
            ): GeckoResult<GeckoSession.PromptDelegate.PromptResponse> {
                dismissPendingPromptInternal()
                val result = GeckoResult<GeckoSession.PromptDelegate.PromptResponse>()
                // Never offer to save credentials in Incognito mode
                val opt = if (isPrivateTab) null else request.options.firstOrNull()
                if (opt == null) {
                    result.complete(request.dismiss())
                    return result
                }
                val completed = AtomicBoolean(false)
                _state.value = _state.value.copy(
                    pendingPrompt = PendingLoginPrompt.Save(
                        option = opt,
                        onConfirm = {
                            if (completed.compareAndSet(false, true)) {
                                _state.value = _state.value.copy(pendingPrompt = null)
                                result.complete(request.confirm(opt))
                            }
                        },
                        onDismiss = {
                            if (completed.compareAndSet(false, true)) {
                                _state.value = _state.value.copy(pendingPrompt = null)
                                result.complete(request.dismiss())
                            }
                        },
                    )
                )
                return result
            }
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
        val current = _state.value
        val nextTabs = current.tabs.map { if (it.id == tabId) transform(it) else it }
        _state.value = current.copy(tabs = nextTabs)
    }

    private fun scheduleSave() {
        tabStateStore?.saveAsync(_state.value.tabs, _state.value.activeTabId)
    }
}
