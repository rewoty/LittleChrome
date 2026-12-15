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
import java.util.UUID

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
) {
    val isHome: Boolean
        get() = UrlHelper.isHomeUrl(url)
}

data class TabsUiState(
    val tabs: List<BrowserTab> = emptyList(),
    val activeTabId: String = "",
    val activeSession: GeckoSession? = null,
    val isFullscreen: Boolean = false,
    val pendingPrompt: PendingLoginPrompt? = null,
) {
    val activeTab: BrowserTab?
        get() = tabs.firstOrNull { it.id == activeTabId } ?: tabs.firstOrNull()
}

class TabManager(
    private val runtime: GeckoRuntime,
    private val settings: BrowserSettings,
) {
    private val sessions = LinkedHashMap<String, GeckoSession>()

    private val _state = MutableStateFlow(TabsUiState())
    val state: StateFlow<TabsUiState> = _state.asStateFlow()

    init {
        openNewTab(url = UrlHelper.HOME_URL, switchTo = true)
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
            if (settings.current.autoHibernateBackgroundTabs) {
                softFreezeOrHibernateExcept(tab.id, updatedTabs, hard = false)
            }
            val session = if (!tab.isHome) ensureSession(tab) else null
            if (session != null) {
                session.loadUri(url)
            }
            _state.value = _state.value.copy(
                tabs = updatedTabs.map { t ->
                    if (t.id == tab.id) t else markIfHibernated(t)
                },
                activeTabId = tab.id,
                activeSession = session,
                pendingPrompt = null,
            )
            updateSessionActiveFlags(tab.id)
        } else {
            _state.value = _state.value.copy(tabs = updatedTabs)
        }
        return tab.id
    }

    fun selectTab(tabId: String, deferLoad: Boolean = false) {
        val currentTabs = _state.value.tabs
        val target = currentTabs.firstOrNull { it.id == tabId } ?: return

        if (settings.current.autoHibernateBackgroundTabs) {
            softFreezeOrHibernateExcept(tabId, currentTabs, hard = false)
        }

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
                if (target.savedState != null) {
                    created.restoreState(target.savedState)
                } else {
                    created.loadUri(target.url)
                }
                created
            }
        }

        _state.value = _state.value.copy(
            tabs = _state.value.tabs.map { t ->
                when {
                    t.id == tabId -> t.copy(isHibernated = false, isSoftFrozen = false)
                    else -> markIfHibernated(t)
                }
            },
            activeTabId = tabId,
            activeSession = session,
            pendingPrompt = null,
        )
        updateSessionActiveFlags(tabId)
    }

    fun closeTab(tabId: String) {
        sessions.remove(tabId)?.let { s ->
            runCatching {
                s.purgeHistory()
                s.close()
            }
        }
        val remaining = _state.value.tabs.filterNot { it.id == tabId }
        if (remaining.isEmpty()) {
            _state.value = _state.value.copy(tabs = emptyList(), activeTabId = "", activeSession = null)
            openNewTab(url = UrlHelper.HOME_URL, switchTo = true)
            return
        }
        val wasActive = _state.value.activeTabId == tabId
        _state.value = _state.value.copy(tabs = remaining)
        if (wasActive) {
            selectTab(remaining.last().id)
        }
    }

    /** Closes all open tabs & sessions and starts fresh with 1 clean Home tab. */
    fun clearAllTabs() {
        for (s in sessions.values) {
            runCatching {
                s.purgeHistory()
                s.close()
            }
        }
        sessions.clear()
        _state.value = TabsUiState()
        openNewTab(url = UrlHelper.HOME_URL, switchTo = true)
    }

    fun setTabTorMode(tabId: String, isTor: Boolean) {
        updateTab(tabId) { it.copy(isTorTab = isTor) }
    }

    fun clearAllTorFlags() {
        val current = _state.value
        if (current.tabs.none { it.isTorTab }) return
        _state.value = current.copy(
            tabs = current.tabs.map { if (it.isTorTab) it.copy(isTorTab = false) else it }
        )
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
                    )
                }
            }
            return
        }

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
                )
            } else {
                tab
            }
        }
        val isActive = _state.value.activeTabId == tabId
        _state.value = _state.value.copy(
            tabs = nextTabs,
            activeSession = if (isActive) session else _state.value.activeSession,
            pendingPrompt = if (isActive) null else _state.value.pendingPrompt,
        )
        session.setActive(isActive)
        session.loadUri(targetUrl)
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
            )
        }
        _state.value = _state.value.copy(activeSession = null, pendingPrompt = null)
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
    }

    fun hibernateTab(tabId: String): Boolean {
        if (tabId == _state.value.activeTabId) return false
        val tab = _state.value.tabs.firstOrNull { it.id == tabId } ?: return false
        if (isProtectedFromSleep(tab)) return false
        val session = sessions[tabId] ?: return false
        // Мягкая заморозка БЕЗ перезагрузки страницы и потери несохранённых данных
        runCatching {
            session.setActive(false)
            session.setPriorityHint(GeckoSession.PRIORITY_DEFAULT)
        }
        updateTab(tabId) { it.copy(isSoftFrozen = !it.isHome, isLoading = false, progress = 0) }
        return true
    }

    fun hibernateInactiveTabs(): Int {
        val activeId = _state.value.activeTabId
        return softFreezeOrHibernateExcept(activeId, _state.value.tabs, hard = true)
    }

    fun dismissPrompt() {
        _state.value.pendingPrompt?.let { prompt ->
            when (prompt) {
                is PendingLoginPrompt.Select -> prompt.onDismiss()
                is PendingLoginPrompt.Save -> prompt.onDismiss()
            }
        }
        _state.value = _state.value.copy(pendingPrompt = null)
    }

    fun closeAllSessions() {
        for (s in sessions.values) {
            runCatching { s.close() }
        }
        sessions.clear()
    }

    private fun softFreezeOrHibernateExcept(keepTabId: String, tabs: List<BrowserTab>, hard: Boolean): Int {
        var count = 0
        // Держим до 2 последних фоновых вкладок в мягкой заморозке (живой DOM + формы + лёгкое TCP/WS без перезагрузки!),
        // а при переполнении или явной глубокой очистке выгружаем старые (кроме «Всегда активных»).
        val maxSoftFrozen = if (hard) 1 else 2
        var keptSoft = 0
        for (tab in tabs.asReversed()) {
            if (tab.id == keepTabId || tab.isHome) continue
            if (isProtectedFromSleep(tab)) continue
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
            .useTrackingProtection(settings.current.trackerBlockerEnabled || tab.isPrivate)
            .suspendMediaWhenInactive(tab.isPrivate)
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
        session.open(runtime)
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
                updateTab(tabId) {
                    it.copy(
                        url = url,
                        title = UrlHelper.displayTitleFor(url, it.title),
                        isPdfHint = if (it.url == url) it.isPdfHint else false,
                    )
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
                        .useTrackingProtection(settings.current.trackerBlockerEnabled || childPrivate)
                        .suspendMediaWhenInactive(childPrivate)
                        .build()
                )
                attachDelegates(newTab.id, childPrivate, newSession)
                sessions[newTab.id] = newSession
                _state.value = _state.value.copy(
                    tabs = _state.value.tabs + newTab,
                    activeTabId = newTab.id,
                    activeSession = newSession,
                )
                return GeckoResult.fromValue(newSession)
            }
        }

        session.progressDelegate = object : GeckoSession.ProgressDelegate {
            override fun onPageStart(session: GeckoSession, url: String) {
                updateTab(tabId) { it.copy(isLoading = true, progress = 12, url = url) }
            }

            override fun onPageStop(session: GeckoSession, success: Boolean) {
                updateTab(tabId) { it.copy(isLoading = false, progress = 100) }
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
                    updateTab(tabId) { it.copy(savedState = sessionState) }
                }
            }
        }

        session.contentDelegate = object : GeckoSession.ContentDelegate {
            override fun onTitleChange(session: GeckoSession, title: String?) {
                if (!title.isNullOrBlank()) {
                    updateTab(tabId) { it.copy(title = title.trim()) }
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
            }

            override fun onKill(session: GeckoSession) {
                sessions.remove(tabId)
                updateTab(tabId) { it.copy(isHibernated = true, isLoading = false) }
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

        // STRICT INCOGNITO PERMISSIONS: deny 100% of tab permissions in Private Mode!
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
                if (isPrivateTab) {
                    return GeckoResult.fromValue(GeckoSession.PermissionDelegate.ContentPermission.VALUE_DENY)
                }
                val decision = when (perm.permission) {
                    GeckoSession.PermissionDelegate.PERMISSION_MEDIA_KEY_SYSTEM_ACCESS,
                    GeckoSession.PermissionDelegate.PERMISSION_AUTOPLAY_AUDIBLE,
                    GeckoSession.PermissionDelegate.PERMISSION_AUTOPLAY_INAUDIBLE ->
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
                val result = GeckoResult<GeckoSession.PromptDelegate.PromptResponse>()
                val opts = request.options.toList()
                if (opts.isEmpty()) {
                    result.complete(request.dismiss())
                    return result
                }
                _state.value = _state.value.copy(
                    pendingPrompt = PendingLoginPrompt.Select(
                        options = opts,
                        onConfirm = { chosen ->
                            _state.value = _state.value.copy(pendingPrompt = null)
                            result.complete(request.confirm(chosen))
                        },
                        onDismiss = {
                            _state.value = _state.value.copy(pendingPrompt = null)
                            result.complete(request.dismiss())
                        },
                    )
                )
                return result
            }

            override fun onLoginSave(
                session: GeckoSession,
                request: GeckoSession.PromptDelegate.AutocompleteRequest<Autocomplete.LoginSaveOption>,
            ): GeckoResult<GeckoSession.PromptDelegate.PromptResponse> {
                val result = GeckoResult<GeckoSession.PromptDelegate.PromptResponse>()
                // Never offer to save credentials in Incognito mode
                val opt = if (isPrivateTab) null else request.options.firstOrNull()
                if (opt == null) {
                    result.complete(request.dismiss())
                    return result
                }
                _state.value = _state.value.copy(
                    pendingPrompt = PendingLoginPrompt.Save(
                        option = opt,
                        onConfirm = {
                            _state.value = _state.value.copy(pendingPrompt = null)
                            result.complete(request.confirm(opt))
                        },
                        onDismiss = {
                            _state.value = _state.value.copy(pendingPrompt = null)
                            result.complete(request.dismiss())
                        },
                    )
                )
                return result
            }
        }
    }

    private fun updateTab(tabId: String, transform: (BrowserTab) -> BrowserTab) {
        val current = _state.value
        val nextTabs = current.tabs.map { if (it.id == tabId) transform(it) else it }
        _state.value = current.copy(tabs = nextTabs)
    }
}
