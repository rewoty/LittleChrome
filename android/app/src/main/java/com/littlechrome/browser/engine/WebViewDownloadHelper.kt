package com.littlechrome.browser.engine

import android.app.DownloadManager
import android.content.ContentValues
import android.content.Context
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.webkit.CookieManager
import android.webkit.JavascriptInterface
import android.webkit.MimeTypeMap
import android.webkit.URLUtil
import android.webkit.WebView
import android.widget.Toast
import org.json.JSONObject
import java.io.BufferedOutputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.net.URLDecoder
import java.text.SimpleDateFormat
import java.util.Base64
import java.util.Date
import java.util.Locale
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors

data class ParsedDataUrl(
    val mimeType: String,
    val bytes: ByteArray,
)

enum class DownloadScheme {
    HTTP_HTTPS,
    DATA,
    BLOB,
    UNSUPPORTED,
}

/**
 * Handles WebView downloads across `http://`, `https://`, `data:`, and `blob:` URLs for both
 * regular browser tabs and Custom Tabs without requiring legacy storage permissions on Android 10+.
 */
object WebViewDownloadHelper {
    const val JS_BRIDGE_NAME = "__lcDownload"
    const val MAX_CLIENT_DOWNLOAD_BYTES: Long = 64L * 1024L * 1024L
    private const val STREAM_CHUNK_BYTES = 262_140 // exact multiple of 3 for clean Base64 chunks
    private const val SESSION_TTL_MS = 120_000L

    private val ioExecutor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "lc-download-io").apply { isDaemon = true }
    }
    private val mainHandler: Handler by lazy { Handler(Looper.getMainLooper()) }

    private val MIME_TO_EXT: Map<String, String> = mapOf(
        "image/png" to "png",
        "image/jpeg" to "jpg",
        "image/jpg" to "jpg",
        "image/webp" to "webp",
        "image/gif" to "gif",
        "image/svg+xml" to "svg",
        "image/avif" to "avif",
        "image/bmp" to "bmp",
        "application/pdf" to "pdf",
        "text/plain" to "txt",
        "text/csv" to "csv",
        "text/html" to "html",
        "application/json" to "json",
        "application/xml" to "xml",
        "text/xml" to "xml",
        "application/zip" to "zip",
        "application/gzip" to "gz",
        "audio/mpeg" to "mp3",
        "audio/ogg" to "ogg",
        "audio/wav" to "wav",
        "video/mp4" to "mp4",
        "video/webm" to "webm",
        "application/vnd.android.package-archive" to "apk",
    )

    private val RF5987_FILENAME_RE = Regex(
        """filename\*\s*=\s*(?:UTF-8''|utf-8''|[^']*'[^']*')([^;\r\n]+)""",
        RegexOption.IGNORE_CASE,
    )
    private val QUOTED_FILENAME_RE = Regex(
        """filename\s*=\s*"([^"\r\n]+)"""",
        RegexOption.IGNORE_CASE,
    )
    private val BARE_FILENAME_RE = Regex(
        """filename\s*=\s*([^;\s"\r\n]+)""",
        RegexOption.IGNORE_CASE,
    )

    /**
     * Lightweight, idempotent page hook that:
     * 1) Delays `URL.revokeObjectURL` by 15 seconds so asynchronous WebView `DownloadListener`
     *    handoffs can still `fetch(blobUrl)` after `<a download>.click(); URL.revokeObjectURL(u)`.
     * 2) Captures the `download` filename attribute from both attached and detached `<a>` clicks.
     */
    const val BLOB_GUARD_HOOK_JS: String = """
        (function(){
          try {
            if (window.__lcDlHooked) return;
            window.__lcDlHooked = true;
            var recordAnchor = function(el) {
              if (!el || el.tagName !== 'A') return;
              var h = el.href || '';
              if (h.indexOf('blob:') === 0 || h.indexOf('data:') === 0) {
                var n = el.getAttribute('download') || '';
                window.__lcLastDlHint = {
                  prefix: h.slice(0, 128),
                  len: h.length,
                  name: n,
                  ts: Date.now()
                };
              }
            };
            if (window.URL && typeof window.URL.revokeObjectURL === 'function') {
              var origRevoke = window.URL.revokeObjectURL.bind(window.URL);
              window.URL.revokeObjectURL = function(u) {
                if (typeof u === 'string' && u.indexOf('blob:') === 0) {
                  setTimeout(function() {
                    try { origRevoke(u); } catch (e) {}
                  }, 15000);
                  return;
                }
                return origRevoke(u);
              };
            }
            if (window.HTMLAnchorElement && HTMLAnchorElement.prototype && HTMLAnchorElement.prototype.click) {
              var origClick = HTMLAnchorElement.prototype.click;
              HTMLAnchorElement.prototype.click = function() {
                try { recordAnchor(this); } catch (e) {}
                return origClick.apply(this, arguments);
              };
            }
            document.addEventListener('click', function(ev) {
              try {
                var t = ev && ev.target;
                var a = t && t.closest ? t.closest('a[download],a[href^="blob:"],a[href^="data:"]') : null;
                if (a) recordAnchor(a);
              } catch (e) {}
            }, true);
          } catch (e) {}
        })();
    """

    fun classifyScheme(url: String?): DownloadScheme {
        val trimmed = url?.trim().orEmpty()
        if (trimmed.isEmpty()) return DownloadScheme.UNSUPPORTED
        return when {
            trimmed.startsWith("http://", ignoreCase = true) ||
                trimmed.startsWith("https://", ignoreCase = true) -> DownloadScheme.HTTP_HTTPS
            trimmed.startsWith("data:", ignoreCase = true) -> DownloadScheme.DATA
            trimmed.startsWith("blob:", ignoreCase = true) -> DownloadScheme.BLOB
            else -> DownloadScheme.UNSUPPORTED
        }
    }

    fun isHttpOrHttps(url: String?): Boolean = classifyScheme(url) == DownloadScheme.HTTP_HTTPS

    fun injectBlobGuardHook(webView: WebView?, url: String?) {
        if (webView == null || !isHttpOrHttps(url)) return
        runCatching { webView.evaluateJavascript(BLOB_GUARD_HOOK_JS, null) }
    }

    /**
     * Parses RFC 2397 `data:[<mediatype>][;base64],<data>` URIs safely on JVM and Android 8+.
     */
    fun parseDataUrl(url: String, maxBytes: Long = MAX_CLIENT_DOWNLOAD_BYTES): ParsedDataUrl? {
        val trimmed = url.trim()
        if (!trimmed.startsWith("data:", ignoreCase = true)) return null
        val commaIdx = trimmed.indexOf(',')
        if (commaIdx < 5) return null

        val header = trimmed.substring(5, commaIdx)
        val payload = trimmed.substring(commaIdx + 1)
        val headerParts = header.split(';').map { it.trim() }.filter { it.isNotEmpty() }
        val isBase64 = headerParts.any { it.equals("base64", ignoreCase = true) }
        val rawMime = headerParts.firstOrNull {
            !it.equals("base64", ignoreCase = true) && !it.contains('=')
        }.orEmpty().lowercase(Locale.ROOT)
        val mimeType = if (rawMime.contains('/')) rawMime else "application/octet-stream"

        val bytes = try {
            if (isBase64) {
                // Some web pages percent-encode base64 payloads (%2B, %2F, %3D, %0A).
                val normalized = if (payload.contains('%')) {
                    runCatching { percentDecodeUtf8(payload) }.getOrDefault(payload)
                } else {
                    payload
                }
                val stripped = stripAsciiWhitespace(normalized)
                if (stripped.isEmpty()) return null
                val estimatedBytes = (stripped.length.toLong() * 3L) / 4L
                if (estimatedBytes > maxBytes + 1024L) return null
                Base64.getDecoder().decode(stripped)
            } else {
                val decoded = percentDecodeBytes(payload)
                if (decoded.size.toLong() > maxBytes) return null
                decoded
            }
        } catch (_: Throwable) {
            return null
        }

        if (bytes.size.toLong() > maxBytes) return null
        val effectiveMime = resolveEffectiveMime(mimeType, bytes)
        return ParsedDataUrl(mimeType = effectiveMime, bytes = bytes)
    }

    internal fun sniffMimeType(bytes: ByteArray): String? {
        if (bytes.size >= 8 &&
            bytes[0] == 0x89.toByte() &&
            bytes[1] == 0x50.toByte() &&
            bytes[2] == 0x4E.toByte() &&
            bytes[3] == 0x47.toByte() &&
            bytes[4] == 0x0D.toByte() &&
            bytes[5] == 0x0A.toByte() &&
            bytes[6] == 0x1A.toByte() &&
            bytes[7] == 0x0A.toByte()
        ) {
            return "image/png"
        }
        if (bytes.size >= 3 &&
            bytes[0] == 0xFF.toByte() &&
            bytes[1] == 0xD8.toByte() &&
            bytes[2] == 0xFF.toByte()
        ) {
            return "image/jpeg"
        }
        if (bytes.size >= 5 &&
            bytes[0] == 0x25.toByte() && // %
            bytes[1] == 0x50.toByte() && // P
            bytes[2] == 0x44.toByte() && // D
            bytes[3] == 0x46.toByte() && // F
            bytes[4] == 0x2D.toByte()    // -
        ) {
            return "application/pdf"
        }
        if (bytes.size >= 12 &&
            bytes[0] == 0x52.toByte() && bytes[1] == 0x49.toByte() &&
            bytes[2] == 0x46.toByte() && bytes[3] == 0x46.toByte() &&
            bytes[8] == 0x57.toByte() && bytes[9] == 0x45.toByte() &&
            bytes[10] == 0x42.toByte() && bytes[11] == 0x50.toByte()
        ) {
            return "image/webp"
        }
        if (bytes.size >= 6 &&
            bytes[0] == 0x47.toByte() && bytes[1] == 0x49.toByte() &&
            bytes[2] == 0x46.toByte() && bytes[3] == 0x38.toByte()
        ) {
            return "image/gif"
        }
        if (bytes.size >= 4 &&
            bytes[0] == 0x50.toByte() && bytes[1] == 0x4B.toByte() &&
            bytes[2] == 0x03.toByte() && bytes[3] == 0x04.toByte()
        ) {
            return "application/zip"
        }
        return null
    }

    internal fun resolveEffectiveMime(declaredMime: String?, sampleBytes: ByteArray?): String {
        val clean = declaredMime?.substringBefore(';')?.trim()?.lowercase(Locale.ROOT).orEmpty()
        if (clean.isNotEmpty() && clean != "application/octet-stream" && clean.contains('/')) {
            return clean
        }
        val sniffed = sampleBytes?.let { sniffMimeType(it) }
        return sniffed ?: if (clean.contains('/')) clean else "application/octet-stream"
    }

    internal fun extensionForMimeType(mimeType: String?): String? {
        val clean = mimeType?.substringBefore(';')?.trim()?.lowercase(Locale.ROOT).orEmpty()
        if (clean.isEmpty() || clean == "application/octet-stream") return null
        MIME_TO_EXT[clean]?.let { return it }
        return runCatching {
            MimeTypeMap.getSingleton()?.getExtensionFromMimeType(clean)
        }.getOrNull()?.takeIf { it.isNotBlank() }
    }

    internal fun extractFilenameFromContentDisposition(contentDisposition: String?): String? {
        if (contentDisposition.isNullOrBlank()) return null
        RF5987_FILENAME_RE.find(contentDisposition)?.groupValues?.getOrNull(1)?.let { encoded ->
            val decoded = runCatching {
                URLDecoder.decode(encoded.trim().trim('"'), "UTF-8")
            }.getOrDefault(encoded.trim().trim('"'))
            if (decoded.isNotBlank()) return decoded
        }
        QUOTED_FILENAME_RE.find(contentDisposition)?.groupValues?.getOrNull(1)?.let { name ->
            if (name.isNotBlank()) return name
        }
        BARE_FILENAME_RE.find(contentDisposition)?.groupValues?.getOrNull(1)?.let { name ->
            if (name.isNotBlank()) return name
        }
        return null
    }

    fun sanitizeFileName(raw: String): String {
        val base = raw
            .replace('\\', '/')
            .substringAfterLast('/')
            .trim()
            .replace(Regex("""[\x00-\x1F<>:"|?*]"""), "_")
            .replace(Regex("""^\.+"""), "")
            .trim()
        val bounded = if (base.length > 120) base.take(120).trimEnd('.') else base
        return bounded.ifBlank { "download" }
    }

    fun resolveDownloadFileName(
        url: String,
        contentDisposition: String?,
        mimeType: String?,
        suggestedName: String? = null,
        timestampSuffix: String = defaultTimestampSuffix(),
    ): String {
        val ext = extensionForMimeType(mimeType)
        val rawCandidate = suggestedName?.trim()?.takeIf { it.isNotEmpty() }
            ?: extractFilenameFromContentDisposition(contentDisposition)?.trim()?.takeIf { it.isNotEmpty() }
            ?: when (classifyScheme(url)) {
                DownloadScheme.HTTP_HTTPS -> {
                    val guessed = runCatching {
                        URLUtil.guessFileName(url, contentDisposition, mimeType)
                    }.getOrNull()?.takeIf { it.isNotBlank() }
                    guessed ?: extractNameFromHttpUrl(url)
                }
                else -> {
                    val prefix = when {
                        mimeType?.startsWith("image/", ignoreCase = true) == true -> "littlechrome_image"
                        mimeType.equals("application/pdf", ignoreCase = true) -> "littlechrome_document"
                        else -> "littlechrome_file"
                    }
                    "${prefix}_$timestampSuffix"
                }
            }

        var safe = sanitizeFileName(rawCandidate)
        val hasKnownExtension = safe.contains('.') &&
            safe.substringAfterLast('.').length in 1..6 &&
            !safe.endsWith(".bin", ignoreCase = true)

        if (!ext.isNullOrBlank()) {
            if (safe.endsWith(".bin", ignoreCase = true)) {
                safe = safe.dropLast(4) + ".$ext"
            } else if (!hasKnownExtension) {
                safe = "$safe.$ext"
            }
        }
        return safe
    }

    private fun extractNameFromHttpUrl(url: String): String {
        val withoutQuery = url.substringBefore('?').substringBefore('#')
        val seg = withoutQuery.substringAfterLast('/').trim()
        return if (seg.isNotBlank() && !seg.contains("://")) seg else "download"
    }

    private fun defaultTimestampSuffix(): String {
        return SimpleDateFormat("yyyyMMdd_HHmmss", Locale.US).format(Date())
    }

    private fun stripAsciiWhitespace(input: String): String {
        val sb = StringBuilder(input.length)
        for (c in input) {
            if (c != ' ' && c != '\n' && c != '\r' && c != '\t') {
                sb.append(c)
            }
        }
        return sb.toString()
    }

    private fun percentDecodeUtf8(input: String): String {
        return String(percentDecodeBytes(input), Charsets.UTF_8)
    }

    private fun percentDecodeBytes(input: String): ByteArray {
        val out = ByteArrayOutputStream(input.length)
        var i = 0
        val len = input.length
        while (i < len) {
            val c = input[i]
            if (c == '%' && i + 2 < len) {
                val hi = Character.digit(input[i + 1], 16)
                val lo = Character.digit(input[i + 2], 16)
                if (hi >= 0 && lo >= 0) {
                    out.write((hi shl 4) or lo)
                    i += 3
                    continue
                }
            }
            if (c.code < 0x80) {
                out.write(c.code)
            } else {
                out.write(c.toString().toByteArray(Charsets.UTF_8))
            }
            i++
        }
        return out.toByteArray()
    }

    /**
     * Entry point for all WebView downloads (`http://`, `https://`, `data:`, `blob:`).
     */
    fun startDownload(
        context: Context,
        webView: WebView?,
        url: String,
        userAgent: String,
        contentDisposition: String?,
        mimeType: String?,
        isPrivate: Boolean = false,
    ) {
        val appCtx = context.applicationContext
        when (classifyScheme(url)) {
            DownloadScheme.HTTP_HTTPS -> {
                enqueueHttpDownload(appCtx, url, userAgent, contentDisposition, mimeType, isPrivate)
            }
            DownloadScheme.DATA -> {
                handleDataUrlDownload(appCtx, webView, url, contentDisposition, mimeType)
            }
            DownloadScheme.BLOB -> {
                if (webView == null) {
                    showToast(appCtx, "Не удалось загрузить файл из вкладки")
                    return
                }
                startBlobFetchInWebView(appCtx, webView, url, contentDisposition, mimeType)
            }
            DownloadScheme.UNSUPPORTED -> {
                showToast(appCtx, "Неподдерживаемый адрес загрузки")
            }
        }
    }

    private fun enqueueHttpDownload(
        context: Context,
        url: String,
        userAgent: String,
        contentDisposition: String?,
        mimeType: String?,
        isPrivate: Boolean,
    ) {
        runCatching {
            val fileName = resolveDownloadFileName(url, contentDisposition, mimeType)
            val request = DownloadManager.Request(Uri.parse(url)).apply {
                setTitle(fileName)
                setDescription("Загрузка файла в LittleChrome")
                mimeType?.takeIf { it.isNotBlank() }?.let { setMimeType(it) }
                if (!isPrivate && MemoryMonitor.hasLoadedWebView) {
                    val cookies = runCatching { CookieManager.getInstance().getCookie(url) }.getOrNull()
                    if (!cookies.isNullOrBlank()) {
                        addRequestHeader("Cookie", cookies)
                    }
                }
                if (userAgent.isNotBlank()) {
                    addRequestHeader("User-Agent", userAgent)
                }
                setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
                setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, fileName)
            }
            val dm = context.getSystemService(Context.DOWNLOAD_SERVICE) as DownloadManager
            dm.enqueue(request)
            showToast(context, "Загрузка: $fileName")
        }.onFailure {
            showToast(context, "Не удалось начать загрузку")
        }
    }

    private fun handleDataUrlDownload(
        context: Context,
        webView: WebView?,
        url: String,
        contentDisposition: String?,
        mimeType: String?,
    ) {
        val dispatchSave: (String?) -> Unit = { suggestedName ->
            ioExecutor.execute {
                val parsed = parseDataUrl(url)
                if (parsed == null) {
                    showToast(context, "Не удалось обработать данные файла")
                    return@execute
                }
                val effectiveMime = resolveEffectiveMime(
                    declaredMime = parsed.mimeType.takeIf { it != "application/octet-stream" } ?: mimeType,
                    sampleBytes = parsed.bytes,
                )
                val fileName = resolveDownloadFileName(
                    url = url,
                    contentDisposition = contentDisposition,
                    mimeType = effectiveMime,
                    suggestedName = suggestedName,
                )
                val savedName = saveBytesToDownloads(context, fileName, effectiveMime, parsed.bytes)
                if (savedName != null) {
                    showToast(context, "Сохранено в Загрузки: $savedName")
                } else {
                    showToast(context, "Не удалось сохранить файл")
                }
            }
        }

        if (webView != null && contentDisposition.isNullOrBlank()) {
            val prefixQuoted = JSONObject.quote(url.take(128))
            val len = url.length
            val probeJs = """
                (function(){
                  try {
                    var h = window.__lcLastDlHint;
                    if (h && h.name && (Date.now() - h.ts) < 15000 && h.len === $len && h.prefix === $prefixQuoted) {
                      return h.name;
                    }
                  } catch (e) {}
                  return '';
                })();
            """.trimIndent()
            mainHandler.post {
                val invoked = runCatching {
                    webView.evaluateJavascript(probeJs) { raw ->
                        val name = decodeJsStringResult(raw)
                        dispatchSave(name)
                    }
                }.isSuccess
                if (!invoked) {
                    dispatchSave(null)
                }
            }
        } else {
            dispatchSave(null)
        }
    }

    private fun startBlobFetchInWebView(
        context: Context,
        webView: WebView,
        blobUrl: String,
        contentDisposition: String?,
        mimeType: String?,
    ) {
        val reqId = UUID.randomUUID().toString()
        val quotedUrl = JSONObject.quote(blobUrl)
        val quotedCd = JSONObject.quote(contentDisposition.orEmpty())
        val quotedMime = JSONObject.quote(mimeType.orEmpty())
        val quotedReqId = JSONObject.quote(reqId)
        val js = """
            (function(){
              var reqId = $quotedReqId;
              var blobUrl = $quotedUrl;
              var cd = $quotedCd;
              var fallbackMime = $quotedMime;
              var bridge = window.$JS_BRIDGE_NAME;
              if (!bridge) return;
              var hintName = '';
              try {
                var h = window.__lcLastDlHint;
                if (h && h.name && (Date.now() - h.ts) < 20000 && h.prefix === blobUrl.slice(0, 128)) {
                  hintName = h.name;
                }
              } catch (e) {}
              function arrayBufferToChunks(buf, mime) {
                var bytes = new Uint8Array(buf);
                if (bytes.length > $MAX_CLIENT_DOWNLOAD_BYTES) {
                  bridge.onBlobError(reqId, 'Файл слишком большой');
                  return;
                }
                bridge.beginBlob(reqId, blobUrl, cd, mime || fallbackMime || '', hintName);
                var step = $STREAM_CHUNK_BYTES;
                for (var offset = 0; offset < bytes.length; offset += step) {
                  var end = Math.min(offset + step, bytes.length);
                  var parts = [];
                  for (var i = offset; i < end; i += 8192) {
                    var sub = bytes.subarray(i, Math.min(i + 8192, end));
                    parts.push(String.fromCharCode.apply(null, sub));
                  }
                  bridge.appendBlobChunk(reqId, btoa(parts.join('')));
                }
                bridge.finishBlob(reqId);
              }
              function fetchViaXhr() {
                try {
                  var xhr = new XMLHttpRequest();
                  xhr.open('GET', blobUrl, true);
                  xhr.responseType = 'blob';
                  xhr.onload = function() {
                    if (xhr.status === 200 || xhr.status === 0) {
                      var b = xhr.response;
                      if (!b) { bridge.onBlobError(reqId, 'Пустой ответ'); return; }
                      b.arrayBuffer().then(function(buf) {
                        arrayBufferToChunks(buf, b.type || fallbackMime);
                      }).catch(function(err) {
                        bridge.onBlobError(reqId, String(err));
                      });
                    } else {
                      bridge.onBlobError(reqId, 'HTTP ' + xhr.status);
                    }
                  };
                  xhr.onerror = function() {
                    bridge.onBlobError(reqId, 'Ошибка чтения blob');
                  };
                  xhr.send();
                } catch (e) {
                  bridge.onBlobError(reqId, String(e));
                }
              }
              try {
                fetch(blobUrl).then(function(resp) {
                  return resp.blob();
                }).then(function(b) {
                  return b.arrayBuffer().then(function(buf) {
                    arrayBufferToChunks(buf, b.type || fallbackMime);
                  });
                }).catch(function() {
                  fetchViaXhr();
                });
              } catch (e) {
                fetchViaXhr();
              }
            })();
        """.trimIndent()

        mainHandler.post {
            runCatching {
                webView.evaluateJavascript(js, null)
            }.onFailure {
                showToast(context, "Не удалось начать загрузку")
            }
        }
    }

    internal fun decodeJsStringResult(raw: String?): String? {
        if (raw.isNullOrBlank() || raw == "null") return null
        val parsed = runCatching { JSONObject("{\"v\":$raw}").optString("v", "") }.getOrNull()
        return parsed?.trim()?.takeIf { it.isNotEmpty() }
    }

    internal fun saveBytesToDownloads(
        context: Context,
        fileName: String,
        mimeType: String,
        bytes: ByteArray,
    ): String? {
        val tempFile = createTempDownloadFile(context) ?: return null
        return try {
            FileOutputStream(tempFile).use { it.write(bytes) }
            moveTempFileToDownloads(context, tempFile, fileName, mimeType)
        } catch (_: Throwable) {
            null
        } finally {
            runCatching { tempFile.delete() }
        }
    }

    internal fun moveTempFileToDownloads(
        context: Context,
        sourceFile: File,
        fileName: String,
        mimeType: String,
    ): String? {
        val safeName = sanitizeFileName(fileName)
        val effectiveMime = mimeType.ifBlank { "application/octet-stream" }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val resolver = context.contentResolver
            val values = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, safeName)
                put(MediaStore.Downloads.MIME_TYPE, effectiveMime)
                put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
                put(MediaStore.Downloads.IS_PENDING, 1)
            }
            val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                ?: return null
            return try {
                resolver.openOutputStream(uri)?.use { out ->
                    FileInputStream(sourceFile).use { input ->
                        input.copyTo(out, bufferSize = 64 * 1024)
                    }
                } ?: throw IOException("Unable to open MediaStore output stream")
                val done = ContentValues().apply {
                    put(MediaStore.Downloads.IS_PENDING, 0)
                }
                resolver.update(uri, done, null, null)
                safeName
            } catch (_: Throwable) {
                runCatching { resolver.delete(uri, null, null) }
                null
            }
        }

        // Android 8.0–9.0 fallback
        val targetDir = runCatching {
            @Suppress("DEPRECATION")
            val pub = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
            if (pub != null && (pub.exists() || pub.mkdirs()) && pub.canWrite()) pub else null
        }.getOrNull() ?: context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS)
            ?: return null

        if (!targetDir.exists()) targetDir.mkdirs()
        val target = resolveUniqueFile(targetDir, safeName)
        return try {
            FileInputStream(sourceFile).use { input ->
                FileOutputStream(target).use { out ->
                    input.copyTo(out, bufferSize = 64 * 1024)
                }
            }
            runCatching {
                MediaScannerConnection.scanFile(
                    context,
                    arrayOf(target.absolutePath),
                    arrayOf(effectiveMime),
                    null,
                )
            }
            target.name
        } catch (_: Throwable) {
            runCatching { target.delete() }
            null
        }
    }

    private fun resolveUniqueFile(dir: File, fileName: String): File {
        var candidate = File(dir, fileName)
        if (!candidate.exists()) return candidate
        val dot = fileName.lastIndexOf('.')
        val stem = if (dot > 0) fileName.substring(0, dot) else fileName
        val ext = if (dot > 0) fileName.substring(dot) else ""
        for (idx in 1..999) {
            candidate = File(dir, "$stem ($idx)$ext")
            if (!candidate.exists()) return candidate
        }
        return File(dir, "${stem}_${System.currentTimeMillis()}$ext")
    }

    internal fun createTempDownloadFile(context: Context): File? {
        return runCatching {
            val dir = File(context.cacheDir, "downloads")
            if (!dir.exists()) dir.mkdirs()
            File.createTempFile("lc_dl_", ".tmp", dir)
        }.getOrNull()
    }

    private fun showToast(context: Context, message: String) {
        mainHandler.post {
            runCatching {
                Toast.makeText(context, message, Toast.LENGTH_SHORT).show()
            }
        }
    }

    /**
     * Thread-safe `@JavascriptInterface` bridge for streaming `blob:` downloads from WebView to disk.
     * Never calls any `WebView` API from the `JavaBridge` thread.
     */
    class DownloadJsBridge(
        context: Context,
    ) {
        private val appContext = context.applicationContext

        private class BlobSession(
            val url: String,
            val contentDisposition: String?,
            val declaredMime: String?,
            val suggestedName: String?,
            val tempFile: File,
            val out: BufferedOutputStream,
            val createdAtMs: Long = System.currentTimeMillis(),
            var bytesWritten: Long = 0L,
            val headerSample: ByteArrayOutputStream = ByteArrayOutputStream(16),
        )

        private val sessions = ConcurrentHashMap<String, BlobSession>()

        @JavascriptInterface
        fun beginBlob(
            reqId: String?,
            url: String?,
            contentDisposition: String?,
            mimeType: String?,
            suggestedName: String?,
        ) {
            val id = reqId?.takeIf { it.isNotBlank() && it.length <= 64 } ?: return
            cleanupStaleSessions()
            val tempFile = createTempDownloadFile(appContext) ?: run {
                showToast(appContext, "Не удалось создать временный файл")
                return
            }
            val session = runCatching {
                BlobSession(
                    url = url.orEmpty(),
                    contentDisposition = contentDisposition?.takeIf { it.isNotBlank() },
                    declaredMime = mimeType?.takeIf { it.isNotBlank() },
                    suggestedName = suggestedName?.takeIf { it.isNotBlank() },
                    tempFile = tempFile,
                    out = BufferedOutputStream(FileOutputStream(tempFile), 32 * 1024),
                )
            }.getOrNull() ?: run {
                runCatching { tempFile.delete() }
                return
            }
            sessions.put(id, session)?.let { closeAndDelete(it) }
        }

        @JavascriptInterface
        fun appendBlobChunk(reqId: String?, base64Chunk: String?) {
            val id = reqId ?: return
            val chunk = base64Chunk ?: return
            val session = sessions[id] ?: return
            synchronized(session) {
                if (sessions[id] !== session) return
                val decoded = runCatching { Base64.getDecoder().decode(stripAsciiWhitespace(chunk)) }.getOrNull()
                if (decoded == null) {
                    abortSession(id, "Ошибка декодирования файла")
                    return
                }
                if (session.bytesWritten + decoded.size.toLong() > MAX_CLIENT_DOWNLOAD_BYTES) {
                    abortSession(id, "Файл слишком большой для загрузки")
                    return
                }
                runCatching {
                    session.out.write(decoded)
                    session.bytesWritten += decoded.size.toLong()
                    val remainingSample = 16 - session.headerSample.size()
                    if (remainingSample > 0 && decoded.isNotEmpty()) {
                        session.headerSample.write(decoded, 0, minOf(remainingSample, decoded.size))
                    }
                }.onFailure {
                    abortSession(id, "Ошибка записи файла")
                }
            }
        }

        @JavascriptInterface
        fun finishBlob(reqId: String?) {
            val id = reqId ?: return
            val session = sessions.remove(id) ?: return
            ioExecutor.execute {
                val sampleBytes: ByteArray
                synchronized(session) {
                    runCatching { session.out.flush() }
                    runCatching { session.out.close() }
                    sampleBytes = session.headerSample.toByteArray()
                }
                try {
                    val effectiveMime = resolveEffectiveMime(session.declaredMime, sampleBytes)
                    val fileName = resolveDownloadFileName(
                        url = session.url,
                        contentDisposition = session.contentDisposition,
                        mimeType = effectiveMime,
                        suggestedName = session.suggestedName,
                    )
                    val savedName = moveTempFileToDownloads(
                        context = appContext,
                        sourceFile = session.tempFile,
                        fileName = fileName,
                        mimeType = effectiveMime,
                    )
                    if (savedName != null) {
                        showToast(appContext, "Сохранено в Загрузки: $savedName")
                    } else {
                        showToast(appContext, "Не удалось сохранить файл")
                    }
                } finally {
                    runCatching { session.tempFile.delete() }
                }
            }
        }

        @JavascriptInterface
        fun onBlobError(reqId: String?, message: String?) {
            val id = reqId ?: return
            abortSession(id, "Не удалось загрузить файл")
        }

        private fun abortSession(id: String, toastMessage: String) {
            sessions.remove(id)?.let { closeAndDelete(it) }
            showToast(appContext, toastMessage)
        }

        private fun cleanupStaleSessions() {
            val now = System.currentTimeMillis()
            for ((key, session) in sessions.entries) {
                if (now - session.createdAtMs > SESSION_TTL_MS) {
                    if (sessions.remove(key, session)) {
                        closeAndDelete(session)
                    }
                }
            }
        }

        private fun closeAndDelete(session: BlobSession) {
            synchronized(session) {
                runCatching { session.out.close() }
                runCatching { session.tempFile.delete() }
            }
        }
    }
}
