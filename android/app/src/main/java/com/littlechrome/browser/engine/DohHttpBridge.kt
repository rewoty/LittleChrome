package com.littlechrome.browser.engine

import java.io.ByteArrayOutputStream
import java.io.EOFException
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.URI
import java.net.UnknownHostException
import java.nio.charset.StandardCharsets
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import javax.net.ssl.HostnameVerifier
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SNIHostName
import javax.net.ssl.SSLPeerUnverifiedException
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory

/**
 * Pure-Kotlin loopback HTTP CONNECT + plain HTTP -> DNS-over-HTTPS (RFC 8484) proxy bridge.
 *
 * - Resolves target hostnames strictly via HTTPS DoH POST (`application/dns-message`) without
 *   falling back to system DNS (fail-closed on resolution errors).
 * - Connects to known DoH bootstrap IPs (`1.1.1.1`, `8.8.8.8`, `208.67.222.222`) using raw
 *   TCP sockets wrapped in TLS with explicit SNI (`SSLParameters.setServerNames`) and
 *   `HostnameVerifier` verification against the logical DoH hostname.
 * - Bypasses DoH for literal IPv4/IPv6 addresses and `localhost`.
 */
class DohHttpBridge(
    val dohUri: String,
    val bootstrapAddr: String = "",
    private val sslSocketFactoryProvider: () -> SSLSocketFactory = {
        SSLSocketFactory.getDefault() as SSLSocketFactory
    },
    private val hostnameVerifier: HostnameVerifier = HttpsURLConnection.getDefaultHostnameVerifier(),
    private val customServerResolver: (String) -> Array<InetAddress> = { host ->
        InetAddress.getAllByName(host)
    },
    private val clockMs: () -> Long = { System.currentTimeMillis() },
) {
    private val running = AtomicBoolean(false)
    private val boundPort = AtomicInteger(0)
    private val dnsIdSeq = AtomicInteger(1)
    private val lifecycleLock = Any()

    @Volatile
    private var serverSocket: ServerSocket? = null

    @Volatile
    private var acceptThread: Thread? = null

    @Volatile
    private var workerPool: ExecutorService? = null

    private data class CachedDnsEntry(
        val addresses: List<InetAddress>,
        val expiresAtMs: Long,
    )

    private val dnsCache = ConcurrentHashMap<String, CachedDnsEntry>()
    private val dohServerIpCache = ConcurrentHashMap<String, CachedDnsEntry>()

    val port: Int
        get() = boundPort.get()

    val isRunning: Boolean
        get() = running.get() && boundPort.get() > 0

    fun start(): Int = synchronized(lifecycleLock) {
        if (running.get() && boundPort.get() > 0) {
            return boundPort.get()
        }
        val parsed = parseDohEndpoint(dohUri)
        if (parsed == null) {
            running.set(false)
            boundPort.set(0)
            return 0
        }
        return try {
            val ss = ServerSocket(0, 64, InetAddress.getByName("127.0.0.1")).apply {
                reuseAddress = true
            }
            serverSocket = ss
            val actualPort = ss.localPort
            boundPort.set(actualPort)
            running.set(true)
            val pool = Executors.newCachedThreadPool { r ->
                Thread(r, "lc-doh-bridge").apply { isDaemon = true }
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
            }, "lc-doh-accept").apply { isDaemon = true }
            acceptThread = t
            t.start()
            actualPort
        } catch (_: Throwable) {
            stop()
            0
        }
    }

    fun stop() = synchronized(lifecycleLock) {
        running.set(false)
        boundPort.set(0)
        runCatching { serverSocket?.close() }
        serverSocket = null
        runCatching { acceptThread?.interrupt() }
        acceptThread = null
        runCatching { workerPool?.shutdownNow() }
        workerPool = null
        dnsCache.clear()
        dohServerIpCache.clear()
    }

    fun clearCache() {
        dnsCache.clear()
        dohServerIpCache.clear()
    }

    private data class ResolvedDns(
        val addresses: List<InetAddress>,
        val minTtlSec: Int,
    )

    /**
     * Resolves [host] strictly via DoH (or parses directly for literal IPs / localhost).
     * Never falls back to `InetAddress.getAllByName(host)` for non-literal domains.
     */
    @Throws(IOException::class)
    fun resolveHost(host: String): List<InetAddress> = resolveHostRecursive(host, depth = 0).addresses

    @Throws(IOException::class)
    private fun resolveHostRecursive(host: String, depth: Int): ResolvedDns {
        val clean = host.trim().removePrefix("[").removeSuffix("]").trim()
        if (clean.isEmpty()) {
            throw UnknownHostException("Empty host")
        }
        val lower = clean.lowercase(Locale.US)
        if (lower == "localhost" || lower.endsWith(".localhost")) {
            return ResolvedDns(listOf(InetAddress.getLoopbackAddress()), DEFAULT_TTL_SEC)
        }
        DnsMessageCodec.parseLiteralIpAddress(clean)?.let { literal ->
            return ResolvedDns(listOf(literal), DEFAULT_TTL_SEC)
        }

        val now = clockMs()
        dnsCache[lower]?.let { cached ->
            if (now < cached.expiresAtMs && cached.addresses.isNotEmpty()) {
                return ResolvedDns(
                    addresses = cached.addresses,
                    minTtlSec = ((cached.expiresAtMs - now) / 1_000L).toInt().coerceAtLeast(1),
                )
            }
            dnsCache.remove(lower, cached)
        }

        val resolved = LinkedHashMap<String, InetAddress>()
        var minTtlSec = DEFAULT_TTL_SEC

        val aResult = runCatching { queryDohRecord(lower, DnsMessageCodec.QTYPE_A) }.getOrNull()
        if (aResult != null && aResult.addresses.isNotEmpty()) {
            for (addr in aResult.addresses) {
                resolved[addr.hostAddress ?: continue] = addr
            }
            minTtlSec = aResult.minTtlSec
        }

        if (resolved.isEmpty()) {
            val aaaaResult = runCatching { queryDohRecord(lower, DnsMessageCodec.QTYPE_AAAA) }.getOrNull()
            if (aaaaResult != null && aaaaResult.addresses.isNotEmpty()) {
                for (addr in aaaaResult.addresses) {
                    resolved[addr.hostAddress ?: continue] = addr
                }
                minTtlSec = aaaaResult.minTtlSec
            } else if (depth < MAX_CNAME_DEPTH) {
                val cnameTarget = aResult?.cnames?.firstOrNull() ?: aaaaResult?.cnames?.firstOrNull()
                if (!cnameTarget.isNullOrBlank() && !cnameTarget.equals(lower, ignoreCase = true)) {
                    val cnameResolved = runCatching { resolveHostRecursive(cnameTarget, depth + 1) }.getOrNull()
                    if (cnameResolved != null && cnameResolved.addresses.isNotEmpty()) {
                        for (addr in cnameResolved.addresses) {
                            resolved[addr.hostAddress ?: continue] = addr
                        }
                        val cnameRecordTtl = listOfNotNull(
                            aResult?.takeIf { it.cnames.isNotEmpty() }?.minTtlSec,
                            aaaaResult?.takeIf { it.cnames.isNotEmpty() }?.minTtlSec,
                        ).minOrNull() ?: DEFAULT_TTL_SEC
                        minTtlSec = minOf(cnameRecordTtl, cnameResolved.minTtlSec)
                    }
                }
            }
        }

        if (resolved.isEmpty()) {
            throw UnknownHostException("DoH resolution failed (fail-closed) for $clean")
        }

        val list = resolved.values.toList()
        val boundedTtlSec = minTtlSec.coerceIn(MIN_TTL_SEC, MAX_TTL_SEC)
        if (boundedTtlSec > 0) {
            cachePutBounded(
                cache = dnsCache,
                key = lower,
                entry = CachedDnsEntry(
                    addresses = list,
                    expiresAtMs = now + boundedTtlSec * 1_000L,
                ),
            )
        }
        return ResolvedDns(list, boundedTtlSec)
    }

    @Throws(IOException::class)
    private fun queryDohRecord(host: String, qtype: Int): DnsParseResult {
        val endpoint = parseDohEndpoint(dohUri)
            ?: throw IOException("Invalid DoH URI: $dohUri")
        val queryId = (dnsIdSeq.getAndIncrement() and 0x7FFF).coerceAtLeast(1)
        val wireQuery = DnsMessageCodec.encodeQuery(host, qtype, queryId)
        val responseWire = executeDohPost(endpoint, wireQuery)
        val parsed = DnsMessageCodec.parseResponse(responseWire, expectedId = queryId)
        if (parsed.rcode != 0) {
            throw UnknownHostException("DoH RCODE=${parsed.rcode} for $host")
        }
        return parsed
    }

    @Throws(IOException::class)
    internal fun executeDohPost(endpoint: DohEndpoint, wireQuery: ByteArray): ByteArray {
        val candidateIps = resolveDohServerAddresses(endpoint)
        var lastError: Throwable? = null
        for (ip in candidateIps) {
            try {
                return sendDohOverTlsSocket(ip, endpoint, wireQuery)
            } catch (t: Throwable) {
                lastError = t
            }
        }
        throw IOException("DoH request failed for ${endpoint.host}", lastError)
    }

    @Throws(IOException::class)
    private fun sendDohOverTlsSocket(
        serverIp: InetAddress,
        endpoint: DohEndpoint,
        wireQuery: ByteArray,
    ): ByteArray {
        val rawSocket = Socket()
        var sslSocket: SSLSocket? = null
        try {
            rawSocket.connect(InetSocketAddress(serverIp, endpoint.port), DOH_CONNECT_TIMEOUT_MS)
            rawSocket.soTimeout = DOH_READ_TIMEOUT_MS

            val factory = sslSocketFactoryProvider()
            sslSocket = factory.createSocket(rawSocket, endpoint.host, endpoint.port, true) as SSLSocket
            val params = sslSocket.sslParameters
            if (DnsMessageCodec.parseLiteralIpAddress(endpoint.host) == null) {
                params.serverNames = listOf(SNIHostName(endpoint.host))
            }
            sslSocket.sslParameters = params
            sslSocket.startHandshake()

            if (!hostnameVerifier.verify(endpoint.host, sslSocket.session)) {
                throw SSLPeerUnverifiedException("Hostname verification failed for ${endpoint.host}")
            }

            val hostHeader = if (endpoint.port == 443) endpoint.host else "${endpoint.host}:${endpoint.port}"
            val reqHead = buildString {
                append("POST ").append(endpoint.pathAndQuery).append(" HTTP/1.1\r\n")
                append("Host: ").append(hostHeader).append("\r\n")
                append("Content-Type: application/dns-message\r\n")
                append("Accept: application/dns-message\r\n")
                append("Content-Length: ").append(wireQuery.size).append("\r\n")
                append("Connection: close\r\n\r\n")
            }.toByteArray(StandardCharsets.US_ASCII)

            val out = sslSocket.getOutputStream()
            out.write(reqHead)
            out.write(wireQuery)
            out.flush()

            return readHttpResponseBody(sslSocket.getInputStream())
        } finally {
            runCatching { sslSocket?.close() }
            runCatching { rawSocket.close() }
        }
    }

    @Throws(IOException::class)
    private fun resolveDohServerAddresses(endpoint: DohEndpoint): List<InetAddress> {
        val bootstrapList = bootstrapIpsFor(bootstrapAddr)
        if (bootstrapList.isNotEmpty()) {
            val resolved = ArrayList<InetAddress>(bootstrapList.size)
            for (ipStr in bootstrapList) {
                DnsMessageCodec.parseLiteralIpAddress(ipStr)?.let { resolved.add(it) }
            }
            if (resolved.isNotEmpty()) {
                return resolved
            }
        }

        DnsMessageCodec.parseLiteralIpAddress(endpoint.host)?.let { literal ->
            return listOf(literal)
        }

        val now = clockMs()
        val key = endpoint.host.lowercase(Locale.US)
        dohServerIpCache[key]?.let { cached ->
            if (now < cached.expiresAtMs && cached.addresses.isNotEmpty()) {
                return cached.addresses
            }
            dohServerIpCache.remove(key, cached)
        }

        val addrs = customServerResolver(endpoint.host).toList()
        if (addrs.isEmpty()) {
            throw UnknownHostException("Unable to resolve DoH server ${endpoint.host}")
        }
        cachePutBounded(
            cache = dohServerIpCache,
            key = key,
            entry = CachedDnsEntry(addrs, now + CUSTOM_DOH_IP_TTL_MS),
        )
        return addrs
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
            val method = parts[0].uppercase(Locale.US)
            val rawTarget = parts[1]
            val httpVersion = parts[2]

            if (method == "CONNECT") {
                val (targetHost, targetPort) = parseAuthority(rawTarget, 443) ?: run {
                    sendSimpleError(clientOut, 400, "Bad Request")
                    return
                }
                val addrs = resolveHost(targetHost)
                upstream = connectFirstReachable(addrs, targetPort)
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
                val addrs = resolveHost(rewritten.host)
                upstream = connectFirstReachable(addrs, rewritten.port)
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

    @Throws(IOException::class)
    private fun connectFirstReachable(addresses: List<InetAddress>, port: Int): Socket {
        var lastError: Throwable? = null
        for (addr in addresses) {
            val sock = Socket()
            try {
                sock.connect(InetSocketAddress(addr, port), TARGET_CONNECT_TIMEOUT_MS)
                return sock
            } catch (t: Throwable) {
                lastError = t
                runCatching { sock.close() }
            }
        }
        throw IOException("Failed to connect to port $port", lastError)
    }

    internal data class DohEndpoint(
        val host: String,
        val port: Int,
        val pathAndQuery: String,
    )

    internal data class RewrittenPlainRequest(
        val host: String,
        val port: Int,
        val rawHeaders: String,
    )

    companion object {
        private const val MAX_HEADER_BYTES = 32 * 1024
        private const val CLIENT_READ_TIMEOUT_MS = 15_000
        private const val DOH_CONNECT_TIMEOUT_MS = 8_000
        private const val DOH_READ_TIMEOUT_MS = 8_000
        private const val TARGET_CONNECT_TIMEOUT_MS = 15_000
        private const val DEFAULT_TTL_SEC = 120
        private const val MIN_TTL_SEC = 0
        private const val MAX_TTL_SEC = 3_600
        private const val CUSTOM_DOH_IP_TTL_MS = 300_000L
        private const val MAX_CACHE_ENTRIES = 512
        private const val MAX_CNAME_DEPTH = 12

        internal fun parseDohEndpoint(rawUri: String): DohEndpoint? {
            val trimmed = rawUri.trim()
            if (!trimmed.startsWith("https://", ignoreCase = true)) return null
            val uri = runCatching { URI(trimmed) }.getOrNull() ?: return null
            val host = uri.host?.trim()?.takeIf { it.isNotEmpty() } ?: return null
            val port = if (uri.port > 0) uri.port else 443
            if (port !in 1..65535) return null
            val path = uri.rawPath?.takeIf { it.isNotEmpty() } ?: "/dns-query"
            val query = uri.rawQuery?.let { "?$it" }.orEmpty()
            return DohEndpoint(host = host, port = port, pathAndQuery = "$path$query")
        }

        internal fun bootstrapIpsFor(primaryBootstrap: String): List<String> {
            val clean = primaryBootstrap.trim()
            if (clean.isEmpty()) return emptyList()
            return when (clean) {
                "1.1.1.1" -> listOf("1.1.1.1", "1.0.0.1")
                "8.8.8.8" -> listOf("8.8.8.8", "8.8.4.4")
                "208.67.222.222" -> listOf("208.67.222.222", "208.67.220.220")
                else -> listOf(clean)
            }
        }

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

        private fun <T> cachePutBounded(
            cache: ConcurrentHashMap<String, T>,
            key: String,
            entry: T,
        ) {
            if (cache.size >= MAX_CACHE_ENTRIES) {
                cache.clear()
            }
            cache[key] = entry
        }

        @Throws(IOException::class)
        internal fun readHttpResponseBody(input: InputStream): ByteArray {
            val headerBytes = readHttpHeaderBlock(input)
                ?: throw EOFException("Incomplete DoH HTTP response")
            val headerText = String(headerBytes, StandardCharsets.ISO_8859_1)
            val lines = headerText.split("\r\n")
            val statusLine = lines.firstOrNull().orEmpty()
            val statusParts = statusLine.split(Regex("\\s+"))
            val statusCode = statusParts.getOrNull(1)?.toIntOrNull() ?: 0
            if (statusCode !in 200..299) {
                throw IOException("DoH HTTP status $statusCode")
            }

            var contentLength = -1
            var chunked = false
            for (line in lines.drop(1)) {
                val colon = line.indexOf(':')
                if (colon <= 0) continue
                val name = line.substring(0, colon).trim()
                val value = line.substring(colon + 1).trim()
                if (name.equals("Content-Length", ignoreCase = true)) {
                    contentLength = value.toIntOrNull() ?: -1
                } else if (name.equals("Transfer-Encoding", ignoreCase = true) &&
                    value.contains("chunked", ignoreCase = true)
                ) {
                    chunked = true
                }
            }

            if (chunked) {
                return readChunkedBody(input)
            }
            if (contentLength >= 0) {
                if (contentLength > MAX_DNS_WIRE_BYTES) {
                    throw IOException("DoH response too large: $contentLength")
                }
                return readExactBytes(input, contentLength)
            }
            val out = ByteArrayOutputStream()
            val buf = ByteArray(4096)
            while (out.size() < MAX_DNS_WIRE_BYTES) {
                val n = input.read(buf)
                if (n < 0) break
                if (n > 0) out.write(buf, 0, n)
            }
            return out.toByteArray()
        }

        private fun readChunkedBody(input: InputStream): ByteArray {
            val out = ByteArrayOutputStream()
            while (out.size() < MAX_DNS_WIRE_BYTES) {
                val sizeLine = readLineCrLf(input) ?: break
                val hex = sizeLine.substringBefore(';').trim()
                val chunkSize = hex.toIntOrNull(16) ?: throw IOException("Invalid chunk size: $sizeLine")
                if (chunkSize < 0) throw IOException("Negative chunk size: $chunkSize")
                if (chunkSize == 0) break
                if (out.size() + chunkSize > MAX_DNS_WIRE_BYTES) {
                    throw IOException("Chunked DoH response too large")
                }
                out.write(readExactBytes(input, chunkSize))
                readLineCrLf(input) // trailing CRLF
            }
            return out.toByteArray()
        }

        private fun readLineCrLf(input: InputStream): String? {
            val sb = StringBuilder()
            while (sb.length < 1024) {
                val b = input.read()
                if (b < 0) return if (sb.isEmpty()) null else sb.toString()
                if (b == '\r'.code) {
                    val next = input.read()
                    if (next == '\n'.code || next < 0) break
                    sb.append('\r').append(next.toChar())
                } else {
                    sb.append(b.toChar())
                }
            }
            return sb.toString()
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
            }, "lc-doh-relay").apply { isDaemon = true }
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

        private const val MAX_DNS_WIRE_BYTES = 64 * 1024
    }
}

data class DnsParseResult(
    val id: Int,
    val rcode: Int,
    val addresses: List<InetAddress>,
    val cnames: List<String>,
    val minTtlSec: Int,
)

/**
 * RFC 1035 / RFC 8484 wire-format DNS encoder and decoder.
 */
object DnsMessageCodec {
    const val QTYPE_A = 1
    const val QTYPE_CNAME = 5
    const val QTYPE_AAAA = 28
    const val QCLASS_IN = 1

    fun encodeQuery(host: String, qtype: Int = QTYPE_A, id: Int = 1): ByteArray {
        val clean = host.trim().trimEnd('.').lowercase(Locale.US)
        require(clean.isNotEmpty() && clean.length <= 253) { "Invalid DNS host: $host" }
        val labels = clean.split('.')
        val out = ByteArrayOutputStream(32 + clean.length)

        // DNS Header (12 bytes)
        out.write((id ushr 8) and 0xFF)
        out.write(id and 0xFF)
        out.write(0x01) // RD = 1
        out.write(0x00)
        out.write(0x00)
        out.write(0x01) // QDCOUNT = 1
        out.write(0x00)
        out.write(0x00) // ANCOUNT = 0
        out.write(0x00)
        out.write(0x00) // NSCOUNT = 0
        out.write(0x00)
        out.write(0x00) // ARCOUNT = 0

        for (label in labels) {
            val bytes = label.toByteArray(StandardCharsets.US_ASCII)
            require(bytes.isNotEmpty() && bytes.size <= 63) { "Invalid DNS label in $host" }
            out.write(bytes.size)
            out.write(bytes)
        }
        out.write(0x00) // root terminator
        out.write((qtype ushr 8) and 0xFF)
        out.write(qtype and 0xFF)
        out.write((QCLASS_IN ushr 8) and 0xFF)
        out.write(QCLASS_IN and 0xFF)
        return out.toByteArray()
    }

    fun parseResponse(wire: ByteArray, expectedId: Int? = null): DnsParseResult {
        if (wire.size < 12) {
            throw IOException("DNS response too short (${wire.size} bytes)")
        }
        val id = u16(wire, 0)
        if (expectedId != null && id != (expectedId and 0xFFFF)) {
            throw IOException("DNS transaction ID mismatch: expected $expectedId got $id")
        }
        val flags = u16(wire, 2)
        val isResponse = (flags and 0x8000) != 0
        if (!isResponse) {
            throw IOException("DNS packet is not a response")
        }
        val rcode = flags and 0x000F
        val qdCount = u16(wire, 4)
        val anCount = u16(wire, 6)

        var pos = 12
        for (i in 0 until qdCount) {
            val (_, nextPos) = readName(wire, pos)
            pos = nextPos + 4
            if (pos > wire.size) throw IOException("Truncated DNS question section")
        }

        val addresses = ArrayList<InetAddress>()
        val cnames = ArrayList<String>()
        var minTtl = Int.MAX_VALUE

        for (i in 0 until anCount) {
            if (pos >= wire.size) {
                throw IOException("Truncated DNS answer section")
            }
            val (_, afterName) = readName(wire, pos)
            if (afterName + 10 > wire.size) {
                throw IOException("Truncated DNS answer header")
            }
            val rrType = u16(wire, afterName)
            val rrClass = u16(wire, afterName + 2)
            val ttl = ((wire[afterName + 4].toInt() and 0xFF) shl 24) or
                ((wire[afterName + 5].toInt() and 0xFF) shl 16) or
                ((wire[afterName + 6].toInt() and 0xFF) shl 8) or
                (wire[afterName + 7].toInt() and 0xFF)
            val rdLength = u16(wire, afterName + 8)
            val rdataPos = afterName + 10
            if (rdataPos + rdLength > wire.size) {
                throw IOException("Truncated DNS RDATA")
            }

            if (rrClass == QCLASS_IN) {
                when (rrType) {
                    QTYPE_A -> if (rdLength == 4) {
                        val bytes = wire.copyOfRange(rdataPos, rdataPos + 4)
                        addresses.add(InetAddress.getByAddress(bytes))
                        if (ttl >= 0) minTtl = minOf(minTtl, ttl)
                    }
                    QTYPE_AAAA -> if (rdLength == 16) {
                        val bytes = wire.copyOfRange(rdataPos, rdataPos + 16)
                        addresses.add(InetAddress.getByAddress(bytes))
                        if (ttl >= 0) minTtl = minOf(minTtl, ttl)
                    }
                    QTYPE_CNAME -> {
                        val (cname, _) = readName(wire, rdataPos)
                        if (cname.isNotEmpty()) cnames.add(cname)
                        if (ttl >= 0) minTtl = minOf(minTtl, ttl)
                    }
                }
            }
            pos = rdataPos + rdLength
        }

        val resolvedTtl = if (minTtl == Int.MAX_VALUE) 60 else minTtl.coerceAtLeast(0)
        return DnsParseResult(
            id = id,
            rcode = rcode,
            addresses = addresses,
            cnames = cnames,
            minTtlSec = resolvedTtl,
        )
    }

    internal fun readName(wire: ByteArray, startPos: Int): Pair<String, Int> {
        val sb = StringBuilder()
        var pos = startPos
        var endPos = -1
        var pointerHops = 0
        var labelCount = 0
        var terminated = false
        while (pos < wire.size) {
            val len = wire[pos].toInt() and 0xFF
            if (len == 0) {
                if (endPos < 0) endPos = pos + 1
                terminated = true
                break
            }
            if ((len and 0xC0) == 0xC0) {
                if (++pointerHops > 32) throw IOException("DNS compression pointer loop")
                if (pos + 1 >= wire.size) throw IOException("Truncated DNS compression pointer")
                val ptr = ((len and 0x3F) shl 8) or (wire[pos + 1].toInt() and 0xFF)
                if (ptr >= wire.size) throw IOException("Out-of-bounds DNS compression pointer: $ptr")
                if (endPos < 0) endPos = pos + 2
                pos = ptr
                continue
            }
            if ((len and 0xC0) != 0) {
                throw IOException("Unsupported DNS label type: $len")
            }
            if (++labelCount > 128) throw IOException("DNS name exceeded maximum label count")
            pos++
            if (pos + len > wire.size) throw IOException("Truncated DNS label")
            if (sb.isNotEmpty()) sb.append('.')
            sb.append(String(wire, pos, len, StandardCharsets.US_ASCII))
            pos += len
        }
        if (!terminated) throw IOException("Truncated DNS name")
        if (endPos < 0) endPos = pos
        return sb.toString() to endPos
    }

    fun isLiteralIpOrLocalhost(host: String): Boolean {
        val clean = host.trim().removePrefix("[").removeSuffix("]").trim().lowercase(Locale.US)
        if (clean.isEmpty()) return false
        if (clean == "localhost" || clean.endsWith(".localhost")) return true
        return parseLiteralIpAddress(clean) != null
    }

    fun parseLiteralIpAddress(rawHost: String): InetAddress? {
        val clean = rawHost.trim().removePrefix("[").removeSuffix("]").trim()
        if (clean.isEmpty()) return null
        parseIpv4Bytes(clean)?.let { return InetAddress.getByAddress(it) as Inet4Address }
        if (clean.contains(':')) {
            parseIpv6Bytes(clean)?.let { return InetAddress.getByAddress(it) as Inet6Address }
        }
        return null
    }

    private fun parseIpv4Bytes(host: String): ByteArray? {
        val parts = host.split('.')
        if (parts.size != 4) return null
        val out = ByteArray(4)
        for (i in 0 until 4) {
            val p = parts[i]
            if (p.isEmpty() || p.length > 3 || !p.all { it in '0'..'9' }) return null
            val v = p.toIntOrNull() ?: return null
            if (v !in 0..255) return null
            out[i] = v.toByte()
        }
        return out
    }

    private fun parseIpv6Bytes(rawHost: String): ByteArray? {
        val host = rawHost.substringBefore('%')
        if (host.isEmpty()) return null
        val doubleColonIdx = host.indexOf("::")
        if (doubleColonIdx >= 0 && host.indexOf("::", doubleColonIdx + 2) >= 0) return null

        val hasCompressed = doubleColonIdx >= 0
        val leftPart = if (hasCompressed) host.substring(0, doubleColonIdx) else host
        val rightPart = if (hasCompressed) host.substring(doubleColonIdx + 2) else ""

        val leftGroups = if (leftPart.isEmpty()) emptyList() else leftPart.split(':')
        val rightGroups = if (rightPart.isEmpty()) emptyList() else rightPart.split(':')

        val tailList = if (rightGroups.isNotEmpty()) rightGroups else if (!hasCompressed) leftGroups else emptyList()
        val lastToken = tailList.lastOrNull()
        val ipv4Tail = if (lastToken != null && lastToken.contains('.')) parseIpv4Bytes(lastToken) else null
        if (lastToken != null && lastToken.contains('.') && ipv4Tail == null) return null

        val effectiveLeft = if (ipv4Tail != null && !hasCompressed && rightGroups.isEmpty()) {
            leftGroups.dropLast(1)
        } else {
            leftGroups
        }
        val effectiveRight = if (ipv4Tail != null && (hasCompressed || rightGroups.isNotEmpty())) {
            rightGroups.dropLast(1)
        } else {
            rightGroups
        }

        val totalExplicitWords = effectiveLeft.size + effectiveRight.size + (if (ipv4Tail != null) 2 else 0)
        if (!hasCompressed && totalExplicitWords != 8) return null
        if (hasCompressed && totalExplicitWords >= 8) return null

        val zeroWords = if (hasCompressed) 8 - totalExplicitWords else 0
        val bytes = ByteArray(16)
        var offset = 0

        for (group in effectiveLeft) {
            val w = parseHexWord(group) ?: return null
            bytes[offset++] = ((w ushr 8) and 0xFF).toByte()
            bytes[offset++] = (w and 0xFF).toByte()
        }
        for (z in 0 until zeroWords) {
            bytes[offset++] = 0
            bytes[offset++] = 0
        }
        for (group in effectiveRight) {
            val w = parseHexWord(group) ?: return null
            bytes[offset++] = ((w ushr 8) and 0xFF).toByte()
            bytes[offset++] = (w and 0xFF).toByte()
        }
        if (ipv4Tail != null) {
            System.arraycopy(ipv4Tail, 0, bytes, offset, 4)
        }
        return bytes
    }

    private fun parseHexWord(token: String): Int? {
        if (token.isEmpty() || token.length > 4) return null
        for (c in token) {
            val valid = c in '0'..'9' || c in 'a'..'f' || c in 'A'..'F'
            if (!valid) return null
        }
        return token.toIntOrNull(16)
    }

    private fun u16(buf: ByteArray, offset: Int): Int =
        ((buf[offset].toInt() and 0xFF) shl 8) or (buf[offset + 1].toInt() and 0xFF)
}
