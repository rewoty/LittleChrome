package com.littlechrome.browser.engine

import android.media.ExifInterface
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExecutorCoroutineDispatcher
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.File
import java.nio.file.Files
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

class LensUploaderTest {

    private class TrackableInputStream(data: ByteArray = ByteArray(0)) : ByteArrayInputStream(data) {
        val closed = AtomicBoolean(false)

        override fun close() {
            closed.set(true)
            super.close()
        }
    }

    private fun newNamedSingleThreadDispatcher(name: String): ExecutorCoroutineDispatcher {
        val executor = Executors.newSingleThreadExecutor { runnable ->
            Thread(runnable, name).apply { isDaemon = true }
        }
        return executor.asCoroutineDispatcher()
    }

    @Test
    fun inJustDecodeBoundsReturningNullSucceedsWhenDimensionsValid() {
        var sampleSizeSeen = -1
        var orientationSeen = -1
        val expectedJpeg = byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0x01, 0x02, 0xFF.toByte(), 0xD9.toByte())

        val hooks = object : LensUploader.ImageDecodeHooks<ByteArray, String> {
            override fun tryImageDecoder(source: ByteArray): ByteArray? = null

            override fun readExifOrientation(source: ByteArray): Int {
                return ExifInterface.ORIENTATION_ROTATE_90
            }

            override fun decodeBounds(source: ByteArray): Pair<String?, LensUploader.DecodedBounds> {
                // Android BitmapFactory with inJustDecodeBounds = true always returns null bitmap.
                return null to LensUploader.DecodedBounds(width = 4000, height = 3000)
            }

            override fun decodeSampled(source: ByteArray, sampleSize: Int): String {
                sampleSizeSeen = sampleSize
                return "decoded-bitmap"
            }

            override fun normalizeAndCompress(bitmap: String, exifOrientation: Int): ByteArray {
                assertEquals("decoded-bitmap", bitmap)
                orientationSeen = exifOrientation
                return expectedJpeg
            }
        }

        val result = LensUploader.prepareFromSourceWithHooks(byteArrayOf(1, 2, 3), hooks)
        assertNotNull(result)
        assertArrayEquals(expectedJpeg, result)
        assertEquals(2, sampleSizeSeen)
        assertEquals(ExifInterface.ORIENTATION_ROTATE_90, orientationSeen)
    }

    @Test
    fun imageDecoderShortCircuitsAndInvalidBoundsAbortCleanly() {
        val directBytes = byteArrayOf(10, 20, 30)
        var boundsCalled = false
        val imageDecoderHooks = object : LensUploader.ImageDecodeHooks<String, String> {
            override fun tryImageDecoder(source: String): ByteArray = directBytes
            override fun readExifOrientation(source: String): Int = ExifInterface.ORIENTATION_NORMAL
            override fun decodeBounds(source: String): Pair<String?, LensUploader.DecodedBounds> {
                boundsCalled = true
                return null to LensUploader.DecodedBounds(100, 100)
            }
            override fun decodeSampled(source: String, sampleSize: Int): String? = null
            override fun normalizeAndCompress(bitmap: String, exifOrientation: Int): ByteArray? = null
        }
        assertArrayEquals(directBytes, LensUploader.prepareFromSourceWithHooks("heic", imageDecoderHooks))
        assertFalse(boundsCalled)

        var decodeSampledCalled = false
        val badBoundsHooks = object : LensUploader.ImageDecodeHooks<String, String> {
            override fun tryImageDecoder(source: String): ByteArray? = null
            override fun readExifOrientation(source: String): Int = ExifInterface.ORIENTATION_NORMAL
            override fun decodeBounds(source: String): Pair<String?, LensUploader.DecodedBounds> {
                return null to LensUploader.DecodedBounds(-1, -1)
            }
            override fun decodeSampled(source: String, sampleSize: Int): String? {
                decodeSampledCalled = true
                return null
            }
            override fun normalizeAndCompress(bitmap: String, exifOrientation: Int): ByteArray? = null
        }
        assertNull(LensUploader.prepareFromSourceWithHooks("corrupt", badBoundsHooks))
        assertFalse(decodeSampledCalled)
    }

    @Test
    fun copyBoundedStreamToFileOpensOnceAndEnforcesSizeCap() {
        val tempDir = Files.createTempDirectory("lens_stream_test").toFile()
        try {
            val payload = ByteArray(2048) { (it % 251).toByte() }
            val openCount = AtomicInteger(0)
            val destFile = File(tempDir, "valid.tmp")

            val copied = LensUploader.copyBoundedStreamToFile(
                openStream = {
                    openCount.incrementAndGet()
                    ByteArrayInputStream(payload)
                },
                destFile = destFile,
                maxBytes = 4096L,
            )
            assertEquals(1, openCount.get())
            assertEquals(payload.size.toLong(), copied)
            assertArrayEquals(payload, destFile.readBytes())

            val oversizedFile = File(tempDir, "oversized.tmp")
            val openCountOver = AtomicInteger(0)
            val overResult = LensUploader.copyBoundedStreamToFile(
                openStream = {
                    openCountOver.incrementAndGet()
                    ByteArrayInputStream(ByteArray(2048))
                },
                destFile = oversizedFile,
                maxBytes = 1024L,
            )
            assertEquals(1, openCountOver.get())
            assertEquals(-1L, overResult)

            val emptyFile = File(tempDir, "empty.tmp")
            assertEquals(
                -1L,
                LensUploader.copyBoundedStreamToFile(
                    openStream = { ByteArrayInputStream(ByteArray(0)) },
                    destFile = emptyFile,
                    maxBytes = 1024L,
                ),
            )
            assertEquals(
                -1L,
                LensUploader.copyBoundedStreamToFile(
                    openStream = { null },
                    destFile = emptyFile,
                    maxBytes = 1024L,
                ),
            )
        } finally {
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun computeInSampleSizeAndExifTargetDimensions() {
        assertEquals(1, LensUploader.computeInSampleSize(1000, 800, 1280))
        assertEquals(2, LensUploader.computeInSampleSize(2560, 1440, 1280))
        assertEquals(2, LensUploader.computeInSampleSize(4000, 3000, 1280))
        assertEquals(4, LensUploader.computeInSampleSize(8000, 6000, 1280))

        assertEquals(
            1280 to 960,
            LensUploader.computeNormalizedTargetDimensions(4000, 3000, ExifInterface.ORIENTATION_NORMAL),
        )
        assertEquals(
            960 to 1280,
            LensUploader.computeNormalizedTargetDimensions(4000, 3000, ExifInterface.ORIENTATION_ROTATE_90),
        )
        assertEquals(
            600 to 800,
            LensUploader.computeNormalizedTargetDimensions(800, 600, ExifInterface.ORIENTATION_TRANSPOSE),
        )
    }

    @Test
    fun cleanupStaleTempFilesDeletesOnlyLensCacheFiles() {
        val cacheDir = Files.createTempDirectory("lens_cache_cleanup").toFile()
        try {
            val lensDir = File(cacheDir, "lens").apply { mkdirs() }
            val otherDir = File(cacheDir, "other").apply { mkdirs() }
            val staleFile = File(lensDir, "capture_123.jpg").apply { writeBytes(byteArrayOf(1, 2, 3)) }
            val unrelatedFile = File(otherDir, "keep.txt").apply { writeText("keep") }

            LensUploader.cleanupStaleTempFiles(cacheDir)

            assertFalse(staleFile.exists())
            assertTrue(unrelatedFile.exists())
        } finally {
            cacheDir.deleteRecursively()
        }
    }

    @Test
    fun uploadWithFetcherSwitchesToMainDispatcherFromBackgroundThread() {
        val fetchDispatcher = newNamedSingleThreadDispatcher("TestMainLooper")
        val bgDispatcher = newNamedSingleThreadDispatcher("TestBgCaller")
        val callbackThread = Executors.newSingleThreadExecutor { r ->
            Thread(r, "TestNetworkCallback").apply { isDaemon = true }
        }
        try {
            val expectedFetchThread = runBlocking(fetchDispatcher) { Thread.currentThread() }
            val jpegPayload = byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0x11, 0x22, 0xFF.toByte(), 0xD9.toByte())
            val observedFetchThread = AtomicReference<Thread?>(null)
            val observedMultipartBytes = AtomicReference<ByteArray?>(null)
            val responseBody = TrackableInputStream()

            val result = runBlocking(bgDispatcher) {
                val callerThread = Thread.currentThread()
                assertFalse(callerThread === expectedFetchThread)
                LensUploader.uploadWithFetcher(
                    jpegBytes = jpegPayload,
                    fetchDispatcher = fetchDispatcher,
                    ioDispatcher = bgDispatcher,
                    fetcher = LensUploader.LensFetcher { endpointUrl, directBody, boundary, _, onComplete ->
                        observedFetchThread.set(Thread.currentThread())
                        val bytes = ByteArray(directBody.remaining())
                        directBody.get(bytes)
                        observedMultipartBytes.set(bytes)
                        assertTrue(endpointUrl.startsWith("https://"))
                        assertTrue(boundary.startsWith("----LittleChromeLens"))

                        callbackThread.execute {
                            onComplete(
                                Result.success(
                                    LensUploader.LensFetchResponse(
                                        statusCode = 302,
                                        uri = endpointUrl,
                                        headers = mapOf("Location" to "https://lens.google.com/search?p=ok123"),
                                        body = responseBody,
                                    )
                                )
                            )
                        }
                    },
                )
            }

            assertTrue(observedFetchThread.get() === expectedFetchThread)
            assertTrue(observedFetchThread.get()!!.name.startsWith("TestMainLooper"))
            assertEquals("https://lens.google.com/search?p=ok123", result.getOrNull())
            assertTrue(responseBody.closed.get())

            val multipartText = observedMultipartBytes.get()!!.toString(Charsets.ISO_8859_1)
            assertTrue(multipartText.contains("name=\"encoded_image\""))
            assertTrue(multipartText.contains("Content-Type: image/jpeg"))
        } finally {
            fetchDispatcher.close()
            bgDispatcher.close()
            callbackThread.shutdownNow()
        }
    }

    @Test
    fun uploadWithFetcherFallsBackAndParsesHtmlRedirects() {
        val fetchDispatcher = newNamedSingleThreadDispatcher("TestMainLooper2")
        try {
            val attempts = AtomicInteger(0)
            val firstBody = TrackableInputStream()
            val secondBody = TrackableInputStream(
                """
                <html><head>
                <meta http-equiv="refresh" content="0; url=https://lens.google.com/search?p=meta456&amp;hl=ru">
                </head></html>
                """.trimIndent().toByteArray(Charsets.UTF_8)
            )

            val result = runBlocking {
                LensUploader.uploadWithFetcher(
                    jpegBytes = byteArrayOf(1, 2, 3, 4),
                    fetchDispatcher = fetchDispatcher,
                    ioDispatcher = Dispatchers.IO,
                    fetcher = LensUploader.LensFetcher { endpointUrl, _, _, _, onComplete ->
                        val idx = attempts.incrementAndGet()
                        if (idx == 1) {
                            onComplete(
                                Result.success(
                                    LensUploader.LensFetchResponse(
                                        statusCode = 500,
                                        uri = endpointUrl,
                                        headers = emptyMap(),
                                        body = firstBody,
                                    )
                                )
                            )
                        } else {
                            onComplete(
                                Result.success(
                                    LensUploader.LensFetchResponse(
                                        statusCode = 200,
                                        uri = endpointUrl,
                                        headers = emptyMap(),
                                        body = secondBody,
                                    )
                                )
                            )
                        }
                    },
                )
            }

            assertEquals(2, attempts.get())
            assertEquals("https://lens.google.com/search?p=meta456&hl=ru", result.getOrNull())
            assertTrue(firstBody.closed.get())
            assertTrue(secondBody.closed.get())

            assertEquals(
                "https://www.google.com/search?tbs=sbi:abc&hl=en",
                LensUploader.extractRedirectFromHtml(
                    "https://www.google.com/searchbyimage/upload",
                    """<script>window.location.href="https://www.google.com/search?tbs=sbi:abc\u0026hl=en";</script>""",
                ),
            )
            assertEquals(
                "https://lens.google.com/search?p=xyz",
                LensUploader.extractRedirectFromHtml(
                    "https://lens.google.com/v3/upload",
                    """<a href="https://lens.google.com/search?p=xyz">Go</a>""",
                ),
            )
        } finally {
            fetchDispatcher.close()
        }
    }

    @Test
    fun uploadWithFetcherRejectsEmptyInputAndEmptyResponses() {
        val fetchDispatcher = newNamedSingleThreadDispatcher("TestMainLooper3")
        try {
            val emptyInputResult = runBlocking {
                LensUploader.uploadWithFetcher(
                    jpegBytes = ByteArray(0),
                    fetchDispatcher = fetchDispatcher,
                    ioDispatcher = Dispatchers.IO,
                    fetcher = LensUploader.LensFetcher { _, _, _, _, _ ->
                        throw AssertionError("Fetcher should not be invoked for empty JPEG bytes")
                    },
                )
            }
            assertTrue(emptyInputResult.isFailure)

            val attempts = AtomicInteger(0)
            val emptyResponseResult = runBlocking {
                LensUploader.uploadWithFetcher(
                    jpegBytes = byteArrayOf(5, 6, 7),
                    fetchDispatcher = fetchDispatcher,
                    ioDispatcher = Dispatchers.IO,
                    fetcher = LensUploader.LensFetcher { _, _, _, _, onComplete ->
                        attempts.incrementAndGet()
                        onComplete(Result.failure(IllegalStateException("Пустой ответ от HTTP-клиента Google Объектива")))
                    },
                )
            }
            assertEquals(4, attempts.get())
            assertTrue(emptyResponseResult.isFailure)
            assertEquals("Пустой ответ от HTTP-клиента Google Объектива", emptyResponseResult.exceptionOrNull()?.message)
        } finally {
            fetchDispatcher.close()
        }
    }

    @Test
    fun uploadWithFetcherRunsDirectlyOnIoDispatcherWithoutMainHandler() {
        val result = runBlocking {
            LensUploader.uploadWithFetcher(
                jpegBytes = byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0x01, 0xFF.toByte(), 0xD9.toByte()),
                fetchDispatcher = Dispatchers.IO,
                ioDispatcher = Dispatchers.IO,
                fetcher = LensUploader.LensFetcher { endpointUrl, _, _, _, onComplete ->
                    onComplete(
                        Result.success(
                            LensUploader.LensFetchResponse(
                                statusCode = 302,
                                uri = endpointUrl,
                                headers = mapOf("Location" to "https://lens.google.com/search?p=io_ok"),
                                body = TrackableInputStream(),
                            )
                        )
                    )
                },
            )
        }
        assertEquals("https://lens.google.com/search?p=io_ok", result.getOrNull())
    }

    @Test
    fun uploadWithFetcherClosesBodyWhenCancelledMidRequest() {
        val fetchDispatcher = newNamedSingleThreadDispatcher("TestMainLooper4")
        try {
            val fetchStarted = CountDownLatch(1)
            val savedCallback = AtomicReference<((Result<LensUploader.LensFetchResponse>) -> Unit)?>(null)
            val lateBody = TrackableInputStream()

            runBlocking {
                val job = launch(Dispatchers.IO) {
                    LensUploader.uploadWithFetcher(
                        jpegBytes = byteArrayOf(9, 8, 7),
                        fetchDispatcher = fetchDispatcher,
                        ioDispatcher = Dispatchers.IO,
                        fetcher = LensUploader.LensFetcher { _, _, _, _, onComplete ->
                            savedCallback.set(onComplete)
                            fetchStarted.countDown()
                        },
                    )
                }

                assertTrue(fetchStarted.await(5, TimeUnit.SECONDS))
                job.cancelAndJoin()
            }

            // Deliver response after coroutine cancellation; body must be closed immediately.
            val cb = savedCallback.get()
            assertNotNull(cb)
            cb!!.invoke(
                Result.success(
                    LensUploader.LensFetchResponse(
                        statusCode = 200,
                        uri = "https://lens.google.com/search?p=late",
                        headers = emptyMap(),
                        body = lateBody,
                    )
                )
            )
            assertTrue(lateBody.closed.get())
        } finally {
            fetchDispatcher.close()
        }
    }
}
