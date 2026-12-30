package com.littlechrome.browser.engine

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Base64

class WebViewDownloadHelperTest {

    @Test
    fun classifyScheme_recognizesHttpDataBlobAndRejectsOthers() {
        assertEquals(DownloadScheme.HTTP_HTTPS, WebViewDownloadHelper.classifyScheme("https://12axes.vercel.app/report.pdf"))
        assertEquals(DownloadScheme.HTTP_HTTPS, WebViewDownloadHelper.classifyScheme("HTTP://example.com/file.zip"))
        assertEquals(DownloadScheme.DATA, WebViewDownloadHelper.classifyScheme("data:image/png;base64,iVBORw0KGgo="))
        assertEquals(DownloadScheme.BLOB, WebViewDownloadHelper.classifyScheme("blob:https://12axes.vercel.app/550e8400-e29b-41d4-a716-446655440000"))
        assertEquals(DownloadScheme.UNSUPPORTED, WebViewDownloadHelper.classifyScheme("javascript:alert(1)"))
        assertEquals(DownloadScheme.UNSUPPORTED, WebViewDownloadHelper.classifyScheme("file:///etc/hosts"))
        assertEquals(DownloadScheme.UNSUPPORTED, WebViewDownloadHelper.classifyScheme("   "))
        assertEquals(DownloadScheme.UNSUPPORTED, WebViewDownloadHelper.classifyScheme(null))
        assertTrue(WebViewDownloadHelper.isHttpOrHttps("https://example.com/a.pdf"))
        assertFalse(WebViewDownloadHelper.isHttpOrHttps("blob:https://12axes.vercel.app/abc"))
        assertFalse(WebViewDownloadHelper.isHttpOrHttps("data:application/pdf;base64,JVBERi0="))
    }

    @Test
    fun parseDataUrl_decodesBase64PngAndSniffsMime() {
        val pngHeader = byteArrayOf(
            0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A,
            0x00, 0x00, 0x00, 0x0D,
        )
        val b64 = Base64.getEncoder().encodeToString(pngHeader)

        val direct = WebViewDownloadHelper.parseDataUrl("data:image/png;base64,$b64")
        assertNotNull(direct)
        assertEquals("image/png", direct!!.mimeType)
        assertArrayEquals(pngHeader, direct.bytes)

        // Missing or generic MIME type must still sniff PNG from magic bytes
        val generic = WebViewDownloadHelper.parseDataUrl("data:application/octet-stream;base64,$b64")
        assertNotNull(generic)
        assertEquals("image/png", generic!!.mimeType)
        assertArrayEquals(pngHeader, generic.bytes)
    }

    @Test
    fun parseDataUrl_decodesPercentEncodedBase64AndPdfMagicBytes() {
        val pdfBytes = "%PDF-1.7\n1 0 obj\n<<>>\nendobj\n".toByteArray(Charsets.UTF_8)
        val b64 = Base64.getEncoder().encodeToString(pdfBytes)
            .replace("+", "%2B")
            .replace("/", "%2F")
            .replace("=", "%3D")

        val parsed = WebViewDownloadHelper.parseDataUrl("data:;base64,$b64")
        assertNotNull(parsed)
        assertEquals("application/pdf", parsed!!.mimeType)
        assertArrayEquals(pdfBytes, parsed.bytes)
    }

    @Test
    fun parseDataUrl_decodesPlainPercentEncodedTextAndUtf8() {
        val parsed = WebViewDownloadHelper.parseDataUrl("data:text/csv;charset=utf-8,axis%2Cscore%0A%D0%94%D0%B5%D0%BC%D0%BE%D0%BA%D1%80%D0%B0%D1%82%D0%B8%D1%8F%2C72")
        assertNotNull(parsed)
        assertEquals("text/csv", parsed!!.mimeType)
        assertEquals("axis,score\nДемократия,72", String(parsed.bytes, Charsets.UTF_8))
    }

    @Test
    fun parseDataUrl_enforcesMaxBytesAndRejectsMalformedInput() {
        val payload = ByteArray(1024) { 0x41 }
        val b64 = Base64.getEncoder().encodeToString(payload)
        assertNull(WebViewDownloadHelper.parseDataUrl("data:application/octet-stream;base64,$b64", maxBytes = 256))
        assertNull(WebViewDownloadHelper.parseDataUrl("data:image/png;base64,!!!not-valid-base64!!!"))
        assertNull(WebViewDownloadHelper.parseDataUrl("data:no-comma-here"))
        assertNull(WebViewDownloadHelper.parseDataUrl("https://example.com/not-data"))
    }

    @Test
    fun resolveDownloadFileName_handlesBlobDataContentDispositionAndSanitization() {
        // Explicit <a download> hint wins and keeps/appends extension
        assertEquals(
            "12axes-result.png",
            WebViewDownloadHelper.resolveDownloadFileName(
                url = "blob:https://12axes.vercel.app/550e8400-e29b-41d4-a716-446655440000",
                contentDisposition = null,
                mimeType = "image/png",
                suggestedName = "12axes-result",
                timestampSuffix = "20261230_102500",
            ),
        )

        // Blob without hint or disposition gets friendly timestamped filename + extension
        assertEquals(
            "littlechrome_document_20261230_102500.pdf",
            WebViewDownloadHelper.resolveDownloadFileName(
                url = "blob:https://12axes.vercel.app/550e8400-e29b-41d4-a716-446655440000",
                contentDisposition = null,
                mimeType = "application/pdf",
                suggestedName = null,
                timestampSuffix = "20261230_102500",
            ),
        )

        // Data URL image without hint gets friendly .png filename
        assertEquals(
            "littlechrome_image_20261230_102500.png",
            WebViewDownloadHelper.resolveDownloadFileName(
                url = "data:image/png;base64,iVBORw0KGgo=",
                contentDisposition = null,
                mimeType = "image/png",
                suggestedName = null,
                timestampSuffix = "20261230_102500",
            ),
        )

        // RFC 5987 UTF-8 Content-Disposition filename*
        assertEquals(
            "отчет_12axes.pdf",
            WebViewDownloadHelper.resolveDownloadFileName(
                url = "https://12axes.vercel.app/export",
                contentDisposition = "attachment; filename=\"fallback.bin\"; filename*=UTF-8''%D0%BE%D1%82%D1%87%D0%B5%D1%82_12axes.pdf",
                mimeType = "application/pdf",
                timestampSuffix = "20261230_102500",
            ),
        )

        // Path traversal / unsafe characters sanitized
        assertEquals(
            "report_2026.png",
            WebViewDownloadHelper.resolveDownloadFileName(
                url = "blob:https://12axes.vercel.app/id",
                contentDisposition = null,
                mimeType = "image/png",
                suggestedName = "../../..//report:2026.png",
                timestampSuffix = "20261230_102500",
            ),
        )
    }

    @Test
    fun blobGuardHook_wrapsRevokeObjectUrlAndAnchorClick() {
        val hook = WebViewDownloadHelper.BLOB_GUARD_HOOK_JS
        assertTrue(hook.contains("revokeObjectURL"))
        assertTrue(hook.contains("HTMLAnchorElement.prototype.click"))
        assertTrue(hook.contains("__lcLastDlHint"))
    }
}
