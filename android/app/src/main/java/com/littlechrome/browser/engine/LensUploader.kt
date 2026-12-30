package com.littlechrome.browser.engine

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.graphics.Matrix
import android.media.ExifInterface
import android.net.Uri
import android.os.Build
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileOutputStream
import java.io.FilterInputStream
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL
import java.nio.ByteBuffer
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

object LensUploader {

    internal const val MAX_DIMENSION_PX = 1280
    internal const val JPEG_QUALITY = 85
    internal const val MAX_INPUT_BYTES = 50L * 1024L * 1024L
    private const val LENS_UPLOAD_URL = "https://lens.google.com/v3/upload"
    private const val SEARCH_BY_IMAGE_FALLBACK_URL = "https://www.google.com/searchbyimage/upload"
    private const val MAX_HTML_INSPECT_BYTES = 256 * 1024
    private const val CONNECT_TIMEOUT_MS = 12_000
    private const val READ_TIMEOUT_MS = 20_000

    internal const val FETCH_FLAGS_NONE = 0
    internal const val FETCH_FLAGS_NO_REDIRECTS = 1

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

    internal data class DecodedBounds(
        val width: Int,
        val height: Int,
    )

    internal interface ImageDecodeHooks<S, B> {
        fun tryImageDecoder(source: S): ByteArray? = null
        fun readExifOrientation(source: S): Int
        fun decodeBounds(source: S): Pair<B?, DecodedBounds>
        fun decodeSampled(source: S, sampleSize: Int): B?
        fun normalizeAndCompress(bitmap: B, exifOrientation: Int): ByteArray?
    }

    internal data class LensFetchResponse(
        val statusCode: Int,
        val uri: String,
        val headers: Map<String, String>,
        val body: InputStream?,
    )

    internal fun interface LensFetcher {
        fun fetch(
            endpointUrl: String,
            directBody: ByteBuffer,
            boundary: String,
            flags: Int,
            onComplete: (Result<LensFetchResponse>) -> Unit,
        )
    }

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
            val lensDir = File(context.cacheDir, "lens").apply { mkdirs() }
            val tempFile = File.createTempFile("lens_pick_", ".tmp", lensDir)
            try {
                val copiedBytes = copyBoundedStreamToFile(
                    openStream = { resolver.openInputStream(uri) },
                    destFile = tempFile,
                    maxBytes = MAX_INPUT_BYTES,
                )
                if (copiedBytes <= 0L) return@runCatching null
                prepareJpegBytes(tempFile)
            } finally {
                runCatching { tempFile.delete() }
            }
        }.getOrNull()
    }

    fun prepareJpegBytes(file: File): ByteArray? {
        if (!file.isFile) return null
        val len = file.length()
        if (len <= 0L || len > MAX_INPUT_BYTES) return null
        return runCatching {
            prepareFromSourceWithHooks(file, FileDecodeHooks)
        }.getOrNull()
    }

    fun downscaleJpegBytes(rawBytes: ByteArray): ByteArray? {
        if (rawBytes.isEmpty() || rawBytes.size.toLong() > MAX_INPUT_BYTES) return null
        return runCatching {
            prepareFromSourceWithHooks(rawBytes, ByteArrayDecodeHooks)
        }.getOrNull()
    }

    internal fun copyBoundedStreamToFile(
        openStream: () -> InputStream?,
        destFile: File,
        maxBytes: Long = MAX_INPUT_BYTES,
    ): Long {
        val stream = openStream() ?: return -1L
        var total = 0L
        return try {
            stream.use { input ->
                FileOutputStream(destFile).use { output ->
                    val buf = ByteArray(16 * 1024)
                    while (true) {
                        val read = input.read(buf)
                        if (read < 0) break
                        if (read == 0) continue
                        total += read
                        if (total > maxBytes) {
                            return -1L
                        }
                        output.write(buf, 0, read)
                    }
                    output.flush()
                }
            }
            if (total > 0L) total else -1L
        } catch (_: Throwable) {
            -1L
        }
    }

    internal fun <S, B> prepareFromSourceWithHooks(
        source: S,
        hooks: ImageDecodeHooks<S, B>,
    ): ByteArray? {
        hooks.tryImageDecoder(source)?.takeIf { it.isNotEmpty() }?.let { return it }

        // Note: BitmapFactory with inJustDecodeBounds = true ALWAYS returns null by Android API contract.
        // Never use `?: return null` on the decode result; inspect bounds.width / bounds.height instead.
        val (_, bounds) = hooks.decodeBounds(source)
        if (bounds.width <= 0 || bounds.height <= 0) {
            return null
        }

        val sampleSize = computeInSampleSize(bounds.width, bounds.height, MAX_DIMENSION_PX)
        val decoded = hooks.decodeSampled(source, sampleSize) ?: return null
        val orientation = hooks.readExifOrientation(source)
        return hooks.normalizeAndCompress(decoded, orientation)?.takeIf { it.isNotEmpty() }
    }

    private object FileDecodeHooks : ImageDecodeHooks<File, Bitmap> {
        override fun tryImageDecoder(source: File): ByteArray? {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return null
            return decodeWithImageDecoderSource { ImageDecoder.createSource(source) }
        }

        override fun readExifOrientation(source: File): Int {
            return runCatching {
                ExifInterface(source.absolutePath).getAttributeInt(
                    ExifInterface.TAG_ORIENTATION,
                    ExifInterface.ORIENTATION_NORMAL,
                )
            }.getOrDefault(ExifInterface.ORIENTATION_NORMAL)
        }

        override fun decodeBounds(source: File): Pair<Bitmap?, DecodedBounds> {
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            val bitmap = BitmapFactory.decodeFile(source.absolutePath, bounds)
            return bitmap to DecodedBounds(bounds.outWidth, bounds.outHeight)
        }

        override fun decodeSampled(source: File, sampleSize: Int): Bitmap? {
            val decodeOpts = BitmapFactory.Options().apply {
                inSampleSize = sampleSize
                inPreferredConfig = Bitmap.Config.ARGB_8888
            }
            return BitmapFactory.decodeFile(source.absolutePath, decodeOpts)
        }

        override fun normalizeAndCompress(bitmap: Bitmap, exifOrientation: Int): ByteArray? {
            return normalizeAndCompressBitmap(bitmap, exifOrientation)
        }
    }

    private object ByteArrayDecodeHooks : ImageDecodeHooks<ByteArray, Bitmap> {
        override fun tryImageDecoder(source: ByteArray): ByteArray? {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return null
            return decodeWithImageDecoderSource { ImageDecoder.createSource(ByteBuffer.wrap(source)) }
        }

        override fun readExifOrientation(source: ByteArray): Int {
            return ByteArrayInputStream(source).use { stream ->
                readExifOrientation(stream)
            }
        }

        override fun decodeBounds(source: ByteArray): Pair<Bitmap?, DecodedBounds> {
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            val bitmap = BitmapFactory.decodeByteArray(source, 0, source.size, bounds)
            return bitmap to DecodedBounds(bounds.outWidth, bounds.outHeight)
        }

        override fun decodeSampled(source: ByteArray, sampleSize: Int): Bitmap? {
            val decodeOpts = BitmapFactory.Options().apply {
                inSampleSize = sampleSize
                inPreferredConfig = Bitmap.Config.ARGB_8888
            }
            return BitmapFactory.decodeByteArray(source, 0, source.size, decodeOpts)
        }

        override fun normalizeAndCompress(bitmap: Bitmap, exifOrientation: Int): ByteArray? {
            return normalizeAndCompressBitmap(bitmap, exifOrientation)
        }
    }

    private fun decodeWithImageDecoderSource(createSource: () -> ImageDecoder.Source): ByteArray? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return null
        return runCatching {
            val source = createSource()
            val bitmap = ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
                decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                val width = info.size.width
                val height = info.size.height
                val maxSide = maxOf(width, height)
                if (maxSide > MAX_DIMENSION_PX && maxSide > 0) {
                    val scale = MAX_DIMENSION_PX.toFloat() / maxSide.toFloat()
                    val targetW = (width * scale).toInt().coerceAtLeast(1)
                    val targetH = (height * scale).toInt().coerceAtLeast(1)
                    decoder.setTargetSize(targetW, targetH)
                }
            }
            try {
                val out = ByteArrayOutputStream()
                val ok = bitmap.compress(Bitmap.CompressFormat.JPEG, JPEG_QUALITY, out)
                if (ok) out.toByteArray().takeIf { it.isNotEmpty() } else null
            } finally {
                if (!bitmap.isRecycled) {
                    bitmap.recycle()
                }
            }
        }.getOrNull()
    }

    suspend fun uploadToGoogleLens(
        jpegBytes: ByteArray,
    ): Result<String> {
        return uploadWithFetcher(
            jpegBytes = jpegBytes,
            fetchDispatcher = Dispatchers.IO,
            ioDispatcher = Dispatchers.IO,
            fetcher = LensFetcher { endpointUrl, directBody, boundary, flags, onComplete ->
                var conn: HttpURLConnection? = null
                try {
                    val followRedirects = (flags and FETCH_FLAGS_NO_REDIRECTS) == 0
                    val payload = ByteArray(directBody.remaining())
                    directBody.get(payload)

                    conn = (URL(endpointUrl).openConnection() as HttpURLConnection).apply {
                        requestMethod = "POST"
                        connectTimeout = CONNECT_TIMEOUT_MS
                        readTimeout = READ_TIMEOUT_MS
                        instanceFollowRedirects = followRedirects
                        doOutput = true
                        setRequestProperty("Content-Type", "multipart/form-data; boundary=$boundary")
                        setRequestProperty(
                            "Accept",
                            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                        )
                        setRequestProperty(
                            "User-Agent",
                            "Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36",
                        )
                        setFixedLengthStreamingMode(payload.size)
                    }
                    conn.outputStream.use { out ->
                        out.write(payload)
                        out.flush()
                    }

                    val code = conn.responseCode
                    val headers = HashMap<String, String>()
                    for ((k, vals) in conn.headerFields) {
                        if (k != null && !vals.isNullOrEmpty()) {
                            headers[k] = vals.first()
                        }
                    }
                    val rawStream = runCatching {
                        if (code in 200..399) conn.inputStream else conn.errorStream
                    }.getOrNull()
                    val activeConn = conn
                    val bodyStream: InputStream = object : FilterInputStream(rawStream ?: ByteArrayInputStream(ByteArray(0))) {
                        override fun close() {
                            try {
                                super.close()
                            } finally {
                                runCatching { activeConn.disconnect() }
                            }
                        }
                    }

                    onComplete(
                        Result.success(
                            LensFetchResponse(
                                statusCode = code,
                                uri = conn.url?.toString() ?: endpointUrl,
                                headers = headers,
                                body = bodyStream,
                            )
                        )
                    )
                } catch (t: Throwable) {
                    runCatching { conn?.disconnect() }
                    onComplete(Result.failure(t))
                }
            },
        )
    }

    internal suspend fun uploadWithFetcher(
        jpegBytes: ByteArray,
        fetchDispatcher: CoroutineDispatcher = Dispatchers.IO,
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
        fetcher: LensFetcher,
    ): Result<String> = withContext(ioDispatcher) {
        if (jpegBytes.isEmpty()) {
            return@withContext Result.failure(IllegalArgumentException("Изображение пустое"))
        }

        val attempts = listOf(
            LENS_UPLOAD_URL to FETCH_FLAGS_NO_REDIRECTS,
            LENS_UPLOAD_URL to FETCH_FLAGS_NONE,
            SEARCH_BY_IMAGE_FALLBACK_URL to FETCH_FLAGS_NO_REDIRECTS,
            SEARCH_BY_IMAGE_FALLBACK_URL to FETCH_FLAGS_NONE,
        )

        var lastError: Throwable? = null
        for ((endpoint, flags) in attempts) {
            val attemptResult = runCatching {
                executeMultipartUpload(
                    endpointUrl = endpoint,
                    jpegBytes = jpegBytes,
                    fetchFlags = flags,
                    fetchDispatcher = fetchDispatcher,
                    fetcher = fetcher,
                )
            }
            val url = attemptResult.getOrNull()
            if (url != null && isAcceptableResultUrl(url)) {
                return@withContext Result.success(url)
            }
            attemptResult.exceptionOrNull()?.let { err ->
                if (err is kotlinx.coroutines.CancellationException) throw err
                lastError = err
            }
        }

        Result.failure(
            lastError ?: IllegalStateException("Не удалось получить ссылку результатов Google Объектива")
        )
    }

    private suspend fun executeMultipartUpload(
        endpointUrl: String,
        jpegBytes: ByteArray,
        fetchFlags: Int,
        fetchDispatcher: CoroutineDispatcher,
        fetcher: LensFetcher,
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

        val response = awaitFetch(
            endpointUrl = endpointUrl,
            directBody = directBody,
            boundary = boundary,
            flags = fetchFlags,
            fetchDispatcher = fetchDispatcher,
            fetcher = fetcher,
        )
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
        endpointUrl: String,
        directBody: ByteBuffer,
        boundary: String,
        flags: Int,
        fetchDispatcher: CoroutineDispatcher,
        fetcher: LensFetcher,
    ): LensFetchResponse = withContext(fetchDispatcher) {
        suspendCancellableCoroutine { cont ->
            val resumed = AtomicBoolean(false)
            val responseRef = AtomicReference<LensFetchResponse?>(null)
            cont.invokeOnCancellation {
                runCatching { responseRef.getAndSet(null)?.body?.close() }
            }

            try {
                fetcher.fetch(
                    endpointUrl = endpointUrl,
                    directBody = directBody,
                    boundary = boundary,
                    flags = flags,
                ) { result ->
                    val response = result.getOrNull()
                    if (resumed.compareAndSet(false, true) && cont.isActive) {
                        if (result.isSuccess && response != null) {
                            responseRef.set(response)
                            cont.resume(response)
                        } else {
                            runCatching { response?.body?.close() }
                            val error = result.exceptionOrNull()
                                ?: IllegalStateException("Пустой ответ от HTTP-клиента Google Объектива")
                            cont.resumeWithException(error)
                        }
                    } else {
                        runCatching { response?.body?.close() }
                    }
                }
            } catch (t: Throwable) {
                if (resumed.compareAndSet(false, true) && cont.isActive) {
                    cont.resumeWithException(t)
                }
            }
        }
    }

    internal fun extractRedirectFromHtml(baseUrl: String, html: String): String? {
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

    internal fun computeInSampleSize(width: Int, height: Int, maxTargetSide: Int): Int {
        var sample = 1
        val maxSide = maxOf(width, height)
        while ((maxSide / sample) >= maxTargetSide * 2) {
            sample *= 2
        }
        return sample.coerceAtLeast(1)
    }

    internal fun computeNormalizedTargetDimensions(
        width: Int,
        height: Int,
        exifOrientation: Int,
        maxDimensionPx: Int = MAX_DIMENSION_PX,
    ): Pair<Int, Int> {
        val rotatedW: Int
        val rotatedH: Int
        if (exifOrientation == ExifInterface.ORIENTATION_ROTATE_90 ||
            exifOrientation == ExifInterface.ORIENTATION_ROTATE_270 ||
            exifOrientation == ExifInterface.ORIENTATION_TRANSPOSE ||
            exifOrientation == ExifInterface.ORIENTATION_TRANSVERSE
        ) {
            rotatedW = height
            rotatedH = width
        } else {
            rotatedW = width
            rotatedH = height
        }
        val maxSide = maxOf(rotatedW, rotatedH)
        return if (maxSide > maxDimensionPx && maxSide > 0) {
            val scale = maxDimensionPx.toFloat() / maxSide.toFloat()
            ((rotatedW * scale).toInt().coerceAtLeast(1)) to ((rotatedH * scale).toInt().coerceAtLeast(1))
        } else {
            rotatedW to rotatedH
        }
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
