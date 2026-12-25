package com.littlechrome.browser.engine

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import android.net.Uri
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import org.mozilla.geckoview.GeckoRuntime
import org.mozilla.geckoview.GeckoWebExecutor
import org.mozilla.geckoview.WebRequest
import org.mozilla.geckoview.WebResponse
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.net.URI
import java.nio.ByteBuffer
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

object LensUploader {

    private const val MAX_DIMENSION_PX = 1280
    private const val JPEG_QUALITY = 85
    private const val LENS_UPLOAD_URL = "https://lens.google.com/v3/upload"
    private const val SEARCH_BY_IMAGE_FALLBACK_URL = "https://www.google.com/searchbyimage/upload"
    private const val MAX_HTML_INSPECT_BYTES = 256 * 1024

    private val META_REFRESH_URL_RE = Regex(
        """<meta[^>]+http-equiv=["']?refresh["']?[^>]+content=["'][^"']*url=([^"'\s>]+)""",
        RegexOption.IGNORE_CASE,
    )
    private val JS_REDIRECT_URL_RE = Regex(
        """(?:window\.location(?:\.href)?|location\.replace)\s*(?:=|\()\s*["'](https://[^"']+)["']""",
        RegexOption.IGNORE_CASE,
    )
    private val LENS_RESULT_URL_RE = Regex(
        """https://(?:lens\.google\.com|www\.google\.com)/search\?[^\s"'<>]+""",
        RegexOption.IGNORE_CASE,
    )

    fun cleanupStaleTempFiles(cacheDir: File) {
        runCatching {
            val lensDir = File(cacheDir, "lens")
            if (!lensDir.isDirectory) return
            lensDir.listFiles()?.forEach { file ->
                if (file.isFile) {
                    file.delete()
                }
            }
        }
    }

    fun prepareJpegBytes(context: Context, uri: Uri): ByteArray? {
        return runCatching {
            val resolver = context.contentResolver
            val orientation = resolver.openInputStream(uri)?.use { stream ->
                readExifOrientation(stream)
            } ?: ExifInterface.ORIENTATION_NORMAL

            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            resolver.openInputStream(uri)?.use { stream ->
                BitmapFactory.decodeStream(stream, null, bounds)
            } ?: return null

            if (bounds.outWidth <= 0 || bounds.outHeight <= 0) {
                // Fallback for providers that cannot report bounds cleanly before full decode
                val raw = resolver.openInputStream(uri)?.use { it.readBytes() } ?: return null
                return downscaleJpegBytes(raw)
            }

            val decodeOpts = BitmapFactory.Options().apply {
                inSampleSize = computeInSampleSize(bounds.outWidth, bounds.outHeight, MAX_DIMENSION_PX)
                inPreferredConfig = Bitmap.Config.ARGB_8888
            }
            val decoded = resolver.openInputStream(uri)?.use { stream ->
                BitmapFactory.decodeStream(stream, null, decodeOpts)
            } ?: return null

            normalizeAndCompressBitmap(decoded, orientation)
        }.getOrNull()
    }

    fun downscaleJpegBytes(rawBytes: ByteArray): ByteArray? {
        if (rawBytes.isEmpty()) return null
        return runCatching {
            val orientation = ByteArrayInputStream(rawBytes).use { stream ->
                readExifOrientation(stream)
            }
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeByteArray(rawBytes, 0, rawBytes.size, bounds)
            if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null

            val decodeOpts = BitmapFactory.Options().apply {
                inSampleSize = computeInSampleSize(bounds.outWidth, bounds.outHeight, MAX_DIMENSION_PX)
                inPreferredConfig = Bitmap.Config.ARGB_8888
            }
            val decoded = BitmapFactory.decodeByteArray(rawBytes, 0, rawBytes.size, decodeOpts)
                ?: return null

            normalizeAndCompressBitmap(decoded, orientation)
        }.getOrNull()
    }

    suspend fun uploadToGoogleLens(
        runtime: GeckoRuntime,
        jpegBytes: ByteArray,
    ): Result<String> = withContext(Dispatchers.IO) {
        if (jpegBytes.isEmpty()) {
            return@withContext Result.failure(IllegalArgumentException("Изображение пустое"))
        }

        val executor = GeckoWebExecutor(runtime)
        val attempts = listOf(
            LENS_UPLOAD_URL to GeckoWebExecutor.FETCH_FLAGS_NO_REDIRECTS,
            LENS_UPLOAD_URL to GeckoWebExecutor.FETCH_FLAGS_NONE,
            SEARCH_BY_IMAGE_FALLBACK_URL to GeckoWebExecutor.FETCH_FLAGS_NO_REDIRECTS,
            SEARCH_BY_IMAGE_FALLBACK_URL to GeckoWebExecutor.FETCH_FLAGS_NONE,
        )

        var lastError: Throwable? = null
        for ((endpoint, flags) in attempts) {
            val attemptResult = runCatching {
                executeMultipartUpload(executor, endpoint, jpegBytes, flags)
            }
            val url = attemptResult.getOrNull()
            if (url != null && isAcceptableResultUrl(url)) {
                return@withContext Result.success(url)
            }
            attemptResult.exceptionOrNull()?.let { lastError = it }
        }

        Result.failure(
            lastError ?: IllegalStateException("Не удалось получить ссылку результатов Google Объектива")
        )
    }

    private suspend fun executeMultipartUpload(
        executor: GeckoWebExecutor,
        endpointUrl: String,
        jpegBytes: ByteArray,
        fetchFlags: Int,
    ): String {
        val boundary = "----LittleChromeLens${UUID.randomUUID().toString().replace("-", "")}"
        val partHeader = buildString {
            append("--").append(boundary).append("\r\n")
            append("Content-Disposition: form-data; name=\"encoded_image\"; filename=\"image.jpg\"\r\n")
            append("Content-Type: image/jpeg\r\n\r\n")
        }.toByteArray(Charsets.UTF_8)
        val partFooter = "\r\n--$boundary--\r\n".toByteArray(Charsets.UTF_8)

        val directBody = ByteBuffer.allocateDirect(
            partHeader.size + jpegBytes.size + partFooter.size
        ).apply {
            put(partHeader)
            put(jpegBytes)
            put(partFooter)
            flip()
        }

        val request = WebRequest.Builder(endpointUrl)
            .method("POST")
            .header("Content-Type", "multipart/form-data; boundary=$boundary")
            .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
            .body(directBody)
            .build()

        val response = awaitFetch(executor, request, fetchFlags)
        try {
            val status = response.statusCode
            val locationHeader = response.headers.entries
                .firstOrNull { it.key.equals("location", ignoreCase = true) }
                ?.value
                ?.trim()

            if (!locationHeader.isNullOrBlank()) {
                val resolved = resolveHttpsUrl(endpointUrl, locationHeader)
                if (resolved != null && isAcceptableResultUrl(resolved)) {
                    return resolved
                }
            }

            if (status in 200..299) {
                val finalUri = response.uri
                if (isAcceptableResultUrl(finalUri)) {
                    return finalUri
                }
                val bodyHtml = readLimitedUtf8(response.body, MAX_HTML_INSPECT_BYTES)
                val extracted = extractRedirectFromHtml(endpointUrl, bodyHtml)
                if (extracted != null && isAcceptableResultUrl(extracted)) {
                    return extracted
                }
            }

            throw IllegalStateException("Google Lens HTTP $status (${response.uri})")
        } finally {
            runCatching { response.body?.close() }
        }
    }

    private suspend fun awaitFetch(
        executor: GeckoWebExecutor,
        request: WebRequest,
        flags: Int,
    ): WebResponse = suspendCancellableCoroutine { cont ->
        val resumed = AtomicBoolean(false)
        val geckoResult = executor.fetch(request, flags)
        geckoResult.accept(
            { response ->
                if (resumed.compareAndSet(false, true) && cont.isActive) {
                    if (response != null) {
                        cont.resume(response)
                    } else {
                        cont.resumeWithException(IllegalStateException("Пустой ответ от GeckoWebExecutor"))
                    }
                } else {
                    runCatching { response?.body?.close() }
                }
            },
            { error ->
                if (resumed.compareAndSet(false, true) && cont.isActive) {
                    cont.resumeWithException(
                        error ?: IllegalStateException("Ошибка сетевого запроса Google Объектива")
                    )
                }
            },
        )
    }

    private fun extractRedirectFromHtml(baseUrl: String, html: String): String? {
        if (html.isBlank()) return null
        META_REFRESH_URL_RE.find(html)?.groupValues?.getOrNull(1)?.let { candidate ->
            resolveHttpsUrl(baseUrl, candidate.replace("&amp;", "&"))?.let { return it }
        }
        JS_REDIRECT_URL_RE.find(html)?.groupValues?.getOrNull(1)?.let { candidate ->
            resolveHttpsUrl(baseUrl, candidate.replace("\\u0026", "&").replace("&amp;", "&"))
                ?.let { return it }
        }
        LENS_RESULT_URL_RE.find(html)?.value?.let { candidate ->
            resolveHttpsUrl(baseUrl, candidate.replace("&amp;", "&"))?.let { return it }
        }
        return null
    }

    private fun resolveHttpsUrl(baseUrl: String, rawLocation: String): String? {
        val trimmed = rawLocation.trim()
        if (trimmed.isEmpty()) return null
        return runCatching {
            val resolved = URI(baseUrl).resolve(trimmed).toString()
            if (resolved.startsWith("https://", ignoreCase = true)) resolved else null
        }.getOrNull()
    }

    private fun isAcceptableResultUrl(url: String?): Boolean {
        if (url.isNullOrBlank()) return false
        if (!url.startsWith("https://", ignoreCase = true)) return false
        val path = runCatching { URI(url).path ?: "" }.getOrDefault("")
        return path != "/v3/upload" && path != "/searchbyimage/upload"
    }

    private fun readLimitedUtf8(stream: InputStream?, maxBytes: Int): String {
        if (stream == null) return ""
        val out = ByteArrayOutputStream()
        val buf = ByteArray(8192)
        var total = 0
        while (total < maxBytes) {
            val read = stream.read(buf, 0, minOf(buf.size, maxBytes - total))
            if (read <= 0) break
            out.write(buf, 0, read)
            total += read
        }
        return out.toString(Charsets.UTF_8.name())
    }

    private fun readExifOrientation(stream: InputStream): Int {
        return runCatching {
            ExifInterface(stream).getAttributeInt(
                ExifInterface.TAG_ORIENTATION,
                ExifInterface.ORIENTATION_NORMAL,
            )
        }.getOrDefault(ExifInterface.ORIENTATION_NORMAL)
    }

    private fun computeInSampleSize(width: Int, height: Int, maxTargetSide: Int): Int {
        var sample = 1
        val maxSide = maxOf(width, height)
        while ((maxSide / sample) >= maxTargetSide * 2) {
            sample *= 2
        }
        return sample.coerceAtLeast(1)
    }

    private fun normalizeAndCompressBitmap(
        source: Bitmap,
        exifOrientation: Int,
    ): ByteArray? {
        var current: Bitmap = source
        var transformed: Bitmap? = null
        try {
            val matrix = Matrix()
            when (exifOrientation) {
                ExifInterface.ORIENTATION_ROTATE_90 -> matrix.postRotate(90f)
                ExifInterface.ORIENTATION_ROTATE_180 -> matrix.postRotate(180f)
                ExifInterface.ORIENTATION_ROTATE_270 -> matrix.postRotate(270f)
                ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> matrix.postScale(-1f, 1f)
                ExifInterface.ORIENTATION_FLIP_VERTICAL -> matrix.postScale(1f, -1f)
                ExifInterface.ORIENTATION_TRANSPOSE -> {
                    matrix.postRotate(90f)
                    matrix.postScale(-1f, 1f)
                }
                ExifInterface.ORIENTATION_TRANSVERSE -> {
                    matrix.postRotate(270f)
                    matrix.postScale(-1f, 1f)
                }
            }

            val rotatedW: Int
            val rotatedH: Int
            if (exifOrientation == ExifInterface.ORIENTATION_ROTATE_90 ||
                exifOrientation == ExifInterface.ORIENTATION_ROTATE_270 ||
                exifOrientation == ExifInterface.ORIENTATION_TRANSPOSE ||
                exifOrientation == ExifInterface.ORIENTATION_TRANSVERSE
            ) {
                rotatedW = current.height
                rotatedH = current.width
            } else {
                rotatedW = current.width
                rotatedH = current.height
            }

            val maxSide = maxOf(rotatedW, rotatedH)
            if (maxSide > MAX_DIMENSION_PX && maxSide > 0) {
                val scale = MAX_DIMENSION_PX.toFloat() / maxSide.toFloat()
                matrix.postScale(scale, scale)
            }

            if (!matrix.isIdentity) {
                transformed = Bitmap.createBitmap(
                    current,
                    0,
                    0,
                    current.width,
                    current.height,
                    matrix,
                    true,
                )
                if (transformed !== current) {
                    current.recycle()
                    current = transformed
                }
            }

            val out = ByteArrayOutputStream()
            val ok = current.compress(Bitmap.CompressFormat.JPEG, JPEG_QUALITY, out)
            return if (ok) out.toByteArray() else null
        } finally {
            if (!current.isRecycled) {
                current.recycle()
            }
            if (transformed != null && transformed !== current && !transformed.isRecycled) {
                transformed.recycle()
            }
        }
    }
}
