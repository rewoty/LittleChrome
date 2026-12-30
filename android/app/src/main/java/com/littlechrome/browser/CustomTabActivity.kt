package com.littlechrome.browser

import android.annotation.SuppressLint
import android.app.Application
import android.app.DownloadManager
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.net.http.SslError
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.DownloadListener
import android.webkit.GeolocationPermissions
import android.webkit.PermissionRequest
import android.webkit.SslErrorHandler
import android.webkit.URLUtil
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.ArrowForward
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.webkit.WebSettingsCompat
import androidx.webkit.WebViewFeature
import com.littlechrome.browser.engine.BrowserSettings
import com.littlechrome.browser.engine.BrowserSettingsState
import com.littlechrome.browser.engine.LittleChromeNative
import com.littlechrome.browser.engine.MemoryMonitor
import com.littlechrome.browser.engine.UrlHelper
import com.littlechrome.browser.engine.WebViewDownloadHelper
import com.littlechrome.browser.ui.LittleChromeIcons
import com.littlechrome.browser.ui.LittleChromeTheme
import com.littlechrome.browser.ui.isColorLight
import com.littlechrome.browser.ui.resolveThemeIsLight
import java.io.ByteArrayInputStream
import java.util.concurrent.ConcurrentHashMap

/**
 * Lightweight Custom Tab window running in isolated `android:process=":customtab"`.
 *
 * Ensures third-party app links (e.g. Telegram in-app browser) never load Chromium's
 * `libmonochrome_64.so` into LittleChrome's main process, while honoring LittleChrome's
 * HTTPS-Only, Rust tracker blocker, DoH DNS proxy, and theme preferences.
 */
class CustomTabActivity : ComponentActivity() {

    private lateinit var settings: BrowserSettings
    private lateinit var memoryMonitor: MemoryMonitor

    private var webView: WebView? = null
    private var pendingFileChooserCallback: ValueCallback<Array<Uri>>? = null
    private var effectiveSettingsState: BrowserSettingsState = BrowserSettingsState()

    private val pendingHttpsUpgrades = ConcurrentHashMap<String, String>()
    private val httpsDowngradedHosts = ConcurrentHashMap.newKeySet<String>()

    private val currentUrlState = mutableStateOf("")
    private val pageTitleState = mutableStateOf("")
    private val progressState = mutableIntStateOf(0)
    private val isLoadingState = mutableStateOf(false)
    private val canGoBackState = mutableStateOf(false)
    private val canGoForwardState = mutableStateOf(false)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            val procName = runCatching { Application.getProcessName() }.getOrDefault("")
            if (procName.endsWith(":customtab")) {
                runCatching { WebView.setDataDirectorySuffix("customtab") }
            }
        }
        enableEdgeToEdge()

        settings = BrowserSettings(this)
        memoryMonitor = MemoryMonitor(this)

        val initialUrl = intent?.dataString?.trim()
            ?.takeIf { IntentRouterActivity.isHttpOrHttpsUrl(it) }
        if (initialUrl == null) {
            finish()
            return
        }

        val customToolbarColor: Int? = runCatching {
            if (intent.hasExtra(CustomTabsIntent.EXTRA_TOOLBAR_COLOR)) {
                intent.getIntExtra(CustomTabsIntent.EXTRA_TOOLBAR_COLOR, 0)
            } else {
                null
            }
        }.getOrNull()
        val colorSchemeExtra = runCatching {
            intent.getIntExtra(
                CustomTabsIntent.EXTRA_COLOR_SCHEME,
                CustomTabsIntent.COLOR_SCHEME_SYSTEM,
            )
        }.getOrDefault(CustomTabsIntent.COLOR_SCHEME_SYSTEM)

        val settingsSnapshot = resolveEffectiveSettings(intent)
        effectiveSettingsState = settingsSnapshot
        val isDarkContent = when (colorSchemeExtra) {
            CustomTabsIntent.COLOR_SCHEME_DARK -> true
            CustomTabsIntent.COLOR_SCHEME_LIGHT -> false
            else -> settingsSnapshot.themeMode != BrowserSettingsState.THEME_LIGHT
        }

        val upgradedInitialUrl = maybeUpgradeUrl(initialUrl, settingsSnapshot.httpsOnlyMode)
        currentUrlState.value = upgradedInitialUrl
        pageTitleState.value = UrlHelper.displayTitleFor(upgradedInitialUrl, null)

        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    val wv = webView
                    if (wv != null && wv.canGoBack()) {
                        wv.goBack()
                    } else {
                        finish()
                    }
                }
            },
        )

        setContent {
            val fileChooserSingleLauncher = rememberLauncherForActivityResult(
                contract = ActivityResultContracts.OpenDocument(),
            ) { uri ->
                val cb = pendingFileChooserCallback
                pendingFileChooserCallback = null
                cb?.onReceiveValue(if (uri != null) arrayOf(uri) else null)
            }

            val fileChooserMultiLauncher = rememberLauncherForActivityResult(
                contract = ActivityResultContracts.OpenMultipleDocuments(),
            ) { uris ->
                val cb = pendingFileChooserCallback
                pendingFileChooserCallback = null
                cb?.onReceiveValue(if (uris.isNotEmpty()) uris.toTypedArray() else null)
            }

            val createdWebView = remember {
                createConfiguredWebView(
                    settingsState = settingsSnapshot,
                    isDarkContent = isDarkContent,
                    onShowFileChooser = { cb, params ->
                        pendingFileChooserCallback?.onReceiveValue(null)
                        pendingFileChooserCallback = cb
                        val mimeTypes = params.acceptTypes
                            ?.mapNotNull { it?.trim()?.takeIf { t -> t.isNotEmpty() } }
                            ?.distinct()
                            ?.toTypedArray()
                            ?.takeIf { it.isNotEmpty() }
                            ?: arrayOf("*/*")
                        val multi = params.mode == WebChromeClient.FileChooserParams.MODE_OPEN_MULTIPLE
                        val ok = runCatching {
                            if (multi) {
                                fileChooserMultiLauncher.launch(mimeTypes)
                            } else {
                                fileChooserSingleLauncher.launch(mimeTypes)
                            }
                        }.isSuccess
                        if (!ok) {
                            pendingFileChooserCallback = null
                            cb.onReceiveValue(null)
                        }
                    },
                ).also { wv ->
                    webView = wv
                    loadWithProxyReady(wv, upgradedInitialUrl, settingsSnapshot)
                }
            }

            val isLightTheme = if (customToolbarColor != null) {
                isColorLight(Color(customToolbarColor))
            } else {
                resolveThemeIsLight(settingsSnapshot.themeMode)
            }
            val navIsLight = resolveThemeIsLight(settingsSnapshot.themeMode)

            SideEffect {
                val controller = WindowCompat.getInsetsController(window, window.decorView)
                controller.isAppearanceLightStatusBars = isLightTheme
                controller.isAppearanceLightNavigationBars = navIsLight
            }

            LittleChromeTheme(themeMode = settingsSnapshot.themeMode) {
                CustomTabScreen(
                    url = currentUrlState.value,
                    title = pageTitleState.value,
                    progress = progressState.intValue,
                    isLoading = isLoadingState.value,
                    canGoBack = canGoBackState.value,
                    canGoForward = canGoForwardState.value,
                    customToolbarColor = customToolbarColor,
                    webView = createdWebView,
                    onClose = { finish() },
                    onOpenInLittleChrome = {
                        val target = currentUrlState.value.ifBlank { upgradedInitialUrl }
                        val handoff = Intent(this@CustomTabActivity, MainActivity::class.java).apply {
                            action = Intent.ACTION_VIEW
                            data = Uri.parse(target)
                            addFlags(
                                Intent.FLAG_ACTIVITY_NEW_TASK or
                                    Intent.FLAG_ACTIVITY_SINGLE_TOP or
                                    Intent.FLAG_ACTIVITY_CLEAR_TOP
                            )
                        }
                        startActivity(handoff)
                        finish()
                    },
                    onShare = {
                        val target = currentUrlState.value.ifBlank { upgradedInitialUrl }
                        val shareIntent = Intent(Intent.ACTION_SEND).apply {
                            type = "text/plain"
                            putExtra(Intent.EXTRA_TEXT, target)
                            pageTitleState.value.takeIf { it.isNotBlank() }?.let {
                                putExtra(Intent.EXTRA_SUBJECT, it)
                            }
                        }
                        runCatching {
                            startActivity(Intent.createChooser(shareIntent, "Поделиться ссылкой"))
                        }
                    },
                    onCopyLink = {
                        val target = currentUrlState.value.ifBlank { upgradedInitialUrl }
                        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        cm.setPrimaryClip(ClipData.newPlainText("URL", target))
                        Toast.makeText(this@CustomTabActivity, "Ссылка скопирована", Toast.LENGTH_SHORT).show()
                    },
                    onReloadOrStop = {
                        if (isLoadingState.value) {
                            createdWebView.stopLoading()
                            isLoadingState.value = false
                            progressState.intValue = 100
                        } else {
                            createdWebView.reload()
                        }
                    },
                    onBack = {
                        if (createdWebView.canGoBack()) {
                            createdWebView.goBack()
                        } else {
                            finish()
                        }
                    },
                    onForward = {
                        if (createdWebView.canGoForward()) {
                            createdWebView.goForward()
                        }
                    },
                )
            }
        }
    }

    override fun onResume() {
        super.onResume()
        webView?.onResume()
        if (MemoryMonitor.hasLoadedWebView && webView != null) {
            memoryMonitor.applyDnsRuntime(
                settings = effectiveSettingsState,
                torEnabled = false,
                torHttpPort = 0,
                hasLiveWebView = true,
            )
        }
    }

    private fun resolveEffectiveSettings(incoming: Intent?): BrowserSettingsState {
        val base = settings.current
        if (incoming == null) return base
        return runCatching {
            base.copy(
                dnsProvider = incoming.getStringExtra(IntentRouterActivity.EXTRA_LC_DNS_PROVIDER)
                    ?: base.dnsProvider,
                customDohUri = incoming.getStringExtra(IntentRouterActivity.EXTRA_LC_CUSTOM_DOH_URI)
                    ?: base.customDohUri,
                httpsOnlyMode = if (incoming.hasExtra(IntentRouterActivity.EXTRA_LC_HTTPS_ONLY)) {
                    incoming.getBooleanExtra(IntentRouterActivity.EXTRA_LC_HTTPS_ONLY, base.httpsOnlyMode)
                } else {
                    base.httpsOnlyMode
                },
                trackerBlockerEnabled = if (incoming.hasExtra(IntentRouterActivity.EXTRA_LC_TRACKER_BLOCKER)) {
                    incoming.getBooleanExtra(
                        IntentRouterActivity.EXTRA_LC_TRACKER_BLOCKER,
                        base.trackerBlockerEnabled,
                    )
                } else {
                    base.trackerBlockerEnabled
                },
                doNotTrackEnabled = if (incoming.hasExtra(IntentRouterActivity.EXTRA_LC_DNT)) {
                    incoming.getBooleanExtra(IntentRouterActivity.EXTRA_LC_DNT, base.doNotTrackEnabled)
                } else {
                    base.doNotTrackEnabled
                },
                themeMode = incoming.getStringExtra(IntentRouterActivity.EXTRA_LC_THEME_MODE)
                    ?: base.themeMode,
            )
        }.getOrDefault(base)
    }

    override fun onPause() {
        webView?.onPause()
        super.onPause()
    }

    override fun onDestroy() {
        pendingFileChooserCallback?.onReceiveValue(null)
        pendingFileChooserCallback = null
        val wv = webView
        webView = null
        if (wv != null) {
            runCatching {
                wv.stopLoading()
                wv.onPause()
                (wv.parent as? ViewGroup)?.removeView(wv)
                wv.removeAllViews()
                wv.destroy()
            }
        }
        runCatching { memoryMonitor.stopDohBridge() }
        runCatching { LittleChromeNative.reclaimNativeHeap() }
        super.onDestroy()
    }

    private fun loadWithProxyReady(
        wv: WebView,
        targetUrl: String,
        settingsSnapshot: BrowserSettingsState,
    ) {
        val loadBlock = {
            if (webView === wv && !isFinishing && !isDestroyed) {
                if (settingsSnapshot.doNotTrackEnabled) {
                    wv.loadUrl(targetUrl, mapOf("DNT" to "1"))
                } else {
                    wv.loadUrl(targetUrl)
                }
            }
        }
        val applied = memoryMonitor.applyProxyState(
            torEnabled = false,
            torHttpPort = 0,
            settings = settingsSnapshot,
            hasLiveWebView = true,
            onComplete = loadBlock,
        )
        if (!applied) {
            loadBlock()
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    private fun createConfiguredWebView(
        settingsState: BrowserSettingsState,
        isDarkContent: Boolean,
        onShowFileChooser: (
            ValueCallback<Array<Uri>>,
            WebChromeClient.FileChooserParams,
        ) -> Unit,
    ): WebView {
        MemoryMonitor.markWebViewLoaded()
        val wv = WebView(applicationContext)
        val ws = wv.settings
        ws.javaScriptEnabled = true
        ws.domStorageEnabled = true
        ws.mediaPlaybackRequiresUserGesture = false
        ws.builtInZoomControls = true
        ws.displayZoomControls = false
        ws.useWideViewPort = true
        ws.loadWithOverviewMode = true
        ws.allowFileAccess = false
        ws.allowContentAccess = true
        ws.mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
        ws.setGeolocationEnabled(false)

        if (WebViewFeature.isFeatureSupported(WebViewFeature.ALGORITHMIC_DARKENING)) {
            runCatching {
                WebSettingsCompat.setAlgorithmicDarkeningAllowed(ws, isDarkContent)
            }
        }

        val cm = CookieManager.getInstance()
        cm.setAcceptCookie(true)
        cm.setAcceptThirdPartyCookies(wv, true)

        wv.addJavascriptInterface(
            WebViewDownloadHelper.DownloadJsBridge(this),
            WebViewDownloadHelper.JS_BRIDGE_NAME,
        )

        wv.setDownloadListener(
            DownloadListener { url, userAgent, contentDisposition, mimeType, _ ->
                if (!url.isNullOrBlank()) {
                    enqueueSystemDownload(url, userAgent.orEmpty(), contentDisposition, mimeType)
                }
            }
        )

        wv.webViewClient = object : WebViewClient() {
            override fun shouldInterceptRequest(
                view: WebView?,
                request: WebResourceRequest?,
            ): WebResourceResponse? {
                val reqUrl = request?.url?.toString() ?: return null
                if (request.isForMainFrame) return null
                if (settingsState.trackerBlockerEnabled &&
                    UrlHelper.isBlockedTrackerUrl(reqUrl, isPrivate = false)
                ) {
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
                    if (!request.isForMainFrame) return false
                    val upgraded = maybeUpgradeUrl(urlStr, settingsState.httpsOnlyMode)
                    if (upgraded != urlStr && view != null) {
                        view.loadUrl(upgraded)
                        return true
                    }
                    return false
                }
                handleExternalScheme(urlStr)
                return true
            }

            override fun onPageStarted(view: WebView?, url: String?, favicon: Bitmap?) {
                val clean = url ?: return
                currentUrlState.value = clean
                isLoadingState.value = true
                progressState.intValue = 12
                canGoBackState.value = view?.canGoBack() == true
                canGoForwardState.value = view?.canGoForward() == true
                WebViewDownloadHelper.injectBlobGuardHook(view, clean)
            }

            override fun onPageFinished(view: WebView?, url: String?) {
                val clean = url ?: currentUrlState.value
                pendingHttpsUpgrades.remove(clean)
                currentUrlState.value = clean
                val title = view?.title?.trim().orEmpty()
                if (title.isNotEmpty()) {
                    pageTitleState.value = title
                } else {
                    pageTitleState.value = UrlHelper.displayTitleFor(clean, null)
                }
                isLoadingState.value = false
                progressState.intValue = 100
                canGoBackState.value = view?.canGoBack() == true
                canGoForwardState.value = view?.canGoForward() == true
                WebViewDownloadHelper.injectBlobGuardHook(view, clean)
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
                handler?.cancel()
            }
        }

        wv.webChromeClient = object : WebChromeClient() {
            override fun onProgressChanged(view: WebView?, newProgress: Int) {
                val p = newProgress.coerceIn(0, 100)
                progressState.intValue = p
                isLoadingState.value = p in 1..99
                canGoBackState.value = view?.canGoBack() == true
                canGoForwardState.value = view?.canGoForward() == true
            }

            override fun onReceivedTitle(view: WebView?, title: String?) {
                if (!title.isNullOrBlank()) {
                    pageTitleState.value = title.trim()
                }
            }

            override fun onShowFileChooser(
                webView: WebView?,
                filePathCallback: ValueCallback<Array<Uri>>?,
                fileChooserParams: FileChooserParams?,
            ): Boolean {
                if (filePathCallback == null) return false
                if (fileChooserParams == null) {
                    filePathCallback.onReceiveValue(null)
                    return false
                }
                onShowFileChooser(filePathCallback, fileChooserParams)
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

        return wv
    }

    private fun maybeUpgradeUrl(url: String, httpsOnlyMode: Boolean): String {
        if (!httpsOnlyMode || !url.startsWith("http://", ignoreCase = true)) {
            return url
        }
        val upgraded = UrlHelper.upgradeHttpToHttps(url, httpsDowngradedHosts)
        if (upgraded != url) {
            pendingHttpsUpgrades[upgraded] = url
        }
        return upgraded
    }

    private fun enqueueSystemDownload(
        url: String,
        userAgent: String,
        contentDisposition: String?,
        mimeType: String?,
    ) {
        WebViewDownloadHelper.startDownload(
            context = this,
            webView = webView,
            url = url,
            userAgent = userAgent,
            contentDisposition = contentDisposition,
            mimeType = mimeType,
            isPrivate = false,
        )
    }

    private fun handleExternalScheme(url: String) {
        val trimmed = url.trim()
        if (trimmed.isEmpty()) return
        if (trimmed.startsWith("intent://", ignoreCase = true)) {
            runCatching {
                val parsed = Intent.parseUri(trimmed, Intent.URI_INTENT_SCHEME).apply {
                    addCategory(Intent.CATEGORY_BROWSABLE)
                    component = null
                    selector = null
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
                if (parsed.resolveActivity(packageManager) != null) {
                    startActivity(parsed)
                } else {
                    val fallback = parsed.getStringExtra("browser_fallback_url")
                    if (!fallback.isNullOrBlank() && IntentRouterActivity.isHttpOrHttpsUrl(fallback)) {
                        webView?.loadUrl(fallback)
                    }
                }
            }
            return
        }
        runCatching {
            startActivity(
                Intent(Intent.ACTION_VIEW, Uri.parse(trimmed)).apply {
                    addCategory(Intent.CATEGORY_BROWSABLE)
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
            )
        }
    }
}

@Composable
private fun CustomTabScreen(
    url: String,
    title: String,
    progress: Int,
    isLoading: Boolean,
    canGoBack: Boolean,
    canGoForward: Boolean,
    customToolbarColor: Int?,
    webView: WebView,
    onClose: () -> Unit,
    onOpenInLittleChrome: () -> Unit,
    onShare: () -> Unit,
    onCopyLink: () -> Unit,
    onReloadOrStop: () -> Unit,
    onBack: () -> Unit,
    onForward: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val toolbarBg = if (customToolbarColor != null) Color(customToolbarColor) else colors.surface
    val toolbarFg = if (customToolbarColor != null) {
        if (isColorLight(toolbarBg)) Color(0xFF202124) else Color(0xFFE8EAED)
    } else {
        colors.onSurface
    }
    val toolbarMuted = toolbarFg.copy(alpha = 0.72f)
    val host = UrlHelper.extractHost(url).ifEmpty { url }
    val isHttps = url.startsWith("https://", ignoreCase = true)
    var menuExpanded by remember { mutableStateOf(false) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.background)
            .navigationBarsPadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(toolbarBg)
                .statusBarsPadding()
                .padding(horizontal = 4.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(
                onClick = onClose,
                modifier = Modifier.size(38.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Close,
                    contentDescription = "Закрыть",
                    tint = toolbarFg,
                    modifier = Modifier.size(20.dp),
                )
            }

            Icon(
                imageVector = if (isHttps) Icons.Rounded.Lock else LittleChromeIcons.Shield,
                contentDescription = null,
                tint = if (isHttps) colors.secondary else toolbarMuted,
                modifier = Modifier.size(16.dp),
            )
            Spacer(Modifier.width(8.dp))

            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = title.ifBlank { host },
                    color = toolbarFg,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = host,
                    color = toolbarMuted,
                    fontSize = 11.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            IconButton(
                onClick = onOpenInLittleChrome,
                modifier = Modifier.size(38.dp),
            ) {
                Icon(
                    imageVector = LittleChromeIcons.Public,
                    contentDescription = "Открыть в LittleChrome",
                    tint = toolbarFg,
                    modifier = Modifier.size(19.dp),
                )
            }

            IconButton(
                onClick = onShare,
                modifier = Modifier.size(38.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Share,
                    contentDescription = "Поделиться",
                    tint = toolbarFg,
                    modifier = Modifier.size(19.dp),
                )
            }

            Box {
                IconButton(
                    onClick = { menuExpanded = true },
                    modifier = Modifier.size(38.dp),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.MoreVert,
                        contentDescription = "Меню",
                        tint = toolbarFg,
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
                    ) {
                        IconButton(
                            onClick = {
                                menuExpanded = false
                                onBack()
                            },
                            enabled = canGoBack,
                        ) {
                            Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Назад")
                        }
                        IconButton(
                            onClick = {
                                menuExpanded = false
                                onForward()
                            },
                            enabled = canGoForward,
                        ) {
                            Icon(Icons.AutoMirrored.Rounded.ArrowForward, contentDescription = "Вперёд")
                        }
                        IconButton(
                            onClick = {
                                menuExpanded = false
                                onReloadOrStop()
                            },
                        ) {
                            Icon(
                                if (isLoading) Icons.Rounded.Close else Icons.Rounded.Refresh,
                                contentDescription = "Обновить",
                            )
                        }
                    }
                    HorizontalDivider()
                    DropdownMenuItem(
                        text = { Text("Открыть в LittleChrome") },
                        leadingIcon = { Icon(LittleChromeIcons.Public, contentDescription = null) },
                        onClick = {
                            menuExpanded = false
                            onOpenInLittleChrome()
                        },
                    )
                    DropdownMenuItem(
                        text = { Text("Копировать ссылку") },
                        leadingIcon = { Icon(LittleChromeIcons.ContentCopy, contentDescription = null) },
                        onClick = {
                            menuExpanded = false
                            onCopyLink()
                        },
                    )
                    DropdownMenuItem(
                        text = { Text("Поделиться") },
                        leadingIcon = { Icon(Icons.Rounded.Share, contentDescription = null) },
                        onClick = {
                            menuExpanded = false
                            onShare()
                        },
                    )
                }
            }
        }

        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            AndroidView(
                factory = { ctx ->
                    FrameLayout(ctx).apply {
                        layoutParams = ViewGroup.LayoutParams(
                            ViewGroup.LayoutParams.MATCH_PARENT,
                            ViewGroup.LayoutParams.MATCH_PARENT,
                        )
                        (webView.parent as? ViewGroup)?.removeView(webView)
                        addView(
                            webView,
                            FrameLayout.LayoutParams(
                                ViewGroup.LayoutParams.MATCH_PARENT,
                                ViewGroup.LayoutParams.MATCH_PARENT,
                            ),
                        )
                    }
                },
                onRelease = { container ->
                    container.removeAllViews()
                },
                modifier = Modifier.fillMaxSize(),
            )

            if (isLoading && progress in 1..99) {
                LinearProgressIndicator(
                    progress = { progress / 100f },
                    modifier = Modifier
                        .align(Alignment.TopCenter)
                        .fillMaxWidth()
                        .height(2.dp),
                    color = colors.primary,
                    trackColor = Color.Transparent,
                )
            }
        }
    }
}
