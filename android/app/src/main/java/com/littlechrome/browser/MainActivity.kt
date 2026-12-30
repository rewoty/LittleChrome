package com.littlechrome.browser

import android.app.DownloadManager
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.webkit.CookieManager
import android.webkit.URLUtil
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebView
import android.widget.FrameLayout
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.CircleShape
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
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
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
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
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
import androidx.compose.ui.zIndex
import androidx.core.content.FileProvider
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.repeatOnLifecycle
import androidx.swiperefreshlayout.widget.SwipeRefreshLayout
import com.littlechrome.browser.engine.AppIconManager
import com.littlechrome.browser.engine.BrowserSettingsState
import com.littlechrome.browser.engine.DownloadRequestInfo
import com.littlechrome.browser.engine.LensUploader
import com.littlechrome.browser.engine.LittleChromeNative
import com.littlechrome.browser.engine.MemoryMonitor
import com.littlechrome.browser.engine.MemorySnapshot
import com.littlechrome.browser.engine.PendingLoginPrompt
import com.littlechrome.browser.engine.TabUiCallbacks
import com.littlechrome.browser.engine.TorEngine
import com.littlechrome.browser.engine.TorPhase
import com.littlechrome.browser.engine.TorStatus
import com.littlechrome.browser.engine.UpdateUiState
import com.littlechrome.browser.engine.UrlHelper
import com.littlechrome.browser.engine.WebViewDownloadHelper
import com.littlechrome.browser.ui.HomeScreen
import com.littlechrome.browser.ui.LensCaptureOverlay
import com.littlechrome.browser.ui.LittleChromeIcons
import com.littlechrome.browser.ui.LittleChromeTheme
import com.littlechrome.browser.ui.PdfViewerOverlay
import com.littlechrome.browser.ui.PdfViewerRequest
import com.littlechrome.browser.ui.SettingsScreen
import com.littlechrome.browser.ui.TabSwitcherScreen
import com.littlechrome.browser.ui.VaultScreen
import com.littlechrome.browser.ui.isColorLight
import com.littlechrome.browser.ui.parseHexColor
import com.littlechrome.browser.ui.resolveThemeIsLight
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

private enum class ActiveScreen {
    BROWSER,
    TABS,
    SETTINGS,
    VAULT,
}

private data class PendingTorNavigation(
    val tabId: String,
    val targetUrl: String,
    val queryDisplay: String,
)

class MainActivity : ComponentActivity() {

    private val app: LittleChromeApp
        get() = application as LittleChromeApp

    private val activeScreenState = mutableStateOf(ActiveScreen.BROWSER)
    private val pendingTorNavState = mutableStateOf<PendingTorNavigation?>(null)
    private val manualTorEnabledState = mutableStateOf(false)
    private val showLensOverlayState = mutableStateOf(false)
    private val fullscreenCustomViewState = mutableStateOf<View?>(null)
    private val fullscreenCustomCallbackState = mutableStateOf<WebChromeClient.CustomViewCallback?>(null)
    private val pdfViewerRequestState = mutableStateOf<PdfViewerRequest?>(null)
    private var pendingFileChooserCallback: ValueCallback<Array<Uri>>? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        handleIncomingIntent(intent)

        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    if (pdfViewerRequestState.value != null) {
                        pdfViewerRequestState.value = null
                        return
                    }
                    if (showLensOverlayState.value) {
                        showLensOverlayState.value = false
                        return
                    }
                    if (app.tabManager.state.value.isFullscreen) {
                        app.tabManager.exitFullscreen()
                        return
                    }
                    if (pendingTorNavState.value != null) {
                        cancelPendingTor()
                        return
                    }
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
            val torStatus by app.torEngine.status.collectAsState()
            val appliedTorHttpPort by app.memoryMonitor.appliedTorHttpPort.collectAsState()
            var updateState by remember { mutableStateOf(UpdateUiState()) }
            val snackbarHostState = remember { SnackbarHostState() }
            val scope = rememberCoroutineScope()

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

            androidx.compose.runtime.DisposableEffect(Unit) {
                app.tabManager.uiCallbacks = object : TabUiCallbacks {
                    override fun onShowCustomView(view: View, callback: WebChromeClient.CustomViewCallback) {
                        fullscreenCustomCallbackState.value?.onCustomViewHidden()
                        fullscreenCustomViewState.value = view
                        fullscreenCustomCallbackState.value = callback
                    }

                    override fun onHideCustomView() {
                        val cb = fullscreenCustomCallbackState.value
                        fullscreenCustomCallbackState.value = null
                        fullscreenCustomViewState.value = null
                        runCatching { cb?.onCustomViewHidden() }
                    }

                    override fun onShowFileChooser(
                        filePathCallback: ValueCallback<Array<Uri>>,
                        fileChooserParams: WebChromeClient.FileChooserParams,
                    ) {
                        pendingFileChooserCallback?.onReceiveValue(null)
                        pendingFileChooserCallback = filePathCallback
                        val mimeTypes = fileChooserParams.acceptTypes
                            ?.mapNotNull { t -> t?.trim()?.takeIf { it.isNotEmpty() } }
                            ?.distinct()
                            ?.toTypedArray()
                            ?.takeIf { it.isNotEmpty() }
                            ?: arrayOf("*/*")
                        val multi = fileChooserParams.mode == WebChromeClient.FileChooserParams.MODE_OPEN_MULTIPLE
                        val launched = runCatching {
                            if (multi) {
                                fileChooserMultiLauncher.launch(mimeTypes)
                            } else {
                                fileChooserSingleLauncher.launch(mimeTypes)
                            }
                        }.isSuccess
                        if (!launched) {
                            pendingFileChooserCallback = null
                            filePathCallback.onReceiveValue(null)
                        }
                    }

                    override fun onDownloadOrPdf(info: DownloadRequestInfo) {
                        val isHttp = WebViewDownloadHelper.isHttpOrHttps(info.url)
                        val isPdfMime = info.mimeType.equals("application/pdf", ignoreCase = true)
                        val isForcedAttachment = info.contentDisposition?.contains("attachment", ignoreCase = true) == true
                        if (isHttp && (isPdfMime || UrlHelper.isPdfUrl(info.url, null)) && !isForcedAttachment) {
                            val title = URLUtil.guessFileName(info.url, info.contentDisposition, info.mimeType)
                            pdfViewerRequestState.value = PdfViewerRequest(
                                url = info.url,
                                title = title,
                                userAgent = info.userAgent,
                            )
                        } else {
                            enqueueSystemDownload(info)
                        }
                    }

                    override fun onExternalScheme(url: String) {
                        handleExternalSchemeUrl(url)
                    }
                }
                onDispose {
                    app.tabManager.uiCallbacks = null
                    pendingFileChooserCallback?.onReceiveValue(null)
                    pendingFileChooserCallback = null
                }
            }

            val memorySnapshotFlow = remember {
                MutableStateFlow(MemorySnapshot(totalPssMb = 1, privateDirtyMb = 1, processCount = 1))
            }
            var isCleaningMemory by remember { mutableStateOf(false) }
            var lastCleanSummary by remember { mutableStateOf<String?>(null) }
            var autoCleanNextAtMs by remember { mutableLongStateOf(0L) }
            var lastCrashReport by remember { mutableStateOf(app.consumeLastCrashLog()) }

            var showLensOverlay by showLensOverlayState
            var lensPreviewResumeTick by remember { mutableIntStateOf(0) }
            var isUploadingLens by remember { mutableStateOf(false) }
            var lensRetryBytes by remember { mutableStateOf<ByteArray?>(null) }
            var lensErrorMessage by remember { mutableStateOf<String?>(null) }
            var lensUploadJob by remember { mutableStateOf<Job?>(null) }
            var pendingLensCameraFile by remember { mutableStateOf<File?>(null) }

            fun deletePendingLensCameraFile() {
                pendingLensCameraFile?.let { file ->
                    pendingLensCameraFile = null
                    scope.launch(Dispatchers.IO) { runCatching { file.delete() } }
                }
            }

            fun startLensUpload(jpegBytes: ByteArray) {
                lensUploadJob?.cancel()
                showLensOverlay = false
                lensErrorMessage = null
                lensRetryBytes = jpegBytes
                isUploadingLens = true
                val targetTabId = app.tabManager.state.value.activeTabId
                lensUploadJob = scope.launch {
                    try {
                        val result = LensUploader.uploadToGoogleLens(jpegBytes)
                        isUploadingLens = false
                        result.onSuccess { resultUrl ->
                            lensRetryBytes = null
                            lensErrorMessage = null
                            val resolvedTabId = app.tabManager.state.value.tabs
                                .firstOrNull { it.id == targetTabId }?.id
                                ?: app.tabManager.state.value.activeTabId
                            if (resolvedTabId.isNotBlank()) {
                                app.tabManager.navigateTabToUrl(resolvedTabId, resultUrl)
                            }
                        }.onFailure { err ->
                            lensErrorMessage = err.message ?: "Не удалось выполнить поиск по изображению"
                        }
                    } catch (_: CancellationException) {
                        isUploadingLens = false
                    } catch (t: Throwable) {
                        isUploadingLens = false
                        lensErrorMessage = t.message ?: "Ошибка отправки в Google Объектив"
                    }
                }
            }

            fun handlePickedLensUri(uri: android.net.Uri) {
                scope.launch {
                    val bytes = withContext(Dispatchers.IO) {
                        LensUploader.prepareJpegBytes(this@MainActivity, uri)
                    }
                    deletePendingLensCameraFile()
                    if (bytes != null && bytes.isNotEmpty()) {
                        startLensUpload(bytes)
                    } else {
                        showLensOverlay = false
                        lensRetryBytes = null
                        lensErrorMessage = "Не удалось прочитать выбранное изображение"
                    }
                }
            }

            val lensGetContentLauncher = rememberLauncherForActivityResult(
                contract = ActivityResultContracts.GetContent(),
            ) { uri ->
                if (uri != null) {
                    handlePickedLensUri(uri)
                } else if (showLensOverlay) {
                    lensPreviewResumeTick++
                }
            }

            val lensPickVisualMediaLauncher = rememberLauncherForActivityResult(
                contract = ActivityResultContracts.PickVisualMedia(),
            ) { uri ->
                if (uri != null) {
                    handlePickedLensUri(uri)
                } else if (showLensOverlay) {
                    lensPreviewResumeTick++
                }
            }

            val lensTakePictureLauncher = rememberLauncherForActivityResult(
                contract = ActivityResultContracts.TakePicture(),
            ) { success ->
                val tempFile = pendingLensCameraFile
                pendingLensCameraFile = null
                if (success && tempFile != null && tempFile.isFile) {
                    scope.launch {
                        val bytes = withContext(Dispatchers.IO) {
                            try {
                                LensUploader.prepareJpegBytes(tempFile)
                            } finally {
                                runCatching { tempFile.delete() }
                            }
                        }
                        if (bytes != null && bytes.isNotEmpty()) {
                            startLensUpload(bytes)
                        } else {
                            showLensOverlay = false
                            lensRetryBytes = null
                            lensErrorMessage = "Не удалось обработать фото с камеры"
                        }
                    }
                } else {
                    tempFile?.let { file ->
                        scope.launch(Dispatchers.IO) { runCatching { file.delete() } }
                    }
                    if (showLensOverlay) {
                        lensPreviewResumeTick++
                    }
                }
            }

            fun launchLensGalleryPicker() {
                lensErrorMessage = null
                val launched = try {
                    if (ActivityResultContracts.PickVisualMedia.isPhotoPickerAvailable(this@MainActivity)) {
                        lensPickVisualMediaLauncher.launch(
                            PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)
                        )
                    } else {
                        lensGetContentLauncher.launch("image/*")
                    }
                    true
                } catch (_: ActivityNotFoundException) {
                    runCatching { lensGetContentLauncher.launch("image/*") }.isSuccess
                } catch (_: Throwable) {
                    runCatching { lensGetContentLauncher.launch("image/*") }.isSuccess
                }
                if (!launched) {
                    if (showLensOverlay) {
                        lensPreviewResumeTick++
                    }
                    lensErrorMessage = "Не удалось открыть галерею"
                }
            }

            fun launchLensFallbackCamera() {
                lensErrorMessage = null
                runCatching {
                    val lensDir = File(cacheDir, "lens").apply { mkdirs() }
                    val tempFile = File(lensDir, "capture_${System.currentTimeMillis()}.jpg")
                    pendingLensCameraFile?.let { runCatching { it.delete() } }
                    pendingLensCameraFile = tempFile
                    val uri = FileProvider.getUriForFile(
                        this@MainActivity,
                        "${packageName}.fileprovider",
                        tempFile,
                    )
                    lensTakePictureLauncher.launch(uri)
                }.onFailure {
                    deletePendingLensCameraFile()
                    if (showLensOverlay) {
                        lensPreviewResumeTick++
                    }
                    lensErrorMessage = "Не удалось открыть системную камеру"
                }
            }

            fun handlePickedCustomIconUri(uri: android.net.Uri) {
                scope.launch {
                    val saved = withContext(Dispatchers.IO) {
                        AppIconManager.saveCustomIcon(this@MainActivity, uri)
                    }
                    if (saved) {
                        val stamp = System.currentTimeMillis()
                        app.settings.update {
                            it.copy(
                                appIconId = AppIconManager.ICON_CUSTOM,
                                customIconUpdatedAt = stamp,
                            )
                        }
                        AppIconManager.applyTaskDescription(this@MainActivity, AppIconManager.ICON_CUSTOM)
                        Toast.makeText(
                            this@MainActivity,
                            "Свой значок установлен. Можно также закрепить ярлык на рабочем столе.",
                            Toast.LENGTH_SHORT,
                        ).show()
                    } else {
                        Toast.makeText(
                            this@MainActivity,
                            "Не удалось прочитать выбранное изображение",
                            Toast.LENGTH_SHORT,
                        ).show()
                    }
                }
            }

            val customIconGetContentLauncher = rememberLauncherForActivityResult(
                contract = ActivityResultContracts.GetContent(),
            ) { uri ->
                if (uri != null) {
                    handlePickedCustomIconUri(uri)
                }
            }

            val customIconPickVisualMediaLauncher = rememberLauncherForActivityResult(
                contract = ActivityResultContracts.PickVisualMedia(),
            ) { uri ->
                if (uri != null) {
                    handlePickedCustomIconUri(uri)
                }
            }

            fun launchCustomIconPicker() {
                val launched = try {
                    if (ActivityResultContracts.PickVisualMedia.isPhotoPickerAvailable(this@MainActivity)) {
                        customIconPickVisualMediaLauncher.launch(
                            PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)
                        )
                    } else {
                        customIconGetContentLauncher.launch("image/*")
                    }
                    true
                } catch (_: ActivityNotFoundException) {
                    runCatching { customIconGetContentLauncher.launch("image/*") }.isSuccess
                } catch (_: Throwable) {
                    runCatching { customIconGetContentLauncher.launch("image/*") }.isSuccess
                }
                if (!launched) {
                    Toast.makeText(
                        this@MainActivity,
                        "Не удалось открыть галерею",
                        Toast.LENGTH_SHORT,
                    ).show()
                }
            }

            fun disconnectTor(showNotice: Boolean = false) {
                manualTorEnabledState.value = false
                pendingTorNavState.value = null
                app.tabManager.clearAllTorFlags()
                app.torEngine.stop()
                if (showNotice) {
                    scope.launch {
                        snackbarHostState.showSnackbar("Tor отключён")
                    }
                }
            }

            fun handleNavigate(input: String) {
                val active = app.tabManager.state.value.activeTab ?: return
                val effectiveSearch = if (active.isPrivate) {
                    settings.privateSearchEngine
                } else {
                    settings.searchEngine
                }
                val targetUrl = UrlHelper.normalizeInputToUrl(
                    rawInput = input,
                    searchEngine = effectiveSearch,
                    isPrivate = active.isPrivate,
                )
                if (UrlHelper.isHomeUrl(targetUrl)) {
                    pendingTorNavState.value = null
                    app.tabManager.goHome()
                    if (!manualTorEnabledState.value && app.torEngine.status.value.isActive) {
                        app.torEngine.stop()
                    }
                    return
                }

                val isTorSearch = effectiveSearch == BrowserSettingsState.SEARCH_TOR &&
                    UrlHelper.isSearchQueryInput(input)
                val shouldUseTor = isTorSearch || active.isTorTab || manualTorEnabledState.value

                if (shouldUseTor) {
                    app.tabManager.setTabTorMode(active.id, true)
                    val curTor = app.torEngine.status.value
                    if (curTor.phase == TorPhase.CONNECTED &&
                        curTor.httpProxyPort > 0 &&
                        app.memoryMonitor.appliedTorHttpPort.value == curTor.httpProxyPort
                    ) {
                        app.torEngine.touchActivity()
                        pendingTorNavState.value = null
                        app.tabManager.navigateTabToUrl(active.id, targetUrl, isTorTab = true)
                    } else {
                        pendingTorNavState.value = PendingTorNavigation(
                            tabId = active.id,
                            targetUrl = targetUrl,
                            queryDisplay = input.trim(),
                        )
                        app.torEngine.ensureStarted()
                    }
                } else {
                    if (!manualTorEnabledState.value && app.torEngine.status.value.isActive) {
                        app.torEngine.stop()
                    }
                    app.tabManager.navigateTabToUrl(active.id, targetUrl, isTorTab = false)
                }
            }

            fun updateSettingsAndApply(transform: (BrowserSettingsState) -> BrowserSettingsState) {
                val prev = app.settings.current
                app.settings.update(transform)
                val next = app.settings.current
                if (next.themeMode != prev.themeMode) {
                    app.applyThemeRuntime()
                }
                if (!prev.autoTranslateEnabled && next.autoTranslateEnabled) {
                    app.tabManager.state.value.activeWebView?.let { wv ->
                        app.tabManager.state.value.activeTab?.let { tab ->
                            if (!tab.isHome) {
                                app.translator.maybeAutoTranslate(wv, tab.url, tab.title)
                            }
                        }
                    }
                }
                if (next.torUseCustomBridges != prev.torUseCustomBridges ||
                    next.torCustomBridges != prev.torCustomBridges
                ) {
                    app.torEngine.restartIfActive()
                }
                if (next.dnsProvider != prev.dnsProvider ||
                    next.customDohUri != prev.customDohUri
                ) {
                    app.applyDnsRuntime()
                }
            }

            fun triggerMemoryClean(isAuto: Boolean) {
                if (isCleaningMemory) return
                scope.launch {
                    isCleaningMemory = true
                    val result = app.memoryMonitor.cleanMemory(
                        application = app,
                        activeWebView = app.tabManager.state.value.activeWebView,
                        hibernateBackgroundTabs = { app.tabManager.hibernateInactiveTabs() },
                        clearDiskCaches = !isAuto,
                    )
                    memorySnapshotFlow.value = withContext(Dispatchers.IO) { app.memoryMonitor.sampleMemory() }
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

            // Immersive fullscreen video mode: hide status & navigation bars, keep screen on, extend into cutout
            LaunchedEffect(tabsState.isFullscreen) {
                val controller = WindowCompat.getInsetsController(window, window.decorView)
                if (tabsState.isFullscreen) {
                    controller.systemBarsBehavior =
                        WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                    controller.hide(WindowInsetsCompat.Type.systemBars())
                    window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                        val attrs = window.attributes
                        attrs.layoutInDisplayCutoutMode =
                            WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
                        window.attributes = attrs
                    }
                } else {
                    controller.show(WindowInsetsCompat.Type.systemBars())
                    window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                        val attrs = window.attributes
                        attrs.layoutInDisplayCutoutMode =
                            WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_DEFAULT
                        window.attributes = attrs
                    }
                }
            }

            // Activate restored active tab once UI mounts (leaves Home tab lazy, keeps Tor-first flow)
            LaunchedEffect(Unit) {
                val curTor = app.torEngine.status.value
                app.tabManager.activateInitialTabIfNeeded(
                    isTorConnected = curTor.phase == TorPhase.CONNECTED &&
                        curTor.httpProxyPort > 0 &&
                        app.memoryMonitor.appliedTorHttpPort.value == curTor.httpProxyPort,
                    onTorPending = { torTab ->
                        pendingTorNavState.value = PendingTorNavigation(
                            tabId = torTab.id,
                            targetUrl = torTab.url,
                            queryDisplay = UrlHelper.extractHost(torTab.url).ifEmpty { torTab.url },
                        )
                        app.torEngine.ensureStarted()
                    },
                )
            }

            // Asynchronous GitHub Releases self-update check (2.5s after launch, Dispatchers.IO, zero startup impact)
            LaunchedEffect(Unit) {
                delay(2_500L)
                app.appUpdater.checkForUpdates()
                app.appUpdater.state.collect { state ->
                    updateState = state
                }
            }

            // Fast post-page-load settle reclaim:
            // reclaims WebView search-page transient burst within 0.35s..1.55s after page load finishes.
            LaunchedEffect(tabsState.pageLoadFinishedSeq) {
                if (tabsState.pageLoadFinishedSeq == 0L || !app.tabManager.hasAnyLiveWebView) return@LaunchedEffect
                delay(350L)
                val active1 = app.tabManager.state.value.activeTab
                if (!isCleaningMemory && active1 != null && !active1.isHome && !active1.isLoading && !app.tabManager.isActiveTabPdf()) {
                    val audioPlaying1 = app.memoryMonitor.isAudioActive()
                    if (audioPlaying1) {
                        app.memoryMonitor.softReclaimForMedia(app)
                    } else {
                        app.memoryMonitor.softHeapMinimize(app, app.tabManager.state.value.activeWebView)
                    }
                    val snap1 = withContext(Dispatchers.IO) { app.memoryMonitor.sampleMemory() }
                    memorySnapshotFlow.value = snap1
                    if (snap1.displayMb > 48) {
                        delay(1_200L)
                        val active2 = app.tabManager.state.value.activeTab
                        if (!isCleaningMemory && active2 != null && !active2.isHome && !active2.isLoading && !app.tabManager.isActiveTabPdf()) {
                            if (app.memoryMonitor.isAudioActive()) {
                                app.memoryMonitor.softReclaimForMedia(app)
                            } else {
                                app.memoryMonitor.softHeapMinimize(app, app.tabManager.state.value.activeWebView)
                            }
                            memorySnapshotFlow.value = withContext(Dispatchers.IO) { app.memoryMonitor.sampleMemory() }
                        }
                    }
                }
            }

            // Lifecycle-gated RAM badge poller + stateful Rust AndroidMemoryGovernor tick
            // Stops completely when app is backgrounded; uses 10s on Home, 6s during audio playback,
            // 2.5s during heavy page loads, 4s while browsing.
            LaunchedEffect(tabsState.activeTab?.isHome) {
                lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
                    while (isActive) {
                        val snap = withContext(Dispatchers.IO) { app.memoryMonitor.sampleMemory() }
                        memorySnapshotFlow.value = snap
                        val curTabs = app.tabManager.state.value
                        val activeTabNow = curTabs.activeTab
                        val onHome = activeTabNow?.isHome != false
                        val isLoadingNow = activeTabNow?.isLoading == true
                        val hasAudibleMedia = app.memoryMonitor.isAudioActive()
                        val isPdfActive = app.tabManager.isActiveTabPdf()
                        if (!isCleaningMemory && app.tabManager.hasAnyLiveWebView) {
                            if (isLoadingNow) {
                                if (snap.displayMb >= 65 && !isPdfActive && !hasAudibleMedia) {
                                    app.memoryMonitor.softReclaimWhileLoading(app)
                                }
                            } else {
                                val activeTabs = curTabs.tabs.count { !it.isHibernated }
                                val action = LittleChromeNative.governorTick(
                                    pssMb = snap.totalPssMb,
                                    privateDirtyMb = snap.privateDirtyMb,
                                    activeTabs = activeTabs,
                                    hasAudibleMedia = hasAudibleMedia,
                                )
                                val isCriticalOom = snap.displayMb > 350
                                if (isPdfActive && !isCriticalOom) {
                                    if ((action and LittleChromeNative.GOVERNOR_ACTION_DEEP_CLEAN) != 0) {
                                        if (activeTabs > 1) {
                                            app.tabManager.hibernateInactiveTabs()
                                        }
                                        withContext(Dispatchers.Default) {
                                            LittleChromeNative.reclaimNativeHeap()
                                        }
                                    } else if ((action and (LittleChromeNative.GOVERNOR_ACTION_HEAP_MINIMIZE or LittleChromeNative.GOVERNOR_ACTION_RECLAIM_HEAP)) != 0) {
                                        withContext(Dispatchers.Default) {
                                            LittleChromeNative.reclaimNativeHeap()
                                        }
                                    }
                                } else if ((action and LittleChromeNative.GOVERNOR_ACTION_DEEP_CLEAN) != 0) {
                                    triggerMemoryClean(isAuto = true)
                                } else if ((action and LittleChromeNative.GOVERNOR_ACTION_HEAP_MINIMIZE) != 0) {
                                    if (hasAudibleMedia) {
                                        app.memoryMonitor.softReclaimForMedia(app)
                                    } else {
                                        app.memoryMonitor.softHeapMinimize(app, curTabs.activeWebView)
                                    }
                                } else if ((action and LittleChromeNative.GOVERNOR_ACTION_RECLAIM_HEAP) != 0) {
                                    withContext(Dispatchers.Default) {
                                        LittleChromeNative.reclaimNativeHeap()
                                    }
                                }
                            }
                        }
                        val pollIntervalMs = when {
                            onHome -> 10_000L
                            hasAudibleMedia -> 6_000L
                            isLoadingNow -> 2_500L
                            else -> 4_000L
                        }
                        delay(pollIntervalMs)
                    }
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
                    if (app.tabManager.isActiveTabPdf()) {
                        app.tabManager.hibernateInactiveTabs()
                    } else if (app.memoryMonitor.isAudioActive()) {
                        app.tabManager.hibernateInactiveTabs()
                        app.memoryMonitor.softReclaimForMedia(app)
                    } else {
                        triggerMemoryClean(isAuto = true)
                    }
                }
            }

            // Complete pending Tor navigation ONLY after ProxyController async listener confirmed proxy is active
            LaunchedEffect(torStatus.phase, torStatus.httpProxyPort, appliedTorHttpPort, pendingTorNavState.value) {
                val pending = pendingTorNavState.value
                if (pending != null &&
                    torStatus.phase == TorPhase.CONNECTED &&
                    torStatus.httpProxyPort > 0 &&
                    appliedTorHttpPort == torStatus.httpProxyPort
                ) {
                    app.torEngine.touchActivity()
                    pendingTorNavState.value = null
                    app.tabManager.navigateTabToUrl(pending.tabId, pending.targetUrl, isTorTab = true)
                } else if (pending == null && torStatus.phase == TorPhase.ERROR) {
                    manualTorEnabledState.value = false
                }
            }

            // Strict on-demand Tor lifecycle: auto-stop Tor & reset proxy when leaving Tor tabs
            LaunchedEffect(tabsState.activeTabId, tabsState.activeTab?.isTorTab, manualTorEnabledState.value) {
                val active = tabsState.activeTab
                val isActiveTor = active?.isTorTab == true
                if (!isActiveTor && !manualTorEnabledState.value) {
                    pendingTorNavState.value = null
                    if (app.torEngine.status.value.isActive) {
                        app.torEngine.stop()
                    }
                } else if (isActiveTor && active != null) {
                    val curTor = app.torEngine.status.value
                    if (!curTor.isActive && pendingTorNavState.value == null) {
                        if (!active.isHome) {
                            pendingTorNavState.value = PendingTorNavigation(
                                tabId = active.id,
                                targetUrl = active.url,
                                queryDisplay = UrlHelper.extractHost(active.url).ifEmpty { active.url },
                            )
                        }
                        app.torEngine.ensureStarted()
                    } else if (curTor.phase == TorPhase.CONNECTED && curTor.httpProxyPort > 0) {
                        app.torEngine.touchActivity()
                    }
                }
            }

            // Auto-stop Tor after 10 minutes of inactivity when no Tor tab is active (0 wakeups while Tor is IDLE)
            LaunchedEffect(torStatus.isActive) {
                if (!torStatus.isActive) return@LaunchedEffect
                while (isActive) {
                    delay(30_000L)
                    val stopped = app.torEngine.checkIdleTimeout(
                        hasActiveTorTab = app.tabManager.isActiveTabTor(),
                    )
                    if (stopped) {
                        manualTorEnabledState.value = false
                        pendingTorNavState.value = null
                    }
                }
            }

            // Background tab soft-freeze timer (configurable in seconds, minutes, or hours)
            LaunchedEffect(settings.autoHibernateBackgroundTabs, settings.tabSleepIdleSeconds) {
                if (!settings.autoHibernateBackgroundTabs) return@LaunchedEffect
                val sleepMs = settings.tabSleepIdleSeconds.coerceIn(5, 86400) * 1_000L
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

            LaunchedEffect(settings.appIconId, settings.customIconUpdatedAt) {
                AppIconManager.applyTaskDescription(this@MainActivity, settings.appIconId)
            }

            LittleChromeTheme(themeMode = settings.themeMode) {
                Box(modifier = Modifier.fillMaxSize()) {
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
                        val memorySnapshot by memorySnapshotFlow.collectAsState()
                        TabSwitcherScreen(
                            tabs = tabsState.tabs,
                            activeTabId = tabsState.activeTabId,
                            ramDisplayMb = memorySnapshot.displayMb,
                            onSelectTab = { id ->
                                val target = tabsState.tabs.firstOrNull { it.id == id }
                                val curTor = app.torEngine.status.value
                                val torReady = curTor.isConnected &&
                                    curTor.httpProxyPort > 0 &&
                                    appliedTorHttpPort == curTor.httpProxyPort
                                if (target != null && target.isTorTab && !target.isHome && !torReady) {
                                    app.tabManager.selectTab(id, deferLoad = true)
                                    pendingTorNavState.value = PendingTorNavigation(
                                        tabId = target.id,
                                        targetUrl = target.url,
                                        queryDisplay = UrlHelper.extractHost(target.url).ifEmpty { target.url },
                                    )
                                    app.torEngine.ensureStarted()
                                } else {
                                    app.tabManager.selectTab(id)
                                }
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
                                    memorySnapshotFlow.value = withContext(Dispatchers.IO) { app.memoryMonitor.sampleMemory() }
                                }
                            },
                            onToggleAlwaysActive = { id ->
                                app.tabManager.toggleAlwaysActiveTab(id)
                            },
                            onHibernateAll = {
                                app.tabManager.hibernateInactiveTabs()
                                scope.launch {
                                    memorySnapshotFlow.value = withContext(Dispatchers.IO) { app.memoryMonitor.sampleMemory() }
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
                        val memorySnapshot by memorySnapshotFlow.collectAsState()
                        SettingsScreen(
                            settings = settings,
                            memory = memorySnapshot,
                            torStatus = torStatus,
                            isCleaningMemory = isCleaningMemory,
                            lastCleanSummary = lastCleanSummary,
                            autoCleanNextAtMs = autoCleanNextAtMs,
                            onUpdateSettings = ::updateSettingsAndApply,
                            onConnectTor = {
                                manualTorEnabledState.value = true
                                app.torEngine.ensureStarted()
                            },
                            onDisconnectTor = { disconnectTor(showNotice = true) },
                            onCleanMemoryNow = { triggerMemoryClean(isAuto = false) },
                            onClearAllData = { wipeVault ->
                                manualTorEnabledState.value = false
                                pendingTorNavState.value = null
                                app.clearAllBrowserData(wipeVault)
                                activeScreenState.value = ActiveScreen.BROWSER
                                scope.launch {
                                    snackbarHostState.showSnackbar("Все данные браузера удалены")
                                }
                            },
                            onOpenVault = { activeScreenState.value = ActiveScreen.VAULT },
                            onSelectAppIconPreset = { presetId ->
                                val cleanId = AppIconManager.sanitizeIconId(presetId)
                                if (cleanId != AppIconManager.ICON_CUSTOM) {
                                    updateSettingsAndApply { it.copy(appIconId = cleanId) }
                                    AppIconManager.applyTaskDescription(this@MainActivity, cleanId)
                                    scope.launch {
                                        val switched = withContext(Dispatchers.IO) {
                                            AppIconManager.applyLauncherIcon(this@MainActivity, cleanId)
                                        }
                                        val label = AppIconManager.labelForIconId(cleanId)
                                        Toast.makeText(
                                            this@MainActivity,
                                            if (switched) "Иконка «$label» применена" else "Иконка «$label» сохранена",
                                            Toast.LENGTH_SHORT,
                                        ).show()
                                    }
                                }
                            },
                            onPickCustomIcon = { launchCustomIconPicker() },
                            onPinCustomIconShortcut = {
                                val pinned = AppIconManager.requestPinCustomShortcut(
                                    this@MainActivity,
                                    settings.appIconId,
                                )
                                if (!pinned) {
                                    Toast.makeText(
                                        this@MainActivity,
                                        "Текущий лаунчер не поддерживает закрепление ярлыков",
                                        Toast.LENGTH_SHORT,
                                    ).show()
                                }
                            },
                            onResetAppIcon = {
                                scope.launch {
                                    withContext(Dispatchers.IO) {
                                        AppIconManager.resetToDefault(this@MainActivity)
                                    }
                                    updateSettingsAndApply {
                                        it.copy(
                                            appIconId = AppIconManager.ICON_DEFAULT,
                                            customIconUpdatedAt = 0L,
                                        )
                                    }
                                    AppIconManager.applyTaskDescription(
                                        this@MainActivity,
                                        AppIconManager.ICON_DEFAULT,
                                    )
                                    Toast.makeText(
                                        this@MainActivity,
                                        "Иконка сброшена по умолчанию",
                                        Toast.LENGTH_SHORT,
                                    ).show()
                                }
                            },
                            onBack = { activeScreenState.value = ActiveScreen.BROWSER },
                        )
                    }

                    ActiveScreen.VAULT -> {
                        val vaultState by app.vaultManager.state.collectAsState()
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
                            activeWebView = tabsState.activeWebView,
                            isFullscreen = tabsState.isFullscreen,
                            isAtTop = tabsState.isAtTop,
                            isPdfActive = app.tabManager.isActiveTabPdf(),
                            hasLiveWebView = app.tabManager.hasAnyLiveWebView,
                            pendingPrompt = tabsState.pendingPrompt,
                            torStatus = torStatus,
                            pendingTorNav = pendingTorNavState.value,
                            updateState = updateState,
                            memorySnapshotFlow = memorySnapshotFlow,
                            isCleaningMemory = isCleaningMemory,
                            snackbarHostState = snackbarHostState,
                            onNavigate = { input -> handleNavigate(input) },
                            onSelectPrivateSearch = { engine ->
                                updateSettingsAndApply { it.copy(privateSearchEngine = engine) }
                            },
                            onLensClick = { showLensOverlay = true },
                            onClickUpdate = {
                                scope.launch {
                                    app.appUpdater.downloadAndInstall(this@MainActivity)
                                }
                            },
                            onSaveTorBridges = { useCustom, raw ->
                                updateSettingsAndApply {
                                    it.copy(
                                        torUseCustomBridges = useCustom,
                                        torCustomBridges = raw.trim(),
                                    )
                                }
                                app.torEngine.ensureStarted()
                            },
                            onDisconnectTor = { disconnectTor(showNotice = true) },
                            onCancelTor = { cancelPendingTor() },
                            onRetryTor = { app.torEngine.ensureStarted() },
                            onGoHome = {
                                pendingTorNavState.value = null
                                app.tabManager.goHome()
                            },
                            onBack = { app.tabManager.goBack() },
                            onForward = { app.tabManager.goForward() },
                            onReloadOrStop = { app.tabManager.reloadOrStop() },
                            onPullToRefresh = { app.tabManager.reloadActiveTab() },
                            onDismissPrompt = { app.tabManager.dismissPrompt() },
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
                                manualTorEnabledState.value = false
                                pendingTorNavState.value = null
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

                    if (showLensOverlay) {
                        Box(modifier = Modifier.fillMaxSize().zIndex(10f)) {
                            LensCaptureOverlay(
                                onImageCaptured = { jpegBytes ->
                                    startLensUpload(jpegBytes)
                                },
                                onPickFromGallery = {
                                    launchLensGalleryPicker()
                                },
                                onFallbackTakePicture = {
                                    launchLensFallbackCamera()
                                },
                                onDismiss = {
                                    showLensOverlay = false
                                },
                                reopenPreviewTick = lensPreviewResumeTick,
                            )
                        }
                    }

                    if (isUploadingLens) {
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .zIndex(11f)
                                .background(Color(0xD90A0B0D))
                                .padding(24.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Surface(
                                shape = RoundedCornerShape(20.dp),
                                color = Color(0xFF1F2125),
                                tonalElevation = 6.dp,
                                shadowElevation = 10.dp,
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Column(
                                    modifier = Modifier.padding(24.dp),
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                    verticalArrangement = Arrangement.spacedBy(14.dp),
                                ) {
                                    CircularProgressIndicator(
                                        modifier = Modifier.size(36.dp),
                                        strokeWidth = 3.dp,
                                        color = MaterialTheme.colorScheme.primary,
                                    )
                                    Text(
                                        text = "Отправка в Google Объектив…",
                                        color = Color.White,
                                        fontSize = 15.sp,
                                        fontWeight = FontWeight.Medium,
                                    )
                                    TextButton(
                                        onClick = {
                                            lensUploadJob?.cancel()
                                            lensUploadJob = null
                                            isUploadingLens = false
                                        },
                                    ) {
                                        Text("Отмена")
                                    }
                                }
                            }
                        }
                    }

                    if (lensErrorMessage != null) {
                        val errText = lensErrorMessage ?: "Не удалось выполнить поиск"
                        AlertDialog(
                            onDismissRequest = { lensErrorMessage = null },
                            title = { Text("Google Объектив") },
                            text = { Text(errText) },
                            confirmButton = {
                                if (lensRetryBytes != null) {
                                    Button(
                                        onClick = {
                                            val bytes = lensRetryBytes
                                            lensErrorMessage = null
                                            if (bytes != null) {
                                                startLensUpload(bytes)
                                            }
                                        }
                                    ) {
                                        Text("Повторить")
                                    }
                                } else {
                                    Button(
                                        onClick = {
                                            lensErrorMessage = null
                                            launchLensGalleryPicker()
                                        }
                                    ) {
                                        Text("Выбрать другое фото")
                                    }
                                }
                            },
                            dismissButton = {
                                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                    if (lensRetryBytes != null) {
                                        TextButton(
                                            onClick = {
                                                lensErrorMessage = null
                                                launchLensGalleryPicker()
                                            }
                                        ) {
                                            Text("Выбрать другое фото")
                                        }
                                    }
                                    TextButton(
                                        onClick = {
                                            lensErrorMessage = null
                                            lensRetryBytes = null
                                        }
                                    ) {
                                        Text("Закрыть")
                                    }
                                }
                            },
                        )
                    }

                    val activePdfRequest = pdfViewerRequestState.value
                    if (activePdfRequest != null) {
                        Box(modifier = Modifier.fillMaxSize().zIndex(15f)) {
                            PdfViewerOverlay(
                                request = activePdfRequest,
                                onDownloadFile = { url ->
                                    enqueueSystemDownload(
                                        DownloadRequestInfo(
                                            url = url,
                                            userAgent = activePdfRequest.userAgent,
                                            contentDisposition = "attachment; filename=\"${activePdfRequest.title}\"",
                                            mimeType = "application/pdf",
                                            contentLength = -1L,
                                        )
                                    )
                                },
                                onClose = { pdfViewerRequestState.value = null },
                            )
                        }
                    }

                    val customView = fullscreenCustomViewState.value
                    if (customView != null) {
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .zIndex(20f)
                                .background(Color.Black),
                        ) {
                            AndroidView(
                                factory = {
                                    (customView.parent as? ViewGroup)?.removeView(customView)
                                    customView
                                },
                                onRelease = { v ->
                                    (v.parent as? ViewGroup)?.removeView(v)
                                },
                                modifier = Modifier.fillMaxSize(),
                            )
                        }
                    }
                }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        app.tabManager.onAppForegrounded()
        LittleChromeNative.governorNotifyLifecycle(LittleChromeNative.LIFECYCLE_FOREGROUND_RETURN)
    }

    override fun onStop() {
        app.tabManager.onAppBackgrounded()
        LittleChromeNative.governorNotifyLifecycle(LittleChromeNative.LIFECYCLE_BACKGROUND)
        super.onStop()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIncomingIntent(intent)
    }

    override fun onDestroy() {
        runCatching { app.torEngine.stop() }
        runCatching { app.tabManager.closeAllWebViews() }
        runCatching { app.memoryMonitor.stopDohBridge() }
        super.onDestroy()
    }

    private fun cancelPendingTor() {
        val cancelled = pendingTorNavState.value
        pendingTorNavState.value = null
        if (cancelled != null) {
            val curState = app.tabManager.state.value
            val tab = curState.tabs.firstOrNull { it.id == cancelled.tabId }
            if (tab != null) {
                if (tab.isHome) {
                    app.tabManager.setTabTorMode(cancelled.tabId, false)
                } else if (curState.activeTabId == cancelled.tabId && curState.activeWebView == null) {
                    app.tabManager.goHome()
                }
            }
        }
        if (!manualTorEnabledState.value) {
            app.torEngine.stop()
        }
    }

    private fun enqueueSystemDownload(info: DownloadRequestInfo) {
        val targetWebView = app.tabManager.getWebViewForTab(info.tabId)
        WebViewDownloadHelper.startDownload(
            context = this,
            webView = targetWebView,
            url = info.url,
            userAgent = info.userAgent,
            contentDisposition = info.contentDisposition,
            mimeType = info.mimeType,
            isPrivate = info.isPrivate,
        )
    }

    private fun handleExternalSchemeUrl(url: String) {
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
                    if (!fallback.isNullOrBlank() &&
                        (fallback.startsWith("http://", ignoreCase = true) ||
                            fallback.startsWith("https://", ignoreCase = true))
                    ) {
                        val activeId = app.tabManager.state.value.activeTabId
                        if (activeId.isNotBlank()) {
                            app.tabManager.navigateTabToUrl(activeId, fallback)
                        }
                    } else {
                        Toast.makeText(this, "Приложение для ссылки не найдено", Toast.LENGTH_SHORT).show()
                    }
                }
            }.onFailure {
                Toast.makeText(this, "Не удалось открыть внешнюю ссылку", Toast.LENGTH_SHORT).show()
            }
            return
        }

        runCatching {
            val intent = Intent(Intent.ACTION_VIEW, Uri.parse(trimmed)).apply {
                addCategory(Intent.CATEGORY_BROWSABLE)
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            startActivity(intent)
        }.onFailure {
            Toast.makeText(this, "Нет приложения для открытия ссылки", Toast.LENGTH_SHORT).show()
        }
    }

    private fun handleIncomingIntent(intent: Intent?) {
        if (intent == null) return
        val action = intent.action.orEmpty()
        if (action == Intent.ACTION_VIEW) {
            val uri = intent.dataString?.trim()
            if (!uri.isNullOrBlank()) {
                val isPdfIntent = intent.type.equals("application/pdf", ignoreCase = true) ||
                    UrlHelper.isPdfUrl(uri, null)
                when {
                    isPdfIntent &&
                        (uri.startsWith("content://", ignoreCase = true) ||
                            uri.startsWith("file://", ignoreCase = true)) -> {
                        pdfViewerRequestState.value = PdfViewerRequest(
                            url = uri,
                            title = Uri.parse(uri).lastPathSegment ?: "Документ.pdf",
                        )
                        activeScreenState.value = ActiveScreen.BROWSER
                    }
                    IntentRouterActivity.isHttpOrHttpsUrl(uri) -> {
                        app.tabManager.openNewTab(url = uri, switchTo = true, isPdfHint = isPdfIntent)
                        activeScreenState.value = ActiveScreen.BROWSER
                    }
                    uri.startsWith("intent://", ignoreCase = true) -> {
                        handleExternalSchemeUrl(uri)
                    }
                }
            }
            return
        }
        val targetUrl = IntentRouterActivity.extractNavigableUrl(
            intent = intent,
            searchEngine = app.settings.current.searchEngine,
        )
        if (!targetUrl.isNullOrBlank()) {
            app.tabManager.openNewTab(url = targetUrl, switchTo = true)
            activeScreenState.value = ActiveScreen.BROWSER
        }
    }
}

@Composable
private fun BrowserMainScreen(
    settings: BrowserSettingsState,
    tabsCount: Int,
    activeTab: com.littlechrome.browser.engine.BrowserTab?,
    activeWebView: WebView?,
    isFullscreen: Boolean,
    isAtTop: Boolean,
    isPdfActive: Boolean,
    hasLiveWebView: Boolean,
    pendingPrompt: PendingLoginPrompt?,
    torStatus: TorStatus,
    pendingTorNav: PendingTorNavigation?,
    updateState: UpdateUiState,
    memorySnapshotFlow: StateFlow<MemorySnapshot>,
    isCleaningMemory: Boolean,
    snackbarHostState: SnackbarHostState,
    onNavigate: (String) -> Unit,
    onSelectPrivateSearch: (String) -> Unit,
    onLensClick: () -> Unit,
    onClickUpdate: () -> Unit,
    onSaveTorBridges: (useCustom: Boolean, raw: String) -> Unit,
    onDisconnectTor: () -> Unit,
    onCancelTor: () -> Unit,
    onRetryTor: () -> Unit,
    onGoHome: () -> Unit,
    onBack: () -> Unit,
    onForward: () -> Unit,
    onReloadOrStop: () -> Unit,
    onPullToRefresh: () -> Unit,
    onDismissPrompt: () -> Unit,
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
                                            onDismissPrompt()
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

                    if (torStatus.phase == TorPhase.CONNECTED) {
                        Spacer(Modifier.width(6.dp))
                        ToolbarTorPill(onDisconnectTor = onDisconnectTor)
                    }

                    if (settings.showMemoryPillInToolbar) {
                        Spacer(Modifier.width(6.dp))

                        // Isolated child composable so RAM updates never recompose BrowserMainScreen or WebView
                        ToolbarMemoryPill(
                            memoryFlow = memorySnapshotFlow,
                            isCleaningMemory = isCleaningMemory,
                            onCleanMemory = onCleanMemory,
                        )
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
                                    CleanMemoryMenuLabel(
                                        memoryFlow = memorySnapshotFlow,
                                        isCleaningMemory = isCleaningMemory,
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
            }

            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                val showWeb = !isHome && activeWebView != null
                val spinnerColorArgb = colors.primary.toArgb()
                val spinnerBgArgb = colors.surface.toArgb()
                val canPullToRefresh = showWeb && isAtTop && !isFullscreen && !isPdfActive
                val latestCanPullToRefresh by rememberUpdatedState(canPullToRefresh)
                val latestActiveWebView by rememberUpdatedState(activeWebView)
                val latestOnPullToRefresh by rememberUpdatedState(onPullToRefresh)
                var pullRefreshing by remember { mutableStateOf(false) }

                LaunchedEffect(pullRefreshing) {
                    if (pullRefreshing) {
                        delay(2_500L)
                        pullRefreshing = false
                    }
                }

                LaunchedEffect(activeTab?.isLoading, activeTab?.progress) {
                    if (pullRefreshing && (activeTab?.isLoading == false || (activeTab?.progress ?: 0) >= 40)) {
                        pullRefreshing = false
                    }
                }

                // Lazy-mount WebView host only once a real web page is opened
                // so cold-start Home tab stays pure Jetpack Compose (~25-40 MB RAM).
                if (showWeb || hasLiveWebView) {
                    AndroidView(
                        factory = { ctx ->
                            val webHost = FrameLayout(ctx).apply {
                                layoutParams = ViewGroup.LayoutParams(
                                    ViewGroup.LayoutParams.MATCH_PARENT,
                                    ViewGroup.LayoutParams.MATCH_PARENT,
                                )
                                visibility = View.INVISIBLE
                            }
                            SwipeRefreshLayout(ctx).apply {
                                layoutParams = ViewGroup.LayoutParams(
                                    ViewGroup.LayoutParams.MATCH_PARENT,
                                    ViewGroup.LayoutParams.MATCH_PARENT,
                                )
                                tag = webHost
                                setColorSchemeColors(spinnerColorArgb)
                                setProgressBackgroundColorSchemeColor(spinnerBgArgb)
                                setOnChildScrollUpCallback { _, _ ->
                                    !latestCanPullToRefresh || (latestActiveWebView?.canScrollVertically(-1) == true)
                                }
                                setOnRefreshListener {
                                    pullRefreshing = true
                                    latestOnPullToRefresh()
                                }
                                addView(
                                    webHost,
                                    ViewGroup.LayoutParams(
                                        ViewGroup.LayoutParams.MATCH_PARENT,
                                        ViewGroup.LayoutParams.MATCH_PARENT,
                                    ),
                                )
                            }
                        },
                        update = { swipe ->
                            val host = swipe.tag as? FrameLayout ?: return@AndroidView
                            val targetVis = if (showWeb) View.VISIBLE else View.INVISIBLE
                            if (host.visibility != targetVis) {
                                host.visibility = targetVis
                            }
                            if (swipe.visibility != targetVis) {
                                swipe.visibility = targetVis
                            }
                            swipe.isEnabled = latestCanPullToRefresh
                            if (swipe.isRefreshing != pullRefreshing) {
                                swipe.isRefreshing = pullRefreshing
                            }
                            if (!showWeb) {
                                if (host.childCount > 0) {
                                    host.removeAllViews()
                                }
                            } else if (activeWebView != null) {
                                val currentChild = if (host.childCount > 0) host.getChildAt(0) else null
                                if (currentChild !== activeWebView) {
                                    host.removeAllViews()
                                    (activeWebView.parent as? ViewGroup)?.removeView(activeWebView)
                                    host.addView(
                                        activeWebView,
                                        FrameLayout.LayoutParams(
                                            ViewGroup.LayoutParams.MATCH_PARENT,
                                            ViewGroup.LayoutParams.MATCH_PARENT,
                                        ),
                                    )
                                }
                            }
                        },
                        onRelease = { swipe ->
                            (swipe.tag as? FrameLayout)?.removeAllViews()
                        },
                        modifier = Modifier.fillMaxSize(),
                    )
                }

                if (!showWeb) {
                    HomeScreen(
                        searchEngine = settings.searchEngine,
                        privateSearchEngine = settings.privateSearchEngine,
                        isPrivate = activeTab?.isPrivate == true,
                        onSelectPrivateSearch = onSelectPrivateSearch,
                        onSearchSubmit = onNavigate,
                        onLensClick = onLensClick,
                        updateState = updateState,
                        onClickUpdate = onClickUpdate,
                        appIconId = settings.appIconId,
                        customIconUpdatedAt = settings.customIconUpdatedAt,
                    )
                }

                // Overlay progress bar inside the content Box so WebView height never shifts by 2dp
                if (!isFullscreen && activeTab?.isLoading == true && activeTab.progress in 1..99) {
                    LinearProgressIndicator(
                        progress = { activeTab.progress / 100f },
                        modifier = Modifier
                            .align(Alignment.TopCenter)
                            .fillMaxWidth()
                            .height(2.dp)
                            .zIndex(2f),
                        color = colors.primary,
                        trackColor = Color.Transparent,
                    )
                }

                if (pendingPrompt != null) {
                    LoginPromptBar(
                        prompt = pendingPrompt,
                        modifier = Modifier
                            .align(Alignment.BottomCenter)
                            .fillMaxWidth()
                            .zIndex(4f),
                    )
                }

                if (pendingTorNav != null) {
                    TorConnectingOverlay(
                        torStatus = torStatus,
                        queryDisplay = pendingTorNav.queryDisplay,
                        useCustomBridges = settings.torUseCustomBridges,
                        customBridges = settings.torCustomBridges,
                        onSaveCustomBridges = onSaveTorBridges,
                        onCancel = onCancelTor,
                        onRetry = onRetryTor,
                        modifier = Modifier
                            .fillMaxSize()
                            .zIndex(3f),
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
private fun ToolbarTorPill(
    onDisconnectTor: () -> Unit,
) {
    Row(
        modifier = Modifier
            .height(30.dp)
            .clip(RoundedCornerShape(15.dp))
            .background(Color(0xFF7D4698))
            .clickable { onDisconnectTor() }
            .padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = LittleChromeIcons.Shield,
            contentDescription = "Отключить Tor",
            tint = Color.White,
            modifier = Modifier.size(13.dp),
        )
        Spacer(Modifier.width(4.dp))
        Text(
            text = "Tor",
            color = Color.White,
            fontSize = 11.sp,
            fontWeight = FontWeight.SemiBold,
        )
        Spacer(Modifier.width(2.dp))
        Icon(
            imageVector = Icons.Rounded.Close,
            contentDescription = "Отключить Tor",
            tint = Color.White.copy(alpha = 0.85f),
            modifier = Modifier.size(12.dp),
        )
    }
}

@Composable
private fun TorConnectingOverlay(
    torStatus: TorStatus,
    queryDisplay: String,
    useCustomBridges: Boolean,
    customBridges: String,
    onSaveCustomBridges: (useCustom: Boolean, raw: String) -> Unit,
    onCancel: () -> Unit,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    val torPurple = Color(0xFF7D4698)
    val torAccent = Color(0xFFB37CE8)
    val isError = torStatus.phase == TorPhase.ERROR
    var customMode by remember(useCustomBridges) { mutableStateOf(useCustomBridges) }
    var bridgesDraft by remember(customBridges) { mutableStateOf(customBridges) }

    Box(
        modifier = modifier
            .background(colors.background.copy(alpha = 0.94f))
            .padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = RoundedCornerShape(20.dp),
            color = colors.surface,
            tonalElevation = 6.dp,
            shadowElevation = 8.dp,
            border = BorderStroke(1.dp, torPurple.copy(alpha = 0.55f)),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier
                    .verticalScroll(rememberScrollState())
                    .padding(20.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Box(
                        modifier = Modifier
                            .size(42.dp)
                            .clip(CircleShape)
                            .background(torPurple),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = LittleChromeIcons.Shield,
                            contentDescription = null,
                            tint = Color.White,
                            modifier = Modifier.size(22.dp),
                        )
                    }
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = if (isError) "Ошибка подключения Tor" else "Подключение к сети Tor",
                            color = colors.onSurface,
                            fontSize = 16.sp,
                            fontWeight = FontWeight.SemiBold,
                        )
                        if (torStatus.transport.isNotBlank()) {
                            Spacer(Modifier.height(4.dp))
                            Box(
                                modifier = Modifier
                                    .clip(RoundedCornerShape(8.dp))
                                    .background(torPurple.copy(alpha = 0.22f))
                                    .padding(horizontal = 8.dp, vertical = 2.dp),
                            ) {
                                Text(
                                    text = "Транспорт: ${TorEngine.transportLabel(torStatus.transport)}",
                                    color = torAccent,
                                    fontSize = 11.sp,
                                    fontWeight = FontWeight.Medium,
                                )
                            }
                        }
                    }
                }

                if (queryDisplay.isNotBlank()) {
                    Text(
                        text = queryDisplay,
                        color = colors.onSurfaceVariant,
                        fontSize = 13.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }

                if (isError) {
                    Text(
                        text = torStatus.message.ifBlank { "Не удалось установить соединение с сетью Tor." },
                        color = colors.error,
                        fontSize = 13.sp,
                    )
                    Text(
                        text = "Получить свежие мосты (obfs4 / snowflake) можно в Telegram-боте @GetBridgesBot",
                        color = colors.primary,
                        fontSize = 12.sp,
                    )
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        FilterChip(
                            selected = !customMode,
                            onClick = { customMode = false },
                            label = { Text("Авто (obfs4 / Snowflake)") },
                        )
                        FilterChip(
                            selected = customMode,
                            onClick = { customMode = true },
                            label = { Text("Свои мосты") },
                        )
                    }
                    if (customMode) {
                        OutlinedTextField(
                            value = bridgesDraft,
                            onValueChange = { bridgesDraft = it },
                            placeholder = { Text("obfs4 IP:PORT FINGERPRINT cert=... iat-mode=0", fontSize = 12.sp) },
                            minLines = 2,
                            maxLines = 4,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Button(
                                onClick = {
                                    onSaveCustomBridges(true, bridgesDraft.trim())
                                },
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = torPurple,
                                    contentColor = Color.White,
                                ),
                                modifier = Modifier.weight(1f),
                            ) {
                                Text("Сохранить мосты")
                            }
                            OutlinedButton(
                                onClick = {
                                    bridgesDraft = ""
                                    customMode = false
                                    onSaveCustomBridges(false, "")
                                },
                            ) {
                                Text("Сбросить")
                            }
                        }
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.End,
                    ) {
                        TextButton(onClick = onCancel) {
                            Text("Отмена")
                        }
                        Spacer(Modifier.width(8.dp))
                        Button(
                            onClick = {
                                if (!customMode && useCustomBridges) {
                                    onSaveCustomBridges(false, customBridges)
                                } else {
                                    onRetry()
                                }
                            },
                            colors = ButtonDefaults.buttonColors(
                                containerColor = torPurple,
                                contentColor = Color.White,
                            ),
                        ) {
                            Text("Повторить")
                        }
                    }
                } else {
                    LinearProgressIndicator(
                        progress = { torStatus.bootstrapPct.coerceIn(5, 100) / 100f },
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(7.dp)
                            .clip(RoundedCornerShape(4.dp)),
                        color = torAccent,
                        trackColor = colors.surfaceVariant,
                    )
                    Text(
                        text = "Подключение к сети Tor: ${torStatus.bootstrapPct}%…",
                        color = colors.onSurface,
                        fontSize = 14.sp,
                        fontWeight = FontWeight.Medium,
                    )
                    if (torStatus.message.isNotBlank() && !torStatus.message.startsWith("Подключение к сети Tor")) {
                        Text(
                            text = torStatus.message,
                            color = colors.onSurfaceVariant,
                            fontSize = 12.sp,
                        )
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.End,
                    ) {
                        TextButton(onClick = onCancel) {
                            Text("Отмена")
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ToolbarMemoryPill(
    memoryFlow: StateFlow<MemorySnapshot>,
    isCleaningMemory: Boolean,
    onCleanMemory: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val memorySnapshot by memoryFlow.collectAsState()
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

@Composable
private fun CleanMemoryMenuLabel(
    memoryFlow: StateFlow<MemorySnapshot>,
    isCleaningMemory: Boolean,
) {
    val memorySnapshot by memoryFlow.collectAsState()
    Text(
        if (isCleaningMemory) "Очистка памяти…"
        else "Очистить память · ${memorySnapshot.displayMb} МБ"
    )
}

/**
 * Slim single-row keyboard-accessory bar docked right above the IME so autofill suggestions
 * and save prompts NEVER cover Google's "Next" button or form inputs.
 */
@Composable
private fun LoginPromptBar(
    prompt: PendingLoginPrompt,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    Surface(
        color = colors.surface,
        tonalElevation = 4.dp,
        shadowElevation = 6.dp,
        border = BorderStroke(0.5.dp, colors.outline.copy(alpha = 0.45f)),
        modifier = modifier.fillMaxWidth(),
    ) {
        when (prompt) {
            is PendingLoginPrompt.Select -> {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 46.dp)
                        .padding(start = 10.dp, end = 4.dp, top = 5.dp, bottom = 5.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Row(
                        modifier = Modifier
                            .weight(1f)
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        for (opt in prompt.options.take(6)) {
                            val label = opt.username.ifEmpty {
                                UrlHelper.extractHost(opt.url).ifEmpty { "(логин)" }
                            }
                            Row(
                                modifier = Modifier
                                    .height(34.dp)
                                    .clip(RoundedCornerShape(17.dp))
                                    .background(colors.surfaceVariant)
                                    .border(1.dp, colors.outline.copy(alpha = 0.5f), RoundedCornerShape(17.dp))
                                    .clickable { prompt.onConfirm(opt) }
                                    .padding(horizontal = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Icon(
                                    imageVector = LittleChromeIcons.Key,
                                    contentDescription = null,
                                    tint = colors.primary,
                                    modifier = Modifier.size(14.dp),
                                )
                                Spacer(Modifier.width(6.dp))
                                Text(
                                    text = label,
                                    color = colors.onSurface,
                                    fontSize = 13.sp,
                                    fontWeight = FontWeight.Medium,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                    IconButton(
                        onClick = prompt.onDismiss,
                        modifier = Modifier.size(34.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.Close,
                            contentDescription = "Закрыть",
                            tint = colors.onSurfaceVariant,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }

            is PendingLoginPrompt.Save -> {
                val subtitle = prompt.username.ifEmpty { UrlHelper.extractHost(prompt.origin) }
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 48.dp)
                        .padding(start = 12.dp, end = 4.dp, top = 5.dp, bottom = 5.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = LittleChromeIcons.Key,
                        contentDescription = null,
                        tint = colors.primary,
                        modifier = Modifier.size(16.dp),
                    )
                    Spacer(Modifier.width(8.dp))
                    Text(
                        text = if (subtitle.isNotEmpty()) "Сохранить: $subtitle" else "Сохранить пароль?",
                        color = colors.onSurface,
                        fontSize = 13.sp,
                        fontWeight = FontWeight.Medium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    Spacer(Modifier.width(8.dp))
                    Button(
                        onClick = prompt.onConfirm,
                        shape = RoundedCornerShape(16.dp),
                        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
                        modifier = Modifier.height(34.dp),
                    ) {
                        Text("Сохранить", fontSize = 12.sp)
                    }
                    IconButton(
                        onClick = prompt.onDismiss,
                        modifier = Modifier.size(34.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.Close,
                            contentDescription = "Не сейчас",
                            tint = colors.onSurfaceVariant,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                }
            }
        }
    }
}
