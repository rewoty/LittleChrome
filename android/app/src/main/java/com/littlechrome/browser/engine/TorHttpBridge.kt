package com.littlechrome.browser.engine

import java.io.ByteArrayOutputStream
import java.io.EOFException
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.URI
import java.nio.charset.StandardCharsets
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/**
 * Compact pure-Kotlin HTTP CONNECT + plain HTTP -> SOCKS5 (`ATYP = 0x03` remote DNS) bridge.
 * Used as a fallback when `liblittlechrome_core.so` (Rust `tor_bridge`) is unavailable
 * (e.g., unit tests or local debug APKs built without Android NDK).
 */
class TorHttpBridge(
    private val socksHost: String = "127.0.0.1",
    private val socksPort: Int,
) {
    private val running = AtomicBoolean(false)
    private val boundPort = AtomicInteger(0)

    @Volatile
    private var serverSocket: ServerSocket? = null

    @Volatile
    private var acceptThread: Thread? = null

    @Volatile
    private var workerPool: ExecutorService? = null

    val port: Int
        get() = boundPort.get()

    fun start(): Int {
        if (!running.compareAndSet(false, true)) {
            return boundPort.get()
        }
        return try {
            val ss = ServerSocket(0, 64, InetAddress.getByName("127.0.0.1")).apply {
                reuseAddress = true
            }
            serverSocket = ss
            val actualPort = ss.localPort
            boundPort.set(actualPort)
            val pool = Executors.newCachedThreadPool { r ->
                Thread(r, "lc-tor-http-bridge").apply { isDaemon = true }
            }
            workerPool = pool
            val t = Thread({
                while (running.get() && !ss.isClosed) {
                    val client = try {
                        ss.accept()
                    } catch (_: Throwable) {
                        break
                    }
                    if (!running.get()) {
                        runCatching { client.close() }
                        break
                    }
                    runCatching {
                        pool.execute { handleClient(client) }
                    }.onFailure {
                        runCatching { client.close() }
                    }
                }
            }, "lc-tor-http-accept").apply { isDaemon = true }
            acceptThread = t
            t.start()
            actualPort
        } catch (_: Throwable) {
            stop()
            0
        }
    }

    fun stop() {
        running.set(false)
        boundPort.set(0)
        runCatching { serverSocket?.close() }
        serverSocket = null
        runCatching { acceptThread?.interrupt() }
        acceptThread = null
        runCatching { workerPool?.shutdownNow() }
        workerPool = null
    }

    private fun handleClient(client: Socket) {
        var upstream: Socket? = null
        try {
            client.soTimeout = CLIENT_READ_TIMEOUT_MS
            val clientIn = client.getInputStream()
            val clientOut = client.getOutputStream()

            val headerBytes = readHttpHeaderBlock(clientIn) ?: return
            val headerText = String(headerBytes, StandardCharsets.ISO_8859_1)
            val lines = headerText.split("\r\n")
            val requestLine = lines.firstOrNull()?.trim().orEmpty()
            if (requestLine.isEmpty()) return

            val parts = requestLine.split(Regex("\\s+"))
            if (parts.size < 3) {
                sendSimpleError(clientOut, 400, "Bad Request")
                return
            }
            val method = parts[0].uppercase()
            val rawTarget = parts[1]
            val httpVersion = parts[2]

            if (method == "CONNECT") {
                val (targetHost, targetPort) = parseAuthority(rawTarget, 443) ?: run {
                    sendSimpleError(clientOut, 400, "Bad Request")
                    return
                }
                upstream = connectViaSocks5(socksHost, socksPort, targetHost, targetPort)
                clientOut.write("HTTP/1.1 200 Connection Established\r\n\r\n".toByteArray(StandardCharsets.US_ASCII))
                clientOut.flush()
                client.soTimeout = 0
                upstream.soTimeout = 0
                relayBidirectional(client, upstream)
            } else {
                val rewritten = rewritePlainHttpRequest(method, rawTarget, httpVersion, lines.drop(1))
                    ?: run {
                        sendSimpleError(clientOut, 400, "Bad Request")
                        return
                    }
                upstream = connectViaSocks5(socksHost, socksPort, rewritten.host, rewritten.port)
                val upOut = upstream.getOutputStream()
                upOut.write(rewritten.rawHeaders.toByteArray(StandardCharsets.ISO_8859_1))
                upOut.flush()
                client.soTimeout = 0
                upstream.soTimeout = 0
                relayBidirectional(client, upstream)
            }
        } catch (_: Throwable) {
            runCatching {
                client.getOutputStream().write(
                    "HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n".toByteArray(StandardCharsets.US_ASCII)
                )
            }
        } finally {
            runCatching { upstream?.close() }
            runCatching { client.close() }
        }
    }

    internal data class RewrittenPlainRequest(
        val host: String,
        val port: Int,
        val rawHeaders: String,
    )

    companion object {
        private const val MAX_HEADER_BYTES = 32 * 1024
        private const val CLIENT_READ_TIMEOUT_MS = 15_000
        private const val SOCKS_CONNECT_TIMEOUT_MS = 20_000

        internal fun parseAuthority(authority: String, defaultPort: Int): Pair<String, Int>? {
            val trimmed = authority.trim()
            if (trimmed.isEmpty() || trimmed.any { it.isWhitespace() }) return null
            if (defaultPort !in 1..65535) return null
            if (trimmed.startsWith("[")) {
                val closeIdx = trimmed.indexOf(']')
                if (closeIdx <= 1) return null
                val host = trimmed.substring(1, closeIdx).trim()
                if (host.isEmpty()) return null
                val rest = trimmed.substring(closeIdx + 1)
                val port = if (rest.startsWith(":")) {
                    rest.substring(1).toIntOrNull()?.takeIf { it in 1..65535 } ?: return null
                } else if (rest.isEmpty()) {
                    defaultPort
                } else {
                    return null
                }
                return host to port
            }
            val colonIdx = trimmed.indexOf(':')
            return if (colonIdx >= 0) {
                if (colonIdx == 0 || trimmed.lastIndexOf(':') != colonIdx) return null
                val host = trimmed.substring(0, colonIdx).trim()
                val port = trimmed.substring(colonIdx + 1).toIntOrNull()?.takeIf { it in 1..65535 } ?: return null
                if (host.isEmpty()) null else host to port
            } else {
                trimmed to defaultPort
            }
        }

        internal fun rewritePlainHttpRequest(
            method: String,
            rawTarget: String,
            httpVersion: String,
            headerLines: List<String>,
        ): RewrittenPlainRequest? {
            var targetHost = ""
            var targetPort = 80
            var pathAndQuery = rawTarget

            if (rawTarget.startsWith("http://", ignoreCase = true) ||
                rawTarget.startsWith("https://", ignoreCase = true)
            ) {
                val uri = runCatching { URI(rawTarget) }.getOrNull() ?: return null
                targetHost = uri.host?.trim().orEmpty()
                if (targetHost.isEmpty()) return null
                targetPort = if (uri.port > 0) uri.port else 80
                val rawPath = uri.rawPath?.takeIf { it.isNotEmpty() } ?: "/"
                val rawQuery = uri.rawQuery?.let { "?$it" }.orEmpty()
                pathAndQuery = "$rawPath$rawQuery"
            } else {
                var hostHeader: String? = null
                for (line in headerLines) {
                    val colon = line.indexOf(':')
                    if (colon > 0 && line.substring(0, colon).trim().equals("Host", ignoreCase = true)) {
                        hostHeader = line.substring(colon + 1).trim()
                        break
                    }
                }
                val parsed = hostHeader?.let { parseAuthority(it, 80) } ?: return null
                targetHost = parsed.first
                targetPort = parsed.second
                if (!pathAndQuery.startsWith("/")) {
                    pathAndQuery = "/$pathAndQuery"
                }
            }

            val sb = StringBuilder()
            sb.append(method).append(' ').append(pathAndQuery).append(' ').append(httpVersion).append("\r\n")
            var hasHost = false
            for (line in headerLines) {
                if (line.isEmpty()) continue
                val colon = line.indexOf(':')
                if (colon <= 0) continue
                val name = line.substring(0, colon).trim()
                if (name.equals("Proxy-Connection", ignoreCase = true) ||
                    name.equals("Proxy-Authorization", ignoreCase = true)
                ) {
                    continue
                }
                if (name.equals("Host", ignoreCase = true)) {
                    hasHost = true
                }
                sb.append(line).append("\r\n")
            }
            if (!hasHost) {
                val hostVal = if (targetPort == 80) targetHost else "$targetHost:$targetPort"
                sb.append("Host: ").append(hostVal).append("\r\n")
            }
            sb.append("\r\n")
            return RewrittenPlainRequest(
                host = targetHost,
                port = targetPort,
                rawHeaders = sb.toString(),
            )
        }

        internal fun connectViaSocks5(
            socksHost: String,
            socksPort: Int,
            targetHost: String,
            targetPort: Int,
        ): Socket {
            val sock = Socket()
            try {
                sock.connect(InetSocketAddress(socksHost, socksPort), SOCKS_CONNECT_TIMEOUT_MS)
                sock.soTimeout = SOCKS_CONNECT_TIMEOUT_MS
                val input = sock.getInputStream()
                val output = sock.getOutputStream()

                // 1. Greeting: VER=5, NMETHODS=1, METHOD=0x00 (No Auth)
                output.write(byteArrayOf(0x05, 0x01, 0x00))
                output.flush()
                val greetReply = readExactBytes(input, 2)
                if (greetReply[0] != 0x05.toByte() || greetReply[1] != 0x00.toByte()) {
                    throw IllegalStateException("SOCKS5 greeting rejected: ${greetReply[0]}/${greetReply[1]}")
                }

                // 2. CONNECT request with ATYP = 0x03 (remote DNS domain name resolution inside Tor!)
                val hostBytes = targetHost.toByteArray(StandardCharsets.UTF_8)
                if (hostBytes.isEmpty() || hostBytes.size > 255) {
                    throw IllegalArgumentException("Invalid SOCKS5 target host length: ${hostBytes.size}")
                }
                val req = ByteArray(7 + hostBytes.size)
                req[0] = 0x05 // VER
                req[1] = 0x01 // CMD = CONNECT
                req[2] = 0x00 // RSV
                req[3] = 0x03 // ATYP = DOMAINNAME
                req[4] = hostBytes.size.toByte()
                System.arraycopy(hostBytes, 0, req, 5, hostBytes.size)
                req[5 + hostBytes.size] = ((targetPort ushr 8) and 0xFF).toByte()
                req[6 + hostBytes.size] = (targetPort and 0xFF).toByte()
                output.write(req)
                output.flush()

                // 3. Parse variable-length SOCKS5 reply (VER, REP, RSV, ATYP, BND.ADDR, BND.PORT)
                val head = readExactBytes(input, 4)
                if (head[0] != 0x05.toByte() || head[1] != 0x00.toByte()) {
                    throw IllegalStateException("SOCKS5 CONNECT failed with REP=${head[1].toInt() and 0xFF}")
                }
                val atyp = head[3].toInt() and 0xFF
                when (atyp) {
                    0x01 -> readExactBytes(input, 4 + 2) // IPv4 + port
                    0x03 -> {
                        val lenByte = readExactBytes(input, 1)[0].toInt() and 0xFF
                        readExactBytes(input, lenByte + 2) // domain + port
                    }
                    0x04 -> readExactBytes(input, 16 + 2) // IPv6 + port
                    else -> throw IllegalStateException("Unsupported SOCKS5 BND ATYP=$atyp")
                }
                return sock
            } catch (t: Throwable) {
                runCatching { sock.close() }
                throw t
            }
        }

        private fun readHttpHeaderBlock(input: InputStream): ByteArray? {
            val buf = ByteArrayOutputStream()
            var state = 0
            while (buf.size() < MAX_HEADER_BYTES) {
                val b = input.read()
                if (b < 0) return null
                buf.write(b)
                state = when (state) {
                    0 -> if (b == '\r'.code) 1 else 0
                    1 -> if (b == '\n'.code) 2 else if (b == '\r'.code) 1 else 0
                    2 -> if (b == '\r'.code) 3 else 0
                    3 -> if (b == '\n'.code) return buf.toByteArray() else if (b == '\r'.code) 1 else 0
                    else -> 0
                }
            }
            return null
        }

        private fun readExactBytes(input: InputStream, count: Int): ByteArray {
            val out = ByteArray(count)
            var offset = 0
            while (offset < count) {
                val n = input.read(out, offset, count - offset)
                if (n < 0) throw EOFException("Unexpected EOF reading $count bytes")
                offset += n
            }
            return out
        }

        private fun relayBidirectional(a: Socket, b: Socket) {
            val t = Thread({
                copyUntilEof(b, a)
            }, "lc-tor-relay").apply { isDaemon = true }
            t.start()
            copyUntilEof(a, b)
            try {
                t.join()
            } catch (_: InterruptedException) {
                t.interrupt()
                Thread.currentThread().interrupt()
            }
        }

        private fun copyUntilEof(src: Socket, dst: Socket) {
            try {
                val input = src.getInputStream()
                val output = dst.getOutputStream()
                val buf = ByteArray(16 * 1024)
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    if (n > 0) {
                        output.write(buf, 0, n)
                        output.flush()
                    }
                }
            } catch (_: Throwable) {
            } finally {
                runCatching { dst.shutdownOutput() }
            }
        }

        private fun sendSimpleError(out: OutputStream, code: Int, reason: String) {
            runCatching {
                out.write("HTTP/1.1 $code $reason\r\nConnection: close\r\n\r\n".toByteArray(StandardCharsets.US_ASCII))
                out.flush()
            }
        }
    }
}
