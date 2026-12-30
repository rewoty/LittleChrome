package com.littlechrome.browser.engine

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.UnknownHostException
import java.nio.charset.StandardCharsets
import java.security.Principal
import java.security.cert.Certificate
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import javax.net.ssl.HostnameVerifier
import javax.net.ssl.HandshakeCompletedListener
import javax.net.ssl.SNIHostName
import javax.net.ssl.SSLParameters
import javax.net.ssl.SSLSession
import javax.net.ssl.SSLSessionContext
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory
import javax.security.cert.X509Certificate

class DohHttpBridgeTest {

    @Test
    fun dnsCodecEncodesQueriesAndParsesCompressedAAndAaaaResponses() {
        val qA = DnsMessageCodec.encodeQuery("Example.COM.", DnsMessageCodec.QTYPE_A, id = 0x1234)
        assertEquals(0x12, qA[0].toInt() and 0xFF)
        assertEquals(0x34, qA[1].toInt() and 0xFF)
        assertEquals(0x01, qA[2].toInt() and 0xFF) // RD=1
        assertEquals(1, ((qA[4].toInt() and 0xFF) shl 8) or (qA[5].toInt() and 0xFF)) // QDCOUNT=1

        val aWire = buildDnsResponse(
            id = 0x1234,
            qname = "example.com",
            qtype = DnsMessageCodec.QTYPE_A,
            rcode = 0,
            answers = listOf(
                DnsAnswer.A(ttl = 180, ip = byteArrayOf(93.toByte(), 184.toByte(), 216.toByte(), 34)),
            ),
        )
        val parsedA = DnsMessageCodec.parseResponse(aWire, expectedId = 0x1234)
        assertEquals(0, parsedA.rcode)
        assertEquals(180, parsedA.minTtlSec)
        assertEquals(1, parsedA.addresses.size)
        assertTrue(parsedA.addresses[0] is Inet4Address)
        assertEquals("93.184.216.34", parsedA.addresses[0].hostAddress)

        val ipv6Bytes = InetAddress.getByName("2606:2800:220:1:248:1893:25c8:1946").address
        val aaaaWire = buildDnsResponse(
            id = 0x2222,
            qname = "example.com",
            qtype = DnsMessageCodec.QTYPE_AAAA,
            rcode = 0,
            answers = listOf(DnsAnswer.AAAA(ttl = 240, ip = ipv6Bytes)),
        )
        val parsedAaaa = DnsMessageCodec.parseResponse(aaaaWire, expectedId = 0x2222)
        assertEquals(240, parsedAaaa.minTtlSec)
        assertEquals(1, parsedAaaa.addresses.size)
        assertTrue(parsedAaaa.addresses[0] is Inet6Address)
        assertArrayEquals(ipv6Bytes, parsedAaaa.addresses[0].address)
    }

    @Test
    fun literalIpsAndLocalhostBypassDohWithoutNetworkCalls() {
        assertTrue(DnsMessageCodec.isLiteralIpOrLocalhost("127.0.0.1"))
        assertTrue(DnsMessageCodec.isLiteralIpOrLocalhost("192.168.1.50"))
        assertTrue(DnsMessageCodec.isLiteralIpOrLocalhost("[::1]"))
        assertTrue(DnsMessageCodec.isLiteralIpOrLocalhost("2001:db8::1"))
        assertTrue(DnsMessageCodec.isLiteralIpOrLocalhost("localhost"))
        assertTrue(DnsMessageCodec.isLiteralIpOrLocalhost("api.localhost"))
        assertFalse(DnsMessageCodec.isLiteralIpOrLocalhost("example.com"))

        val bridge = DohHttpBridge(
            dohUri = "https://mozilla.cloudflare-dns.com/dns-query",
            bootstrapAddr = "1.1.1.1",
            sslSocketFactoryProvider = {
                throw AssertionError("DoH TLS socket must not be opened for literal IP or localhost")
            },
        )

        assertEquals(listOf(InetAddress.getByName("192.168.1.50")), bridge.resolveHost("192.168.1.50"))
        assertEquals(listOf(InetAddress.getByName("2001:db8::1")), bridge.resolveHost("[2001:db8::1]"))
        assertEquals(listOf(InetAddress.getLoopbackAddress()), bridge.resolveHost("localhost"))
        assertEquals(listOf(InetAddress.getLoopbackAddress()), bridge.resolveHost("sub.localhost"))
    }

    @Test
    fun bootstrapIpUsesTlsSniAndHostnameVerifierAgainstLogicalDohHost() {
        assertEquals(listOf("1.1.1.1", "1.0.0.1"), DohHttpBridge.bootstrapIpsFor("1.1.1.1"))
        assertEquals(listOf("8.8.8.8", "8.8.4.4"), DohHttpBridge.bootstrapIpsFor("8.8.8.8"))
        assertEquals(listOf("208.67.222.222", "208.67.220.220"), DohHttpBridge.bootstrapIpsFor("208.67.222.222"))

        val recordedSni = AtomicReference<String>()
        val verifiedHostname = AtomicReference<String>()
        val mockDoh = startMockDohServer { host, qtype, id ->
            assertEquals("sni-test.example", host)
            if (qtype == DnsMessageCodec.QTYPE_A) {
                buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.A(120, byteArrayOf(10, 20, 30, 40))))
            } else {
                buildDnsResponse(id, host, qtype, 0, emptyList())
            }
        }

        try {
            val bridge = DohHttpBridge(
                dohUri = "https://mozilla.cloudflare-dns.com:${mockDoh.port}/dns-query",
                bootstrapAddr = "127.0.0.1",
                sslSocketFactoryProvider = { RecordingTlsSocketFactory(recordedSni) },
                hostnameVerifier = HostnameVerifier { hostname, _ ->
                    verifiedHostname.set(hostname)
                    hostname == "mozilla.cloudflare-dns.com"
                },
            )

            val addrs = bridge.resolveHost("sni-test.example")
            assertEquals(listOf(InetAddress.getByName("10.20.30.40")), addrs)
            assertEquals("mozilla.cloudflare-dns.com", recordedSni.get())
            assertEquals("mozilla.cloudflare-dns.com", verifiedHostname.get())

            // HostnameVerifier failure must fail closed without falling back to system DNS
            val rejectingBridge = DohHttpBridge(
                dohUri = "https://mozilla.cloudflare-dns.com:${mockDoh.port}/dns-query",
                bootstrapAddr = "127.0.0.1",
                sslSocketFactoryProvider = { RecordingTlsSocketFactory(recordedSni) },
                hostnameVerifier = HostnameVerifier { _, _ -> false },
            )
            try {
                rejectingBridge.resolveHost("sni-test.example")
                fail("Expected UnknownHostException when HostnameVerifier rejects DoH server")
            } catch (_: UnknownHostException) {
            }
        } finally {
            mockDoh.close()
        }
    }

    @Test
    fun customDohServerUsesCustomResolverAndCachesServerIp() {
        val resolverCalls = AtomicInteger(0)
        val recordedSni = AtomicReference<String>()
        val mockDoh = startMockDohServer { host, qtype, id ->
            if (qtype == DnsMessageCodec.QTYPE_A) {
                buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.A(90, byteArrayOf(172.toByte(), 16, 0, 9))))
            } else {
                buildDnsResponse(id, host, qtype, 0, emptyList())
            }
        }

        try {
            val bridge = DohHttpBridge(
                dohUri = "https://custom-doh.example:${mockDoh.port}/dns-query",
                bootstrapAddr = "",
                sslSocketFactoryProvider = { RecordingTlsSocketFactory(recordedSni) },
                hostnameVerifier = HostnameVerifier { hostname, _ -> hostname == "custom-doh.example" },
                customServerResolver = { host ->
                    assertEquals("custom-doh.example", host)
                    resolverCalls.incrementAndGet()
                    arrayOf(InetAddress.getByName("127.0.0.1"))
                },
            )

            assertEquals("172.16.0.9", bridge.resolveHost("one.example").first().hostAddress)
            assertEquals("172.16.0.9", bridge.resolveHost("two.example").first().hostAddress)
            assertEquals("custom-doh.example", recordedSni.get())
            assertEquals(1, resolverCalls.get())
        } finally {
            mockDoh.close()
        }
    }

    @Test
    fun cnameChainAaaaFallbackTtlCacheAndFailClosedBehavior() {
        val nowMs = AtomicLong(10_000L)
        val dohQueryCount = AtomicInteger(0)
        val mockDoh = startMockDohServer { host, qtype, id ->
            dohQueryCount.incrementAndGet()
            when {
                host == "alias.example" && qtype == DnsMessageCodec.QTYPE_A -> {
                    buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.Cname(45, "target.example")))
                }
                host == "alias.example" && qtype == DnsMessageCodec.QTYPE_AAAA -> {
                    buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.Cname(45, "target.example")))
                }
                host == "target.example" && qtype == DnsMessageCodec.QTYPE_A -> {
                    buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.A(45, byteArrayOf(198.toByte(), 51, 100, 7))))
                }
                host == "ipv6only.example" && qtype == DnsMessageCodec.QTYPE_A -> {
                    buildDnsResponse(id, host, qtype, 0, emptyList())
                }
                host == "ipv6only.example" && qtype == DnsMessageCodec.QTYPE_AAAA -> {
                    val v6 = InetAddress.getByName("2001:db8::42").address
                    buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.AAAA(60, v6)))
                }
                else -> {
                    buildDnsResponse(id, host, qtype, 3, emptyList()) // NXDOMAIN
                }
            }
        }

        try {
            val bridge = DohHttpBridge(
                dohUri = "https://dns.google:${mockDoh.port}/dns-query",
                bootstrapAddr = "127.0.0.1",
                sslSocketFactoryProvider = { RecordingTlsSocketFactory(AtomicReference()) },
                hostnameVerifier = HostnameVerifier { _, _ -> true },
                clockMs = { nowMs.get() },
            )

            // CNAME chain resolution + TTL caching
            val aliasAddrs = bridge.resolveHost("alias.example")
            assertEquals("198.51.100.7", aliasAddrs.first().hostAddress)
            val queriesAfterFirst = dohQueryCount.get()

            nowMs.addAndGet(44_000L) // still within 45s TTL
            assertEquals("198.51.100.7", bridge.resolveHost("alias.example").first().hostAddress)
            assertEquals(queriesAfterFirst, dohQueryCount.get())

            nowMs.addAndGet(2_000L) // expired past 45s TTL
            assertEquals("198.51.100.7", bridge.resolveHost("alias.example").first().hostAddress)
            assertTrue(dohQueryCount.get() > queriesAfterFirst)

            // A empty -> AAAA fallback
            val v6Addrs = bridge.resolveHost("ipv6only.example")
            assertEquals(1, v6Addrs.size)
            assertTrue(v6Addrs[0] is Inet6Address)
            assertArrayEquals(InetAddress.getByName("2001:db8::42").address, v6Addrs[0].address)

            // NXDOMAIN must fail closed without leaking to system DNS
            try {
                bridge.resolveHost("does-not-exist.invalid")
                fail("Expected UnknownHostException for NXDOMAIN")
            } catch (_: UnknownHostException) {
            }
        } finally {
            mockDoh.close()
        }
    }

    @Test
    fun connectAndPlainHttpProxyTunnelAndFailClosedWith502() {
        val rewritten = DohHttpBridge.rewritePlainHttpRequest(
            method = "GET",
            rawTarget = "http://app.test.invalid:8080/items?q=1",
            httpVersion = "HTTP/1.1",
            headerLines = listOf(
                "Proxy-Connection: keep-alive",
                "Proxy-Authorization: Basic xyz",
                "User-Agent: LittleChrome",
            ),
        )
        assertNotNull(rewritten)
        assertEquals("app.test.invalid", rewritten!!.host)
        assertEquals(8080, rewritten.port)
        assertTrue(rewritten.rawHeaders.startsWith("GET /items?q=1 HTTP/1.1\r\n"))
        assertTrue(rewritten.rawHeaders.contains("Host: app.test.invalid:8080\r\n"))
        assertFalse(rewritten.rawHeaders.contains("Proxy-Connection"))
        assertFalse(rewritten.rawHeaders.contains("Proxy-Authorization"))

        // Start mock upstream server (handles both raw echo for CONNECT and HTTP GET)
        val upstreamServer = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val upstreamThread = Thread {
            while (!upstreamServer.isClosed) {
                val sock = try {
                    upstreamServer.accept()
                } catch (_: Throwable) {
                    break
                }
                Thread {
                    sock.use { s ->
                        val inp = s.getInputStream()
                        val out = s.getOutputStream()
                        val buf = ByteArray(2048)
                        val n = inp.read(buf)
                        if (n > 0) {
                            val text = String(buf, 0, n, StandardCharsets.US_ASCII)
                            if (text.startsWith("GET /hello")) {
                                assertFalse(text.contains("Proxy-Connection"))
                                out.write(
                                    "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nHELLO"
                                        .toByteArray(StandardCharsets.US_ASCII)
                                )
                            } else {
                                out.write("ECHO:".toByteArray(StandardCharsets.US_ASCII))
                                out.write(buf, 0, n)
                            }
                            out.flush()
                        }
                        runCatching { s.shutdownOutput() }
                    }
                }.apply {
                    isDaemon = true
                    start()
                }
            }
        }.apply {
            isDaemon = true
            start()
        }

        val mockDoh = startMockDohServer { host, qtype, id ->
            if (host == "app.test.invalid" && qtype == DnsMessageCodec.QTYPE_A) {
                buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.A(60, byteArrayOf(127, 0, 0, 1))))
            } else {
                buildDnsResponse(id, host, qtype, 3, emptyList())
            }
        }

        val bridge = DohHttpBridge(
            dohUri = "https://mozilla.cloudflare-dns.com:${mockDoh.port}/dns-query",
            bootstrapAddr = "127.0.0.1",
            sslSocketFactoryProvider = { RecordingTlsSocketFactory(AtomicReference()) },
            hostnameVerifier = HostnameVerifier { _, _ -> true },
        )
        val proxyPort = bridge.start()
        assertTrue(proxyPort > 0)

        try {
            // 1. CONNECT tunnel
            Socket("127.0.0.1", proxyPort).use { client ->
                client.soTimeout = 4_000
                val out = client.getOutputStream()
                val inp = client.getInputStream()
                out.write(
                    "CONNECT app.test.invalid:${upstreamServer.localPort} HTTP/1.1\r\nHost: app.test.invalid:${upstreamServer.localPort}\r\n\r\n"
                        .toByteArray(StandardCharsets.US_ASCII)
                )
                out.flush()
                assertEquals("HTTP/1.1 200 Connection Established", readLineCrLf(inp))
                assertEquals("", readLineCrLf(inp))

                out.write("PING".toByteArray(StandardCharsets.US_ASCII))
                out.flush()
                client.shutdownOutput()
                assertEquals("ECHO:PING", String(inp.readBytes(), StandardCharsets.US_ASCII))
            }

            // 2. Plain HTTP proxy forwarding
            Socket("127.0.0.1", proxyPort).use { client ->
                client.soTimeout = 4_000
                val out = client.getOutputStream()
                val inp = client.getInputStream()
                out.write(
                    "GET http://app.test.invalid:${upstreamServer.localPort}/hello?x=1 HTTP/1.1\r\nProxy-Connection: keep-alive\r\n\r\n"
                        .toByteArray(StandardCharsets.US_ASCII)
                )
                out.flush()
                client.shutdownOutput()
                val resp = String(inp.readBytes(), StandardCharsets.US_ASCII)
                assertTrue(resp.contains("HTTP/1.1 200 OK"))
                assertTrue(resp.endsWith("HELLO"))
            }

            // 3. Fail-closed 502 Bad Gateway when DoH returns NXDOMAIN
            Socket("127.0.0.1", proxyPort).use { client ->
                client.soTimeout = 4_000
                val out = client.getOutputStream()
                val inp = client.getInputStream()
                out.write(
                    "CONNECT nxdomain.invalid:443 HTTP/1.1\r\nHost: nxdomain.invalid:443\r\n\r\n"
                        .toByteArray(StandardCharsets.US_ASCII)
                )
                out.flush()
                val status = readLineCrLf(inp)
                assertTrue("Expected 502 Bad Gateway, got: $status", status.startsWith("HTTP/1.1 502"))
            }
        } finally {
            bridge.stop()
            mockDoh.close()
            runCatching { upstreamServer.close() }
            upstreamThread.join(1_500)
        }
    }

    @Test
    fun ipv6LiteralDohUriSkipsSniHostnameWithoutIllegalArgumentException() {
        val recordedSni = AtomicReference<String>()
        val verifiedHost = AtomicReference<String>()
        val mockDoh = startMockDohServer(bindAddr = InetAddress.getByName("::1")) { host, qtype, id ->
            if (qtype == DnsMessageCodec.QTYPE_A) {
                buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.A(60, byteArrayOf(203.toByte(), 0, 113, 5))))
            } else {
                buildDnsResponse(id, host, qtype, 0, emptyList())
            }
        }

        try {
            val bridge = DohHttpBridge(
                dohUri = "https://[::1]:${mockDoh.port}/dns-query",
                bootstrapAddr = "",
                sslSocketFactoryProvider = { RecordingTlsSocketFactory(recordedSni) },
                hostnameVerifier = HostnameVerifier { host, _ ->
                    verifiedHost.set(host)
                    true
                },
            )
            val addrs = bridge.resolveHost("v6-doh.example")
            assertEquals("203.0.113.5", addrs.first().hostAddress)
            assertEquals(null, recordedSni.get())
            assertEquals("[::1]", verifiedHost.get())
        } finally {
            mockDoh.close()
        }
    }

    @Test
    fun concurrentStartCallsNeverObserveZeroPort() {
        val bridge = DohHttpBridge(
            dohUri = "https://mozilla.cloudflare-dns.com/dns-query",
            bootstrapAddr = "1.1.1.1",
        )
        val threads = 8
        val startGate = CountDownLatch(1)
        val doneGate = CountDownLatch(threads)
        val observedPorts = IntArray(threads)

        try {
            for (i in 0 until threads) {
                Thread {
                    try {
                        startGate.await(2, TimeUnit.SECONDS)
                        observedPorts[i] = bridge.start()
                    } finally {
                        doneGate.countDown()
                    }
                }.start()
            }
            startGate.countDown()
            assertTrue(doneGate.await(5, TimeUnit.SECONDS))
            assertTrue(bridge.isRunning)
            val expected = bridge.port
            assertTrue(expected > 0)
            for (p in observedPorts) {
                assertEquals("Concurrent start() must never observe 0 or mismatch", expected, p)
            }
        } finally {
            bridge.stop()
        }
    }

    @Test
    fun negativeChunkSizeThrowsIoExceptionWithoutNegativeArraySize() {
        val raw = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n-1\r\n"
            .toByteArray(StandardCharsets.US_ASCII)
        try {
            DohHttpBridge.readHttpResponseBody(ByteArrayInputStream(raw))
            fail("Expected IOException for negative chunk size")
        } catch (_: IOException) {
            // Expected fail-closed IOException
        }
    }

    @Test
    fun deep35LabelNameCyclicPointerTruncatedAnswerSixHopCnameAndZeroTtl() {
        // 1. 35-label valid DNS name parses cleanly
        val thirtyFiveLabels = (1..34).joinToString(".") { "l$it" } + ".example"
        val q35 = DnsMessageCodec.encodeQuery(thirtyFiveLabels, DnsMessageCodec.QTYPE_A, id = 0x3535)
        val (parsedName35, _) = DnsMessageCodec.readName(q35, 12)
        assertEquals(thirtyFiveLabels, parsedName35)

        val wire35 = buildDnsResponse(
            id = 0x3535,
            qname = thirtyFiveLabels,
            qtype = DnsMessageCodec.QTYPE_A,
            rcode = 0,
            answers = listOf(DnsAnswer.A(120, byteArrayOf(192.toByte(), 0, 2, 35))),
        )
        val res35 = DnsMessageCodec.parseResponse(wire35, expectedId = 0x3535)
        assertEquals("192.0.2.35", res35.addresses.first().hostAddress)

        // 2. Cyclic 0xC0 pointer loop throws IOException
        val cyclicPacket = ByteArray(16)
        cyclicPacket[12] = 0xC0.toByte()
        cyclicPacket[13] = 0x0C.toByte() // points to itself at offset 12
        try {
            DnsMessageCodec.readName(cyclicPacket, 12)
            fail("Expected IOException for cyclic DNS compression pointer")
        } catch (e: IOException) {
            assertTrue(e.message.orEmpty().contains("loop", ignoreCase = true))
        }

        // 3. Truncated ANCOUNT > 0 throws IOException
        val qOnly = DnsMessageCodec.encodeQuery("trunc.example", DnsMessageCodec.QTYPE_A, id = 0x4444)
        qOnly[2] = 0x81.toByte() // QR=1
        qOnly[3] = 0x80.toByte()
        qOnly[7] = 0x01.toByte() // ANCOUNT = 1, but zero answer bytes follow
        try {
            DnsMessageCodec.parseResponse(qOnly, expectedId = 0x4444)
            fail("Expected IOException for truncated DNS answer section")
        } catch (_: IOException) {
        }

        // 4. 6-hop CNAME chain with min(cnameTtl, leafTtl) and TTL=0 non-caching
        val nowMs = AtomicLong(50_000L)
        val queryCount = AtomicInteger(0)
        val mockDoh = startMockDohServer { host, qtype, id ->
            queryCount.incrementAndGet()
            when {
                host == "hop0.example" && qtype == DnsMessageCodec.QTYPE_A ->
                    buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.Cname(120, "hop1.example")))
                host == "hop1.example" && qtype == DnsMessageCodec.QTYPE_A ->
                    buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.Cname(90, "hop2.example")))
                host == "hop2.example" && qtype == DnsMessageCodec.QTYPE_A ->
                    buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.Cname(10, "hop3.example")))
                host == "hop3.example" && qtype == DnsMessageCodec.QTYPE_A ->
                    buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.Cname(80, "hop4.example")))
                host == "hop4.example" && qtype == DnsMessageCodec.QTYPE_A ->
                    buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.Cname(70, "hop5.example")))
                host == "hop5.example" && qtype == DnsMessageCodec.QTYPE_A ->
                    buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.Cname(60, "leaf.example")))
                host == "leaf.example" && qtype == DnsMessageCodec.QTYPE_A ->
                    buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.A(300, byteArrayOf(198.toByte(), 51, 100, 66))))
                host == "ttl0.example" && qtype == DnsMessageCodec.QTYPE_A ->
                    buildDnsResponse(id, host, qtype, 0, listOf(DnsAnswer.A(0, byteArrayOf(198.toByte(), 51, 100, 99))))
                else -> buildDnsResponse(id, host, qtype, 0, emptyList())
            }
        }

        try {
            val bridge = DohHttpBridge(
                dohUri = "https://dns.google:${mockDoh.port}/dns-query",
                bootstrapAddr = "127.0.0.1",
                sslSocketFactoryProvider = { RecordingTlsSocketFactory(AtomicReference()) },
                hostnameVerifier = HostnameVerifier { _, _ -> true },
                clockMs = { nowMs.get() },
            )

            // 6-hop CNAME resolves to leaf and uses min(10s CNAME TTL, 300s leaf TTL) = 10s
            assertEquals("198.51.100.66", bridge.resolveHost("hop0.example").first().hostAddress)
            val afterChain = queryCount.get()
            nowMs.addAndGet(9_000L)
            assertEquals("198.51.100.66", bridge.resolveHost("hop0.example").first().hostAddress)
            assertEquals(afterChain, queryCount.get())

            nowMs.addAndGet(2_000L) // total +11s > 10s min CNAME TTL
            assertEquals("198.51.100.66", bridge.resolveHost("hop0.example").first().hostAddress)
            assertTrue("Expected cache expiry after min(cnameTtl=10s, leafTtl=300s)", queryCount.get() > afterChain)

            // TTL = 0 must NOT be clamped up to 30s and cached
            val beforeTtl0 = queryCount.get()
            assertEquals("198.51.100.99", bridge.resolveHost("ttl0.example").first().hostAddress)
            val afterFirstTtl0 = queryCount.get()
            assertTrue(afterFirstTtl0 > beforeTtl0)

            nowMs.addAndGet(1_000L) // only 1s elapsed — would hit cache if wrongly clamped to 30s
            assertEquals("198.51.100.99", bridge.resolveHost("ttl0.example").first().hostAddress)
            assertTrue("TTL=0 record must not be cached for 30s", queryCount.get() > afterFirstTtl0)
        } finally {
            mockDoh.close()
        }
    }

    private sealed class DnsAnswer(val ttl: Int) {
        class A(ttl: Int, val ip: ByteArray) : DnsAnswer(ttl)
        class AAAA(ttl: Int, val ip: ByteArray) : DnsAnswer(ttl)
        class Cname(ttl: Int, val target: String) : DnsAnswer(ttl)
    }

    private fun buildDnsResponse(
        id: Int,
        qname: String,
        qtype: Int,
        rcode: Int,
        answers: List<DnsAnswer>,
    ): ByteArray {
        val out = ByteArrayOutputStream()
        // Header
        out.write((id ushr 8) and 0xFF)
        out.write(id and 0xFF)
        out.write(0x81) // QR=1, RD=1
        out.write(0x80 or (rcode and 0x0F)) // RA=1, RCODE
        out.write(0x00); out.write(0x01) // QDCOUNT = 1
        out.write((answers.size ushr 8) and 0xFF); out.write(answers.size and 0xFF) // ANCOUNT
        out.write(0x00); out.write(0x00) // NSCOUNT
        out.write(0x00); out.write(0x00) // ARCOUNT

        // Question at offset 12 (0x0C)
        writeDnsName(out, qname)
        out.write((qtype ushr 8) and 0xFF); out.write(qtype and 0xFF)
        out.write(0x00); out.write(0x01) // QCLASS=IN

        for (ans in answers) {
            // Use RFC 1035 compression pointer 0xC00C pointing to question QNAME
            out.write(0xC0); out.write(0x0C)
            val rdata = ByteArrayOutputStream()
            val rrType = when (ans) {
                is DnsAnswer.A -> {
                    rdata.write(ans.ip)
                    DnsMessageCodec.QTYPE_A
                }
                is DnsAnswer.AAAA -> {
                    rdata.write(ans.ip)
                    DnsMessageCodec.QTYPE_AAAA
                }
                is DnsAnswer.Cname -> {
                    writeDnsName(rdata, ans.target)
                    DnsMessageCodec.QTYPE_CNAME
                }
            }
            val rdBytes = rdata.toByteArray()
            out.write((rrType ushr 8) and 0xFF); out.write(rrType and 0xFF)
            out.write(0x00); out.write(0x01) // IN
            out.write((ans.ttl ushr 24) and 0xFF)
            out.write((ans.ttl ushr 16) and 0xFF)
            out.write((ans.ttl ushr 8) and 0xFF)
            out.write(ans.ttl and 0xFF)
            out.write((rdBytes.size ushr 8) and 0xFF); out.write(rdBytes.size and 0xFF)
            out.write(rdBytes)
        }
        return out.toByteArray()
    }

    private fun writeDnsName(out: ByteArrayOutputStream, name: String) {
        for (label in name.trimEnd('.').split('.')) {
            val b = label.toByteArray(StandardCharsets.US_ASCII)
            out.write(b.size)
            out.write(b)
        }
        out.write(0x00)
    }

    private class MockDohServer(
        private val ss: ServerSocket,
        private val thread: Thread,
    ) : AutoCloseable {
        val port: Int get() = ss.localPort
        override fun close() {
            runCatching { ss.close() }
            thread.join(1_500)
        }
    }

    private fun startMockDohServer(
        bindAddr: InetAddress = InetAddress.getByName("127.0.0.1"),
        responder: (host: String, qtype: Int, id: Int) -> ByteArray,
    ): MockDohServer {
        val ss = ServerSocket(0, 16, bindAddr)
        val t = Thread {
            while (!ss.isClosed) {
                val sock = try {
                    ss.accept()
                } catch (_: Throwable) {
                    break
                }
                sock.use { s ->
                    val inp = s.getInputStream()
                    val out = s.getOutputStream()
                    var contentLength = 0
                    while (true) {
                        val line = readLineCrLf(inp)
                        if (line.isEmpty()) break
                        if (line.startsWith("Content-Length:", ignoreCase = true)) {
                            contentLength = line.substringAfter(':').trim().toIntOrNull() ?: 0
                        }
                    }
                    val reqBody = ByteArray(contentLength)
                    var off = 0
                    while (off < contentLength) {
                        val n = inp.read(reqBody, off, contentLength - off)
                        if (n < 0) break
                        off += n
                    }
                    val id = ((reqBody[0].toInt() and 0xFF) shl 8) or (reqBody[1].toInt() and 0xFF)
                    val (host, afterName) = DnsMessageCodec.readName(reqBody, 12)
                    val qtype = ((reqBody[afterName].toInt() and 0xFF) shl 8) or (reqBody[afterName + 1].toInt() and 0xFF)
                    val respWire = responder(host, qtype, id)
                    val head = (
                        "HTTP/1.1 200 OK\r\n" +
                            "Content-Type: application/dns-message\r\n" +
                            "Content-Length: ${respWire.size}\r\n" +
                            "Connection: close\r\n\r\n"
                        ).toByteArray(StandardCharsets.US_ASCII)
                    out.write(head)
                    out.write(respWire)
                    out.flush()
                }
            }
        }.apply {
            isDaemon = true
            start()
        }
        return MockDohServer(ss, t)
    }

    private fun readLineCrLf(input: InputStream): String {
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

    private class RecordingTlsSocketFactory(
        private val recordedSni: AtomicReference<String>,
    ) : SSLSocketFactory() {
        override fun getDefaultCipherSuites(): Array<String> = emptyArray()
        override fun getSupportedCipherSuites(): Array<String> = emptyArray()
        override fun createSocket(s: Socket, host: String?, port: Int, autoClose: Boolean): Socket =
            FakeSslSocket(s, autoClose, recordedSni)
        override fun createSocket(host: String?, port: Int): Socket = throw UnsupportedOperationException()
        override fun createSocket(host: String?, port: Int, localHost: InetAddress?, localPort: Int): Socket =
            throw UnsupportedOperationException()
        override fun createSocket(host: InetAddress?, port: Int): Socket = throw UnsupportedOperationException()
        override fun createSocket(
            address: InetAddress?,
            port: Int,
            localAddress: InetAddress?,
            localPort: Int,
        ): Socket = throw UnsupportedOperationException()
    }

    private class FakeSslSocket(
        private val inner: Socket,
        private val autoClose: Boolean,
        private val recordedSni: AtomicReference<String>,
    ) : SSLSocket() {
        private var params = SSLParameters()

        override fun getSSLParameters(): SSLParameters = params
        override fun setSSLParameters(params: SSLParameters) {
            this.params = params
            val sni = params.serverNames?.firstOrNull() as? SNIHostName
            if (sni != null) {
                recordedSni.set(sni.asciiName)
            }
        }

        override fun startHandshake() {}
        override fun getInputStream(): InputStream = inner.getInputStream()
        override fun getOutputStream(): OutputStream = inner.getOutputStream()
        override fun close() {
            if (autoClose) inner.close()
        }

        override fun getSession(): SSLSession = object : SSLSession {
            override fun getId(): ByteArray = byteArrayOf(1)
            override fun getSessionContext(): SSLSessionContext? = null
            override fun getCreationTime(): Long = 0L
            override fun getLastAccessedTime(): Long = 0L
            override fun invalidate() {}
            override fun isValid(): Boolean = true
            override fun putValue(name: String?, value: Any?) {}
            override fun getValue(name: String?): Any? = null
            override fun removeValue(name: String?) {}
            override fun getValueNames(): Array<String> = emptyArray()
            override fun getPeerCertificates(): Array<Certificate> = emptyArray()
            override fun getLocalCertificates(): Array<Certificate>? = null
            @Suppress("DEPRECATION", "OVERRIDE_DEPRECATION")
            override fun getPeerCertificateChain(): Array<X509Certificate> = emptyArray()
            override fun getPeerPrincipal(): Principal? = null
            override fun getLocalPrincipal(): Principal? = null
            override fun getCipherSuite(): String = "TLS_AES_128_GCM_SHA256"
            override fun getProtocol(): String = "TLSv1.3"
            override fun getPeerHost(): String = recordedSni.get().orEmpty()
            override fun getPeerPort(): Int = 443
            override fun getPacketBufferSize(): Int = 16384
            override fun getApplicationBufferSize(): Int = 16384
        }

        override fun getSupportedCipherSuites(): Array<String> = emptyArray()
        override fun getEnabledCipherSuites(): Array<String> = emptyArray()
        override fun setEnabledCipherSuites(suites: Array<out String>?) {}
        override fun getSupportedProtocols(): Array<String> = arrayOf("TLSv1.3")
        override fun getEnabledProtocols(): Array<String> = arrayOf("TLSv1.3")
        override fun setEnabledProtocols(protocols: Array<out String>?) {}
        override fun addHandshakeCompletedListener(listener: HandshakeCompletedListener?) {}
        override fun removeHandshakeCompletedListener(listener: HandshakeCompletedListener?) {}
        override fun setEnableSessionCreation(flag: Boolean) {}
        override fun getEnableSessionCreation(): Boolean = true
        override fun setUseClientMode(mode: Boolean) {}
        override fun getUseClientMode(): Boolean = true
        override fun setNeedClientAuth(need: Boolean) {}
        override fun getNeedClientAuth(): Boolean = false
        override fun setWantClientAuth(want: Boolean) {}
        override fun getWantClientAuth(): Boolean = false
    }
}
