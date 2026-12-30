package com.littlechrome.browser.ui

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color as AndroidColor
import android.graphics.pdf.PdfRenderer
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.webkit.CookieManager
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.rememberTransformableState
import androidx.compose.foundation.gestures.transformable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.littlechrome.browser.engine.MemoryMonitor
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.File
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.atomic.AtomicBoolean

data class PdfViewerRequest(
    val url: String,
    val title: String,
    val userAgent: String = "",
)

/**
 * In-app lazy `PdfRenderer` viewer:
 * - Renders only visible pages at bounded screen-width resolution (`<= 1440 px`).
 * - Immediately closes each `PdfRenderer.Page` after drawing and recycles bitmaps on dispose.
 * - Zero auto-scroll / zero CSS scroll-anchoring jumps.
 */
@Composable
fun PdfViewerOverlay(
    request: PdfViewerRequest,
    onDownloadFile: (url: String) -> Unit,
    onClose: () -> Unit,
) {
    val context = LocalContext.current
    val colors = MaterialTheme.colorScheme

    var isLoading by remember(request.url) { mutableStateOf(true) }
    var errorMessage by remember(request.url) { mutableStateOf<String?>(null) }
    var pageCount by remember(request.url) { mutableIntStateOf(0) }
    var rendererHolder by remember(request.url) { mutableStateOf<PdfSessionHolder?>(null) }

    LaunchedEffect(request.url) {
        isLoading = true
        errorMessage = null
        val loaded = withContext(Dispatchers.IO) {
            openPdfSession(context, request)
        }
        loaded.onSuccess { holder ->
            rendererHolder?.close()
            rendererHolder = holder
            pageCount = holder.pageCount
            isLoading = false
        }.onFailure { err ->
            errorMessage = err.message ?: "Не удалось открыть PDF"
            isLoading = false
        }
    }

    DisposableEffect(request.url) {
        onDispose {
            rendererHolder?.close()
            rendererHolder = null
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.background)
            .statusBarsPadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.surface)
                .padding(horizontal = 6.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onClose) {
                Icon(
                    Icons.AutoMirrored.Rounded.ArrowBack,
                    contentDescription = "Закрыть PDF",
                    tint = colors.onSurface,
                )
            }
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = request.title.ifBlank { "PDF документ" },
                    color = colors.onSurface,
                    fontSize = 15.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (pageCount > 0) {
                    Text(
                        text = "Страниц: $pageCount",
                        color = colors.onSurfaceVariant,
                        fontSize = 11.sp,
                    )
                }
            }
            if (request.url.startsWith("http://", ignoreCase = true) ||
                request.url.startsWith("https://", ignoreCase = true)
            ) {
                IconButton(onClick = { onDownloadFile(request.url) }) {
                    Icon(
                        LittleChromeIcons.Download,
                        contentDescription = "Скачать PDF",
                        tint = colors.primary,
                    )
                }
            }
        }

        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            when {
                isLoading -> {
                    Column(
                        modifier = Modifier.align(Alignment.Center),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        CircularProgressIndicator(modifier = Modifier.size(34.dp))
                        Text(
                            text = "Загрузка PDF…",
                            color = colors.onSurfaceVariant,
                            fontSize = 13.sp,
                        )
                    }
                }
                errorMessage != null -> {
                    Column(
                        modifier = Modifier
                            .align(Alignment.Center)
                            .padding(24.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Text(
                            text = errorMessage ?: "Ошибка PDF",
                            color = colors.error,
                            fontSize = 14.sp,
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            TextButton(onClick = { onDownloadFile(request.url) }) {
                                Text("Скачать файл")
                            }
                            TextButton(onClick = onClose) {
                                Text("Закрыть")
                            }
                        }
                    }
                }
                rendererHolder != null && pageCount > 0 -> {
                    val holder = rendererHolder!!
                    val listState = rememberLazyListState()
                    var scale by remember { mutableFloatStateOf(1f) }
                    val transformState = rememberTransformableState { zoomChange, _, _ ->
                        scale = (scale * zoomChange).coerceIn(1f, 3f)
                    }

                    BoxWithConstraints(
                        modifier = Modifier
                            .fillMaxSize()
                            .clipToBounds()
                            .transformable(state = transformState, canPan = { false }),
                    ) {
                        val maxWidthPx = with(LocalDensity.current) {
                            maxWidth.toPx().toInt().coerceIn(320, MAX_PDF_PAGE_WIDTH_PX)
                        }

                        LazyColumn(
                            state = listState,
                            contentPadding = PaddingValues(12.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                            modifier = Modifier
                                .fillMaxSize()
                                .graphicsLayer {
                                    scaleX = scale
                                    scaleY = scale
                                },
                        ) {
                            items(
                                count = pageCount,
                                key = { idx -> idx },
                            ) { pageIndex ->
                                PdfPageCard(
                                    holder = holder,
                                    pageIndex = pageIndex,
                                    targetWidthPx = maxWidthPx,
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun PdfPageCard(
    holder: PdfSessionHolder,
    pageIndex: Int,
    targetWidthPx: Int,
) {
    var bitmap by remember(holder, pageIndex, targetWidthPx) { mutableStateOf<Bitmap?>(null) }
    var aspectRatio by remember(holder, pageIndex) { mutableFloatStateOf(1f / 1.414f) }

    LaunchedEffect(holder, pageIndex, targetWidthPx) {
        val rendered = withContext(Dispatchers.IO) {
            holder.renderPage(pageIndex, targetWidthPx)
        }
        if (rendered != null) {
            aspectRatio = rendered.width.toFloat() / rendered.height.toFloat().coerceAtLeast(1f)
            bitmap = rendered
        }
    }

    DisposableEffect(holder, pageIndex, targetWidthPx) {
        onDispose {
            val bmp = bitmap
            bitmap = null
            if (bmp != null && !bmp.isRecycled) {
                bmp.recycle()
            }
        }
    }

    Surface(
        shape = RoundedCornerShape(8.dp),
        color = Color.White,
        shadowElevation = 3.dp,
        modifier = Modifier
            .fillMaxWidth()
            .aspectRatio(aspectRatio.coerceIn(0.3f, 3.0f)),
    ) {
        val bmp = bitmap
        if (bmp != null && !bmp.isRecycled) {
            Image(
                bitmap = bmp.asImageBitmap(),
                contentDescription = "Страница ${pageIndex + 1}",
                contentScale = ContentScale.FillWidth,
                modifier = Modifier.fillMaxSize(),
            )
        } else {
            Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Text(
                    text = "${pageIndex + 1}",
                    color = Color(0xFF888888),
                    fontSize = 13.sp,
                )
            }
        }
    }
}

private class PdfSessionHolder(
    private val fileDescriptor: ParcelFileDescriptor,
    private val renderer: PdfRenderer,
    private val tempFileToDelete: File?,
) {
    private val mutex = Mutex()
    private val closeStarted = AtomicBoolean(false)
    @Volatile
    private var closed = false

    val pageCount: Int
        get() = if (closed) 0 else renderer.pageCount

    suspend fun renderPage(index: Int, maxTargetWidthPx: Int): Bitmap? {
        if (closed) return null
        return mutex.withLock {
            if (closed || index < 0 || index >= renderer.pageCount) return@withLock null
            runCatching {
                renderer.openPage(index).use { page ->
                    val boundedW = maxTargetWidthPx.coerceIn(320, MAX_PDF_PAGE_WIDTH_PX)
                    val scale = boundedW.toFloat() / page.width.toFloat().coerceAtLeast(1f)
                    val targetW = (page.width * scale).toInt().coerceIn(1, MAX_PDF_PAGE_WIDTH_PX)
                    val targetH = (page.height * scale).toInt().coerceIn(1, MAX_PDF_PAGE_HEIGHT_PX)
                    val bmp = Bitmap.createBitmap(targetW, targetH, Bitmap.Config.ARGB_8888)
                    Canvas(bmp).drawColor(AndroidColor.WHITE)
                    page.render(bmp, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                    bmp
                }
            }.getOrNull()
        }
    }

    fun close() {
        if (!closeStarted.compareAndSet(false, true)) return
        closed = true
        runBlocking {
            mutex.withLock {
                runCatching { renderer.close() }
                runCatching { fileDescriptor.close() }
                tempFileToDelete?.let { runCatching { it.delete() } }
            }
        }
    }
}

private fun openPdfSession(context: Context, request: PdfViewerRequest): Result<PdfSessionHolder> {
    return runCatching {
        val pdfDir = File(context.cacheDir, "pdfs").apply { mkdirs() }
        // Clean up any stale cached PDFs before creating a new one
        pdfDir.listFiles()?.forEach { f ->
            if (f.isFile && System.currentTimeMillis() - f.lastModified() > 30 * 60 * 1000L) {
                runCatching { f.delete() }
            }
        }

        val urlStr = request.url
        val tempFile = File.createTempFile("lc_pdf_", ".pdf", pdfDir)
        var succeeded = false
        try {
            if (urlStr.startsWith("content://", ignoreCase = true) ||
                urlStr.startsWith("file://", ignoreCase = true)
            ) {
                val uri = Uri.parse(urlStr)
                val input = context.contentResolver.openInputStream(uri)
                    ?: throw IllegalStateException("Не удалось открыть локальный PDF")
                input.use { src ->
                    FileOutputStream(tempFile).use { dst ->
                        src.copyTo(dst)
                    }
                }
            } else {
                downloadPdfToTempFile(urlStr, request.userAgent, tempFile)
            }
            if (!tempFile.isFile || tempFile.length() <= 0L) {
                throw IllegalStateException("PDF-файл пуст")
            }
            val pfd = ParcelFileDescriptor.open(tempFile, ParcelFileDescriptor.MODE_READ_ONLY)
            val renderer = PdfRenderer(pfd)
            succeeded = true
            PdfSessionHolder(pfd, renderer, tempFile)
        } finally {
            if (!succeeded) {
                runCatching { tempFile.delete() }
            }
        }
    }
}

private fun downloadPdfToTempFile(urlStr: String, userAgent: String, target: File) {
    var currentUrl = urlStr
    var conn: HttpURLConnection? = null
    try {
        var redirects = 0
        while (redirects < 5) {
            val next = (URL(currentUrl).openConnection() as HttpURLConnection).apply {
                requestMethod = "GET"
                connectTimeout = 12_000
                readTimeout = 25_000
                instanceFollowRedirects = false
                if (userAgent.isNotBlank()) {
                    setRequestProperty("User-Agent", userAgent)
                }
                val cookies = if (MemoryMonitor.hasLoadedWebView) {
                    runCatching { CookieManager.getInstance().getCookie(currentUrl) }.getOrNull()
                } else {
                    null
                }
                if (!cookies.isNullOrBlank()) {
                    setRequestProperty("Cookie", cookies)
                }
            }
            val code = next.responseCode
            if (code in listOf(301, 302, 303, 307, 308)) {
                val loc = next.getHeaderField("Location")
                next.disconnect()
                if (loc.isNullOrBlank()) throw IllegalStateException("Пустой редирект PDF")
                currentUrl = URL(URL(currentUrl), loc).toString()
                redirects++
            } else {
                conn = next
                break
            }
        }
        val active = conn ?: throw IllegalStateException("Слишком много перенаправлений")
        if (active.responseCode !in 200..299) {
            throw IllegalStateException("Сервер вернул HTTP ${active.responseCode}")
        }
        active.inputStream.use { input ->
            FileOutputStream(target).use { output ->
                val buf = ByteArray(16 * 1024)
                var total = 0L
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    total += n
                    if (total > MAX_PDF_BYTES) {
                        throw IllegalStateException("PDF превышает лимит 100 МБ")
                    }
                    output.write(buf, 0, n)
                }
                output.flush()
            }
        }
    } finally {
        runCatching { conn?.disconnect() }
    }
}

private const val MAX_PDF_PAGE_WIDTH_PX = 1440
private const val MAX_PDF_PAGE_HEIGHT_PX = 2880
private const val MAX_PDF_BYTES = 100L * 1024L * 1024L
