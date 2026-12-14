package com.littlechrome.browser

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.view.View
import android.view.ViewGroup
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.ArrowForward
import androidx.compose.material.icons.rounded.AccountCircle
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import com.littlechrome.browser.engine.BrowserSettingsState
import com.littlechrome.browser.engine.LittleChromeNative
import com.littlechrome.browser.engine.MemorySnapshot
import com.littlechrome.browser.engine.PendingLoginPrompt
import com.littlechrome.browser.engine.UrlHelper
import com.littlechrome.browser.ui.HomeScreen
import com.littlechrome.browser.ui.LittleChromeIcons
import com.littlechrome.browser.ui.LittleChromeTheme
import com.littlechrome.browser.ui.SettingsScreen
import com.littlechrome.browser.ui.TabSwitcherScreen
import com.littlechrome.browser.ui.VaultScreen
import com.littlechrome.browser.ui.isColorLight
import com.littlechrome.browser.ui.parseHexColor
import com.littlechrome.browser.ui.resolveThemeIsLight
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.mozilla.geckoview.GeckoSession
import org.mozilla.geckoview.GeckoView

private enum class ActiveScreen {
    BROWSER,
    TABS,
    SETTINGS,
    VAULT,
}

class MainActivity : ComponentActivity() {

    private val app: LittleChromeApp
        get() = application as LittleChromeApp

    private val activeScreenState = mutableStateOf(ActiveScreen.BROWSER)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        handleIncomingIntent(intent)

        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    if (activeScreenState.value != ActiveScreen.BROWSER) {
                        activeScreenState.value = ActiveScreen.BROWSER
                        return
                    }
                    if (!app.tabManager.goBack()) {
                        moveTaskToBack(true)
                    }
                }
            },
        )

        setContent {
            val settings by app.settings.state.collectAsState()
            val tabsState by app.tabManager.state.collectAsState()
            val vaultState by app.vaultManager.state.collectAsState()
            val snackbarHostState = remember { SnackbarHostState() }
            val scope = rememberCoroutineScope()

            var memorySnapshot by remember { mutableStateOf(MemorySnapshot(totalPssMb = 1, privateDirtyMb = 1, processCount = 1)) }
            var isCleaningMemory by remember { mutableStateOf(false) }
            var lastCleanSummary by remember { mutableStateOf<String?>(null) }
            var autoCleanNextAtMs by remember { mutableLongStateOf(0L) }
            var lastCrashReport by remember { mutableStateOf(app.consumeLastCrashLog()) }

            fun updateSettingsAndApply(transform: (BrowserSettingsState) -> BrowserSettingsState) {
                val prev = app.settings.current
                app.settings.update(transform)
                val next = app.settings.current
                if (next.themeMode != prev.themeMode) {
                    app.applyThemeRuntime(next.themeMode)
                }
                if (next.dnsProvider != prev.dnsProvider ||
                    next.customDohUri != prev.customDohUri ||
                    next.torOnionProxyEnabled != prev.torOnionProxyEnabled ||
                    next.torProxyHost != prev.torProxyHost ||
                    next.torProxyPort != prev.torProxyPort ||
                    next.httpsOnlyMode != prev.httpsOnlyMode ||
                    next.doNotTrackEnabled != prev.doNotTrackEnabled
                ) {
                    app.applyNetworkAndPrivacyRuntime(next)
                }
                if (next.autoTranslateEnabled != prev.autoTranslateEnabled ||
                    next.translateTargetLang != prev.translateTargetLang
                ) {
                    app.pushTranslatorConfig(next.autoTranslateEnabled, next.translateTargetLang)
                }
            }

            fun triggerMemoryClean(isAuto: Boolean) {
                if (isCleaningMemory) return
                scope.launch {
                    isCleaningMemory = true
                    val result = app.memoryMonitor.cleanMemory(
                        application = app,
                        runtime = app.geckoRuntime,
                        hibernateBackgroundTabs = { app.tabManager.hibernateInactiveTabs() },
                        clearDiskCaches = !isAuto,
                    )
                    memorySnapshot = withContext(Dispatchers.IO) { app.memoryMonitor.sampleMemory() }
                    val summary = if (result.freedMb > 0) {
                        "−${result.freedMb} МБ (сейчас ${result.afterMb} МБ)"
                    } else {
                        "Оптимизировано (${result.afterMb} МБ)"
                    }
                    lastCleanSummary = summary
                    isCleaningMemory = false
                    if (!isAuto) {
                        snackbarHostState.showSnackbar(
                            "Память очищена: $summary" +
                                if (result.hibernatedTabs > 0) " · усыплено вкладок: ${result.hibernatedTabs}" else ""
                        )
                    }
                }
            }

            // Live RAM badge poller + stateful Rust AndroidMemoryGovernor tick (every 3s on IO dispatcher)
            LaunchedEffect(Unit) {
                while (isActive) {
                    val snap = withContext(Dispatchers.IO) { app.memoryMonitor.sampleMemory() }
                    memorySnapshot = snap
                    if (!isCleaningMemory) {
                        val activeTabs = app.tabManager.state.value.tabs.count { !it.isHibernated }
                        val action = LittleChromeNative.governorTick(
                            pssMb = snap.totalPssMb,
                            privateDirtyMb = snap.privateDirtyMb,
                            activeTabs = activeTabs,
                        )
                        if ((action and LittleChromeNative.GOVERNOR_ACTION_DEEP_CLEAN) != 0) {
                            triggerMemoryClean(isAuto = true)
                        } else if ((action and LittleChromeNative.GOVERNOR_ACTION_HEAP_MINIMIZE) != 0) {
                            app.memoryMonitor.softHeapMinimize(app)
                        } else if ((action and LittleChromeNative.GOVERNOR_ACTION_RECLAIM_HEAP) != 0) {
                            withContext(Dispatchers.Default) {
                                LittleChromeNative.reclaimNativeHeap()
                            }
                        }
                    }
                    delay(3_000L)
                }
            }

            // Configurable Auto-Clean Memory timer (seconds / minutes / hours + live countdown)
            LaunchedEffect(settings.autoCleanEnabled, settings.autoCleanIntervalSeconds) {
                if (!settings.autoCleanEnabled) {
                    autoCleanNextAtMs = 0L
                    return@LaunchedEffect
                }
                val intervalMs = settings.autoCleanIntervalSeconds.coerceIn(5, 86400) * 1_000L
                while (isActive) {
                    autoCleanNextAtMs = System.currentTimeMillis() + intervalMs
                    delay(intervalMs)
                    triggerMemoryClean(isAuto = true)
                }
            }

            // Background tab sleep timer matching Windows `littlechrome.memorySaver.idleMinutes`
            LaunchedEffect(settings.autoHibernateBackgroundTabs, settings.tabSleepIdleMinutes) {
                if (!settings.autoHibernateBackgroundTabs) return@LaunchedEffect
                val sleepMs = settings.tabSleepIdleMinutes.coerceIn(1, 60) * 60_000L
                while (isActive) {
                    delay(sleepMs)
                    app.tabManager.hibernateInactiveTabs()
                }
            }

            val isLightTheme = resolveThemeIsLight(settings.themeMode)
            SideEffect {
                val controller = WindowCompat.getInsetsController(window, window.decorView)
                controller.isAppearanceLightStatusBars = isLightTheme
                controller.isAppearanceLightNavigationBars = isLightTheme
            }

            LittleChromeTheme(themeMode = settings.themeMode) {
                if (!lastCrashReport.isNullOrBlank()) {
                    val report = lastCrashReport!!
                    AlertDialog(
                        onDismissRequest = { lastCrashReport = null },
                        title = { Text("Отчёт о предыдущем сбое") },
                        text = { Text(text = report.take(1200), fontSize = 11.sp) },
                        confirmButton = {
                            Button(
                                onClick = {
                                    val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                                    cm.setPrimaryClip(ClipData.newPlainText("LittleChrome Crash", report))
                                    Toast.makeText(this@MainActivity, "Отчёт скопирован", Toast.LENGTH_SHORT).show()
                                    lastCrashReport = null
                                }
                            ) { Text("Копировать") }
                        },
                        dismissButton = {
                            TextButton(onClick = { lastCrashReport = null }) { Text("Закрыть") }
                        },
                    )
                }

                when (activeScreenState.value) {
                    ActiveScreen.TABS -> {
                        TabSwitcherScreen(
                            tabs = tabsState.tabs,
                            activeTabId = tabsState.activeTabId,
                            ramDisplayMb = memorySnapshot.displayMb,
                            onSelectTab = { id ->
                                app.tabManager.selectTab(id)
                                activeScreenState.value = ActiveScreen.BROWSER
                            },
                            onCloseTab = { id ->
                                app.tabManager.closeTab(id)
                                if (settings.autoCleanOnTabClose) {
                                    triggerMemoryClean(isAuto = true)
                                }
                            },
                            onHibernateTab = { id ->
                                app.tabManager.hibernateTab(id)
                                scope.launch {
                                    memorySnapshot = withContext(Dispatchers.IO) { app.memoryMonitor.sampleMemory() }
                                }
                            },
                            onToggleAlwaysActive = { id ->
                                app.tabManager.toggleAlwaysActiveTab(id)
                            },
                            onHibernateAll = {
                                app.tabManager.hibernateInactiveTabs()
                                scope.launch {
                                    memorySnapshot = withContext(Dispatchers.IO) { app.memoryMonitor.sampleMemory() }
                                }
                            },
                            onNewTab = { isPrivate ->
                                app.tabManager.openNewTab(isPrivate = isPrivate, switchTo = true)
                                activeScreenState.value = ActiveScreen.BROWSER
                            },
                            onDismiss = { activeScreenState.value = ActiveScreen.BROWSER },
                        )
                    }

                    ActiveScreen.SETTINGS -> {
                        SettingsScreen(
                            settings = settings,
                            memory = memorySnapshot,
                            isCleaningMemory = isCleaningMemory,
                            lastCleanSummary = lastCleanSummary,
                            autoCleanNextAtMs = autoCleanNextAtMs,
                            onUpdateSettings = ::updateSettingsAndApply,
                            onCleanMemoryNow = { triggerMemoryClean(isAuto = false) },
                            onClearAllData = { wipeVault ->
                                app.clearAllBrowserData(wipeVault)
                                activeScreenState.value = ActiveScreen.BROWSER
                                scope.launch {
                                    snackbarHostState.showSnackbar("Все данные браузера удалены")
                                }
                            },
                            onOpenVault = { activeScreenState.value = ActiveScreen.VAULT },
                            onBack = { activeScreenState.value = ActiveScreen.BROWSER },
                        )
                    }

                    ActiveScreen.VAULT -> {
                        VaultScreen(
                            vaultState = vaultState,
                            settings = settings,
                            vaultManager = app.vaultManager,
                            onUpdateSettings = ::updateSettingsAndApply,
                            onBack = { activeScreenState.value = ActiveScreen.BROWSER },
                        )
                    }

                    ActiveScreen.BROWSER -> {
                        BrowserMainScreen(
                            settings = settings,
                            tabsCount = tabsState.tabs.size,
                            activeTab = tabsState.activeTab,
                            activeSession = tabsState.activeSession,
                            isFullscreen = tabsState.isFullscreen,
                            pendingPrompt = tabsState.pendingPrompt,
                            memorySnapshot = memorySnapshot,
                            isCleaningMemory = isCleaningMemory,
                            snackbarHostState = snackbarHostState,
                            onNavigate = { input -> app.tabManager.navigateActiveTab(input) },
                            onSelectPrivateSearch = { engine ->
                                updateSettingsAndApply { it.copy(privateSearchEngine = engine) }
                            },
                            onGoHome = { app.tabManager.goHome() },
                            onBack = { app.tabManager.goBack() },
                            onForward = { app.tabManager.goForward() },
                            onReloadOrStop = { app.tabManager.reloadOrStop() },
                            onToggleDesktop = { app.tabManager.toggleDesktopMode() },
                            onTranslateNow = {
                                app.triggerTranslatePage(settings.translateTargetLang)
                                scope.launch {
                                    snackbarHostState.showSnackbar("Перевод страницы…")
                                }
                            },
                            onNewTab = { isPrivate -> app.tabManager.openNewTab(isPrivate = isPrivate, switchTo = true) },
                            onCleanMemory = { triggerMemoryClean(isAuto = false) },
                            onClearAllDataQuick = {
                                app.clearAllBrowserData(wipeLocalVault = false)
                                scope.launch {
                                    snackbarHostState.showSnackbar("Все данные браузера удалены")
                                }
                            },
                            onOpenTabs = { activeScreenState.value = ActiveScreen.TABS },
                            onOpenVault = { activeScreenState.value = ActiveScreen.VAULT },
                            onOpenSettings = { activeScreenState.value = ActiveScreen.SETTINGS },
                        )
                    }
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleIncomingIntent(intent)
    }

    private fun handleIncomingIntent(intent: Intent?) {
        if (intent?.action == Intent.ACTION_VIEW) {
            val uri = intent.dataString
            if (!uri.isNullOrBlank()) {
                app.tabManager.openNewTab(url = uri, switchTo = true)
                activeScreenState.value = ActiveScreen.BROWSER
            }
        }
    }
}

@Composable
private fun BrowserMainScreen(
    settings: BrowserSettingsState,
    tabsCount: Int,
    activeTab: com.littlechrome.browser.engine.BrowserTab?,
    activeSession: GeckoSession?,
    isFullscreen: Boolean,
    pendingPrompt: PendingLoginPrompt?,
    memorySnapshot: MemorySnapshot,
    isCleaningMemory: Boolean,
    snackbarHostState: SnackbarHostState,
    onNavigate: (String) -> Unit,
    onSelectPrivateSearch: (String) -> Unit,
    onGoHome: () -> Unit,
    onBack: () -> Unit,
    onForward: () -> Unit,
    onReloadOrStop: () -> Unit,
    onToggleDesktop: () -> Unit,
    onTranslateNow: () -> Unit,
    onNewTab: (Boolean) -> Unit,
    onCleanMemory: () -> Unit,
    onClearAllDataQuick: () -> Unit,
    onOpenTabs: () -> Unit,
    onOpenVault: () -> Unit,
    onOpenSettings: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val focusManager = LocalFocusManager.current
    var menuExpanded by remember { mutableStateOf(false) }
    var isEditingUrl by remember { mutableStateOf(false) }
    var showQuickClearDialog by remember { mutableStateOf(false) }

    val currentUrl = activeTab?.url ?: UrlHelper.HOME_URL
    val isHome = activeTab?.isHome != false
    var urlInput by remember(currentUrl, isEditingUrl) {
        mutableStateOf(
            if (isHome) "" else if (isEditingUrl) currentUrl else UrlHelper.extractHost(currentUrl).ifEmpty { currentUrl }
        )
    }

    val urlBarBg = if (settings.urlBarColorHex.equals(BrowserSettingsState.DEFAULT_URL_BAR_HEX, ignoreCase = true)) {
        colors.surfaceVariant
    } else {
        parseHexColor(settings.urlBarColorHex, colors.surfaceVariant)
    }
    val urlBarContentColor = if (isColorLight(urlBarBg)) Color(0xFF202124) else Color(0xFFE8EAED)

    Scaffold(
        containerColor = colors.background,
        snackbarHost = { SnackbarHost(hostState = snackbarHostState) },
    ) { _ ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .background(colors.background)
                .then(if (!isFullscreen) Modifier.statusBarsPadding().navigationBarsPadding() else Modifier)
                .imePadding(),
        ) {
            if (!isFullscreen) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(colors.surface)
                        .padding(horizontal = 8.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Row(
                        modifier = Modifier
                            .weight(1f)
                            .height(40.dp)
                            .clip(RoundedCornerShape(20.dp))
                            .background(urlBarBg)
                            .padding(horizontal = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(
                            imageVector = when {
                                activeTab?.isPrivate == true -> LittleChromeIcons.Shield
                                isHome -> Icons.Rounded.Search
                                activeTab?.isSecure == true -> Icons.Rounded.Lock
                                else -> LittleChromeIcons.Shield
                            },
                            contentDescription = null,
                            tint = urlBarContentColor.copy(alpha = 0.78f),
                            modifier = Modifier.size(16.dp),
                        )
                        Spacer(Modifier.width(8.dp))
                        Box(modifier = Modifier.weight(1f)) {
                            if (urlInput.isEmpty() && !isEditingUrl) {
                                Text(
                                    text = if (activeTab?.isPrivate == true) "Инкогнито · DuckDuckGo / Tor" else "Поиск или адрес…",
                                    color = urlBarContentColor.copy(alpha = 0.65f),
                                    fontSize = 14.sp,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            BasicTextField(
                                value = urlInput,
                                onValueChange = { urlInput = it },
                                singleLine = true,
                                textStyle = TextStyle(
                                    color = urlBarContentColor,
                                    fontSize = 14.sp,
                                ),
                                cursorBrush = SolidColor(colors.primary),
                                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Go),
                                keyboardActions = KeyboardActions(
                                    onGo = {
                                        val submitted = urlInput.trim()
                                        focusManager.clearFocus()
                                        isEditingUrl = false
                                        if (submitted.isNotEmpty()) {
                                            onNavigate(submitted)
                                        }
                                    }
                                ),
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .onFocusChanged { state ->
                                        isEditingUrl = state.isFocused
                                        if (state.isFocused) {
                                            urlInput = if (isHome) "" else currentUrl
                                        }
                                    },
                            )
                        }
                        if (!isHome && !isEditingUrl) {
                            IconButton(
                                onClick = onReloadOrStop,
                                modifier = Modifier.size(28.dp),
                            ) {
                                Icon(
                                    imageVector = if (activeTab?.isLoading == true) Icons.Rounded.Close else Icons.Rounded.Refresh,
                                    contentDescription = "Обновить",
                                    tint = urlBarContentColor.copy(alpha = 0.85f),
                                    modifier = Modifier.size(16.dp),
                                )
                            }
                        }
                    }

                    if (settings.showMemoryPillInToolbar) {
                        Spacer(Modifier.width(6.dp))

                        // Live RAM pill with spinning indicator (optional; also available in 3-dot menu)
                        Row(
                            modifier = Modifier
                                .height(34.dp)
                                .clip(RoundedCornerShape(17.dp))
                                .background(colors.surfaceVariant)
                                .clickable(enabled = !isCleaningMemory) { onCleanMemory() }
                                .padding(horizontal = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            if (isCleaningMemory) {
                                CircularProgressIndicator(
                                    modifier = Modifier.size(14.dp),
                                    strokeWidth = 2.dp,
                                    color = colors.secondary,
                                )
                            } else {
                                Icon(
                                    imageVector = LittleChromeIcons.Eco,
                                    contentDescription = "Очистить ОЗУ",
                                    tint = colors.secondary,
                                    modifier = Modifier.size(14.dp),
                                )
                            }
                            Spacer(Modifier.width(4.dp))
                            Text(
                                text = "${memorySnapshot.displayMb}",
                                color = colors.onSurface,
                                fontSize = 12.sp,
                                fontWeight = FontWeight.Medium,
                            )
                        }
                    }

                    Spacer(Modifier.width(6.dp))

                    Box(
                        modifier = Modifier
                            .size(26.dp)
                            .clip(RoundedCornerShape(6.dp))
                            .border(1.7.dp, colors.onSurface.copy(alpha = 0.85f), RoundedCornerShape(6.dp))
                            .clickable { onOpenTabs() },
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = if (tabsCount > 99) ":D" else tabsCount.toString(),
                            color = colors.onSurface,
                            fontSize = 12.sp,
                            fontWeight = FontWeight.Bold,
                        )
                    }

                    Box {
                        IconButton(
                            onClick = { menuExpanded = true },
                            modifier = Modifier.size(34.dp),
                        ) {
                            Icon(
                                Icons.Rounded.MoreVert,
                                contentDescription = "Меню",
                                tint = colors.onSurface,
                                modifier = Modifier.size(20.dp),
                            )
                        }

                        DropdownMenu(
                            expanded = menuExpanded,
                            onDismissRequest = { menuExpanded = false },
                        ) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 8.dp, vertical = 2.dp),
                                horizontalArrangement = Arrangement.SpaceEvenly,
                            ) {
                                IconButton(
                                    onClick = {
                                        menuExpanded = false
                                        onBack()
                                    },
                                    enabled = activeTab?.canGoBack == true || !isHome,
                                ) {
                                    Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Назад")
                                }
                                IconButton(
                                    onClick = {
                                        menuExpanded = false
                                        onForward()
                                    },
                                    enabled = activeTab?.canGoForward == true,
                                ) {
                                    Icon(Icons.AutoMirrored.Rounded.ArrowForward, contentDescription = "Вперёд")
                                }
                                IconButton(
                                    onClick = {
                                        menuExpanded = false
                                        onGoHome()
                                    },
                                ) {
                                    Icon(Icons.Rounded.Home, contentDescription = "Домой")
                                }
                                IconButton(
                                    onClick = {
                                        menuExpanded = false
                                        onReloadOrStop()
                                    },
                                    enabled = !isHome,
                                ) {
                                    Icon(Icons.Rounded.Refresh, contentDescription = "Обновить")
                                }
                            }
                            HorizontalDivider()
                            DropdownMenuItem(
                                text = { Text("Новая вкладка") },
                                leadingIcon = { Icon(Icons.Rounded.Add, contentDescription = null) },
                                onClick = {
                                    menuExpanded = false
                                    onNewTab(false)
                                },
                            )
                            DropdownMenuItem(
                                text = { Text("Вкладка инкогнито") },
                                leadingIcon = { Icon(LittleChromeIcons.Shield, contentDescription = null) },
                                onClick = {
                                    menuExpanded = false
                                    onNewTab(true)
                                },
                            )
                            DropdownMenuItem(
                                text = {
                                    Text(
                                        if (isCleaningMemory) "Очистка памяти…"
                                        else "Очистить память · ${memorySnapshot.displayMb} МБ"
                                    )
                                },
                                leadingIcon = { Icon(LittleChromeIcons.Broom, contentDescription = null) },
                                enabled = !isCleaningMemory,
                                onClick = {
                                    menuExpanded = false
                                    onCleanMemory()
                                },
                            )
                            if (!isHome) {
                                DropdownMenuItem(
                                    text = { Text("Перевести страницу") },
                                    leadingIcon = { Icon(LittleChromeIcons.Translate, contentDescription = null) },
                                    onClick = {
                                        menuExpanded = false
                                        onTranslateNow()
                                    },
                                )
                            }
                            DropdownMenuItem(
                                text = {
                                    Text(
                                        if (activeTab?.isDesktopMode == true) "Версия для ПК ✓"
                                        else "Версия для ПК"
                                    )
                                },
                                leadingIcon = { Icon(LittleChromeIcons.DesktopWindows, contentDescription = null) },
                                onClick = {
                                    menuExpanded = false
                                    onToggleDesktop()
                                },
                            )
                            HorizontalDivider()
                            DropdownMenuItem(
                                text = { Text("Аккаунт Google") },
                                leadingIcon = { Icon(Icons.Rounded.AccountCircle, contentDescription = null) },
                                onClick = {
                                    menuExpanded = false
                                    onNavigate("https://accounts.google.com")
                                },
                            )
                            DropdownMenuItem(
                                text = { Text("Менеджер паролей") },
                                leadingIcon = { Icon(LittleChromeIcons.Key, contentDescription = null) },
                                onClick = {
                                    menuExpanded = false
                                    onOpenVault()
                                },
                            )
                            DropdownMenuItem(
                                text = { Text("Удалить все данные") },
                                leadingIcon = { Icon(LittleChromeIcons.DeleteForever, contentDescription = null) },
                                onClick = {
                                    menuExpanded = false
                                    showQuickClearDialog = true
                                },
                            )
                            DropdownMenuItem(
                                text = { Text("Настройки") },
                                leadingIcon = { Icon(Icons.Rounded.Settings, contentDescription = null) },
                                onClick = {
                                    menuExpanded = false
                                    onOpenSettings()
                                },
                            )
                        }
                    }
                }

                if (activeTab?.isLoading == true && activeTab.progress in 1..99) {
                    LinearProgressIndicator(
                        progress = { activeTab.progress / 100f },
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(2.dp),
                        color = colors.primary,
                        trackColor = Color.Transparent,
                    )
                }
            }

            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                val showWeb = !isHome && activeSession != null
                val coverArgb = colors.background.toArgb()

                AndroidView(
                    factory = { ctx ->
                        GeckoView(ctx).apply {
                            layoutParams = ViewGroup.LayoutParams(
                                ViewGroup.LayoutParams.MATCH_PARENT,
                                ViewGroup.LayoutParams.MATCH_PARENT,
                            )
                            coverUntilFirstPaint(coverArgb)
                            visibility = View.INVISIBLE
                        }
                    },
                    update = { view ->
                        view.visibility = if (showWeb) View.VISIBLE else View.INVISIBLE
                        if (!showWeb) {
                            if (view.session != null) {
                                runCatching { view.releaseSession() }
                            }
                        } else if (activeSession != null && view.session !== activeSession) {
                            val targetSession = activeSession
                            view.post {
                                if (!view.isAttachedToWindow || !targetSession.isOpen) return@post
                                if (view.session !== targetSession) {
                                    runCatching {
                                        if (view.session != null) {
                                            view.releaseSession()
                                        }
                                        view.coverUntilFirstPaint(coverArgb)
                                        view.setSession(targetSession)
                                    }
                                }
                            }
                        }
                    },
                    onRelease = { view ->
                        runCatching { view.releaseSession() }
                    },
                    modifier = Modifier.fillMaxSize(),
                )

                if (!showWeb) {
                    HomeScreen(
                        searchEngine = settings.searchEngine,
                        privateSearchEngine = settings.privateSearchEngine,
                        isPrivate = activeTab?.isPrivate == true,
                        onSelectPrivateSearch = onSelectPrivateSearch,
                        onSearchSubmit = onNavigate,
                    )
                }

                if (pendingPrompt != null) {
                    LoginPromptBanner(
                        prompt = pendingPrompt,
                        modifier = Modifier
                            .align(Alignment.BottomCenter)
                            .padding(12.dp),
                    )
                }
            }
        }
    }

    if (showQuickClearDialog) {
        AlertDialog(
            onDismissRequest = { showQuickClearDialog = false },
            title = { Text("Удалить все данные браузера?") },
            text = { Text("Будут закрыты все вкладки и удалены история, куки, кэш, хранилища сайтов и разрешения (пароли в Vault сохранятся).") },
            confirmButton = {
                Button(
                    onClick = {
                        showQuickClearDialog = false
                        onClearAllDataQuick()
                    }
                ) { Text("Удалить") }
            },
            dismissButton = {
                TextButton(onClick = { showQuickClearDialog = false }) { Text("Отмена") }
            },
        )
    }
}

@Composable
private fun LoginPromptBanner(
    prompt: PendingLoginPrompt,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    Surface(
        shape = RoundedCornerShape(16.dp),
        color = colors.surface,
        tonalElevation = 6.dp,
        shadowElevation = 6.dp,
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(14.dp)) {
            when (prompt) {
                is PendingLoginPrompt.Save -> {
                    val entry = prompt.option.value
                    Text(
                        text = "Сохранить пароль в LittleChrome?",
                        color = colors.onSurface,
                        fontWeight = FontWeight.SemiBold,
                        fontSize = 14.sp,
                    )
                    Text(
                        text = "${entry.username} · ${UrlHelper.extractHost(entry.origin)}",
                        color = colors.onSurfaceVariant,
                        fontSize = 12.sp,
                    )
                    Spacer(Modifier.height(8.dp))
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.End,
                    ) {
                        TextButton(onClick = prompt.onDismiss) { Text("Не сейчас") }
                        Spacer(Modifier.width(8.dp))
                        Button(onClick = prompt.onConfirm) { Text("Сохранить") }
                    }
                }

                is PendingLoginPrompt.Select -> {
                    Text(
                        text = "Автозаполнение LittleChrome",
                        color = colors.onSurface,
                        fontWeight = FontWeight.SemiBold,
                        fontSize = 14.sp,
                    )
                    Spacer(Modifier.height(6.dp))
                    for (opt in prompt.options.take(3)) {
                        val entry = opt.value
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(10.dp))
                                .clickable { prompt.onConfirm(opt) }
                                .padding(vertical = 8.dp, horizontal = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(LittleChromeIcons.Key, contentDescription = null, tint = colors.primary, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(10.dp))
                            Column {
                                Text(entry.username.ifEmpty { "(без логина)" }, color = colors.onSurface, fontSize = 14.sp)
                                Text(UrlHelper.extractHost(entry.origin), color = colors.onSurfaceVariant, fontSize = 12.sp)
                            }
                        }
                    }
                    Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                        TextButton(onClick = prompt.onDismiss) { Text("Отмена") }
                    }
                }
            }
        }
    }
}
