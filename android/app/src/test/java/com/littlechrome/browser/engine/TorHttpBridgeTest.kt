package com.littlechrome.browser.engine

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.nio.charset.StandardCharsets
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference

class TorHttpBridgeTest {

    @Test
    fun parsesAuthoritiesAndRewritesPlainHttpRequests() {
        assertEquals("example.com" to 443, TorHttpBridge.parseAuthority("example.com:443", 443))
        assertEquals("example.com" to 80, TorHttpBridge.parseAuthority("example.com", 80))
        assertEquals("::1" to 8080, TorHttpBridge.parseAuthority("[::1]:8080", 80))

        val rewritten = TorHttpBridge.rewritePlainHttpRequest(
            method = "GET",
            rawTarget = "http://example.org:8080/search?q=tor",
            httpVersion = "HTTP/1.1",
            headerLines = listOf(
                "Proxy-Connection: keep-alive",
                "Proxy-Authorization: Basic abc",
                "User-Agent: LittleChrome",
            ),
        )
        assertNotNull(rewritten)
        rewritten!!
        assertEquals("example.org", rewritten.host)
        assertEquals(8080, rewritten.port)
        assertTrue(rewritten.rawHeaders.startsWith("GET /search?q=tor HTTP/1.1\r\n"))
        assertTrue(rewritten.rawHeaders.contains("Host: example.org:8080\r\n"))
        assertTrue(rewritten.rawHeaders.contains("User-Agent: LittleChrome\r\n"))
        assertFalse(rewritten.rawHeaders.contains("Proxy-Connection"))
        assertFalse(rewritten.rawHeaders.contains("Proxy-Authorization"))
    }

    @Test
    fun httpConnectTunnelsViaSocks5AtypDomainWithVariableReplyLength() {
        val socksServer = ServerSocket(0, 4, InetAddress.getByName("127.0.0.1"))
        val observedHost = AtomicReference<String>()
        val observedPort = AtomicReference<Int>()
        val observedAtyp = AtomicReference<Int>()
        val serverReady = CountDownLatch(1)

        val mockSocksThread = Thread {
            serverReady.countDown()
            socksServer.accept().use { sock ->
                val input = sock.getInputStream()
                val output = sock.getOutputStream()

                // 1. Greeting
                val greet = ByteArray(3)
                readExact(input, greet)
                assertEquals(0x05, greet[0].toInt() and 0xFF)
                output.write(byteArrayOf(0x05, 0x00))
                output.flush()

                // 2. CONNECT request
                val head = ByteArray(4)
                readExact(input, head)
                assertEquals(0x05, head[0].toInt() and 0xFF)
                assertEquals(0x01, head[1].toInt() and 0xFF)
                val atyp = head[3].toInt() and 0xFF
                observedAtyp.set(atyp)
                val hostLen = input.read()
                val hostBytes = ByteArray(hostLen)
                readExact(input, hostBytes)
                val portBytes = ByteArray(2)
                readExact(input, portBytes)
                val port = ((portBytes[0].toInt() and 0xFF) shl 8) or (portBytes[1].toInt() and 0xFF)

                observedHost.set(String(hostBytes, StandardCharsets.UTF_8))
                observedPort.set(port)

                // Reply with ATYP = 0x03 (domain BND.ADDR) to verify variable-length reply parsing
                val bndDomain = "tor.exit".toByteArray(StandardCharsets.US_ASCII)
                val reply = ByteArray(4 + 1 + bndDomain.size + 2)
                reply[0] = 0x05
                reply[1] = 0x00
                reply[2] = 0x00
                reply[3] = 0x03
                reply[4] = bndDomain.size.toByte()
                System.arraycopy(bndDomain, 0, reply, 5, bndDomain.size)
                output.write(reply)
                output.flush()

                // 3. Echo tunneled bytes back until EOF
                val buf = ByteArray(64)
                val n = input.read(buf)
                if (n > 0) {
                    output.write("ECHO:".toByteArray(StandardCharsets.US_ASCII))
                    output.write(buf, 0, n)
                    output.flush()
                }
                sock.shutdownOutput()
            }
        }.apply {
            isDaemon = true
            start()
        }

        assertTrue(serverReady.await(2, TimeUnit.SECONDS))
        val bridge = TorHttpBridge(socksPort = socksServer.localPort)
        val bridgePort = bridge.start()
        assertTrue(bridgePort > 0)

        try {
            Socket("127.0.0.1", bridgePort).use { client ->
                client.soTimeout = 4_000
                val out = client.getOutputStream()
                val input = client.getInputStream()

                out.write(
                    "CONNECT onion.example:443 HTTP/1.1\r\nHost: onion.example:443\r\n\r\n"
                        .toByteArray(StandardCharsets.US_ASCII)
                )
                out.flush()

                val statusLine = readLineCrLf(input)
                assertEquals("HTTP/1.1 200 Connection Established", statusLine)
                val emptyLine = readLineCrLf(input)
                assertEquals("", emptyLine)

                out.write("PING".toByteArray(StandardCharsets.US_ASCII))
                out.flush()
                client.shutdownOutput()

                val responseBytes = input.readBytes()
                assertEquals("ECHO:PING", String(responseBytes, StandardCharsets.US_ASCII))
            }

            assertEquals(0x03, observedAtyp.get())
            assertEquals("onion.example", observedHost.get())
            assertEquals(443, observedPort.get())
        } finally {
            bridge.stop()
            runCatching { socksServer.close() }
            mockSocksThread.join(2_000)
        }
    }

    @Test
    fun plainHttpForwardsRewrittenRequestViaSocks5Ipv6Reply() {
        val socksServer = ServerSocket(0, 4, InetAddress.getByName("127.0.0.1"))
        val receivedUpstream = AtomicReference<String>()

        val mockSocksThread = Thread {
            socksServer.accept().use { sock ->
                val input = sock.getInputStream()
                val output = sock.getOutputStream()

                val greet = ByteArray(3)
                readExact(input, greet)
                output.write(byteArrayOf(0x05, 0x00))
                output.flush()

                val head = ByteArray(4)
                readExact(input, head)
                val hostLen = input.read()
                val hostBytes = ByteArray(hostLen)
                readExact(input, hostBytes)
                val portBytes = ByteArray(2)
                readExact(input, portBytes)

                // Reply with ATYP = 0x04 (IPv6 16 bytes + 2 port bytes)
                val reply = ByteArray(4 + 16 + 2)
                reply[0] = 0x05
                reply[1] = 0x00
                reply[3] = 0x04
                output.write(reply)
                output.flush()

                val reqBytes = ByteArrayOutputStream()
                val buf = ByteArray(1024)
                while (true) {
                    val n = input.read(buf)
                    if (n <= 0) break
                    reqBytes.write(buf, 0, n)
                    if (reqBytes.toString(StandardCharsets.ISO_8859_1).contains("\r\n\r\n")) break
                }
                receivedUpstream.set(reqBytes.toString(StandardCharsets.ISO_8859_1))

                output.write("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK".toByteArray(StandardCharsets.US_ASCII))
                output.flush()
                sock.shutdownOutput()
            }
        }.apply {
            isDaemon = true
            start()
        }

        val bridge = TorHttpBridge(socksPort = socksServer.localPort)
        val bridgePort = bridge.start()
        assertTrue(bridgePort > 0)

        try {
            Socket("127.0.0.1", bridgePort).use { client ->
                client.soTimeout = 4_000
                val out = client.getOutputStream()
                val input = client.getInputStream()

                out.write(
                    "GET http://plain.example/test?a=1 HTTP/1.1\r\nProxy-Connection: keep-alive\r\n\r\n"
                        .toByteArray(StandardCharsets.US_ASCII)
                )
                out.flush()
                client.shutdownOutput()

                val resp = String(input.readBytes(), StandardCharsets.US_ASCII)
                assertTrue(resp.contains("HTTP/1.1 200 OK"))
                assertTrue(resp.endsWith("OK"))
            }

            val up = receivedUpstream.get()
            assertNotNull(up)
            assertTrue(up!!.startsWith("GET /test?a=1 HTTP/1.1\r\n"))
            assertTrue(up.contains("Host: plain.example\r\n"))
            assertFalse(up.contains("Proxy-Connection"))
        } finally {
            bridge.stop()
            runCatching { socksServer.close() }
            mockSocksThread.join(2_000)
        }
    }

    @Test
    fun rejectsEmptyHostColonPortInAuthorityAndConnect() {
        assertEquals(null, TorHttpBridge.parseAuthority(":443", 443))
        assertEquals(null, TorHttpBridge.parseAuthority("example.com:0", 443))
    }

    @Test
    fun halfCloseWaitsForSlowUpstreamResponseBeyondTwoSeconds() {
        val socksServer = ServerSocket(0, 4, InetAddress.getByName("127.0.0.1"))
        val mockSocksThread = Thread {
            socksServer.accept().use { sock ->
                val input = sock.getInputStream()
                val output = sock.getOutputStream()

                val greet = ByteArray(3)
                readExact(input, greet)
                output.write(byteArrayOf(0x05, 0x00))
                output.flush()

                val head = ByteArray(4)
                readExact(input, head)
                val hostLen = input.read()
                val domPort = ByteArray(hostLen + 2)
                readExact(input, domPort)

                output.write(byteArrayOf(0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0x10, 0x20))
                output.flush()

                val reqBytes = input.readBytes()
                Thread.sleep(2_400L)
                output.write("SLOW:".toByteArray(StandardCharsets.US_ASCII))
                output.write(reqBytes)
                output.flush()
                sock.shutdownOutput()
            }
        }.apply {
            isDaemon = true
            start()
        }

        val bridge = TorHttpBridge(socksPort = socksServer.localPort)
        val bridgePort = bridge.start()
        assertTrue(bridgePort > 0)

        try {
            Socket("127.0.0.1", bridgePort).use { client ->
                client.soTimeout = 6_000
                val out = client.getOutputStream()
                val input = client.getInputStream()

                out.write(
                    "CONNECT slow.onion:80 HTTP/1.1\r\nHost: slow.onion:80\r\n\r\n"
                        .toByteArray(StandardCharsets.US_ASCII)
                )
                out.flush()

                assertEquals("HTTP/1.1 200 Connection Established", readLineCrLf(input))
                assertEquals("", readLineCrLf(input))

                out.write("HELLO_TOR".toByteArray(StandardCharsets.US_ASCII))
                out.flush()
                client.shutdownOutput()

                val resp = String(input.readBytes(), StandardCharsets.US_ASCII)
                assertEquals("SLOW:HELLO_TOR", resp)
            }
        } finally {
            bridge.stop()
            runCatching { socksServer.close() }
            mockSocksThread.join(4_000)
        }
    }

    private fun readExact(input: java.io.InputStream, buf: ByteArray) {
        var off = 0
        while (off < buf.size) {
            val n = input.read(buf, off, buf.size - off)
            if (n < 0) throw IllegalStateException("Unexpected EOF")
            off += n
        }
    }

    private fun readLineCrLf(input: java.io.InputStream): String {
        val sb = StringBuilder()
        while (true) {
            val b = input.read()
            if (b < 0) break
            if (b == '\r'.code) {
                val next = input.read()
                if (next == '\n'.code) break
            }
            sb.append(b.toChar())
        }
        return sb.toString()
    }
}
