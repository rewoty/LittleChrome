package com.littlechrome.browser.engine

import android.content.Context
import android.util.Log
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray
import org.json.JSONObject
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

enum class TorPhase {
    IDLE,
    CONNECTING,
    CONNECTED,
    ERROR,
}

data class TorStatus(
    val phase: TorPhase = TorPhase.IDLE,
    val bootstrapPct: Int = 0,
    val port: Int = 0,
    val httpProxyPort: Int = 0,
    val transport: String = "",
    val available: Boolean = false,
    val message: String = "",
    val isExternal: Boolean = false,
) {
    val isActive: Boolean
        get() = phase == TorPhase.CONNECTING || phase == TorPhase.CONNECTED

    val isConnected: Boolean
        get() = phase == TorPhase.CONNECTED
}

/**
 * Built-in on-demand Tor Engine for LittleChrome Android (feature parity with Windows).
 *
 * STRICT ON-DEMAND INVARIANT:
 * - Zero processes, zero background threads, zero asset extraction, and 0 MB RAM at app startup
 *   and during normal clearnet browsing.
 * - Spawns `libtor.so` (and `liblyrebird.so` pluggable transports on censorship/DPI fallback)
 *   ONLY when explicitly requested by a Tor search or manual Tor toggle.
 * - Persists consensus in `filesDir/tor-data` (without `--AvoidDiskWrites`) and remembers the last
 *   working transport in `filesDir/tor-data/transport.txt` for fast 3-5 second reconnects.
 */
class TorEngine(
    context: Context,
    private val customBridgesProvider: () -> Pair<Boolean, String> = { false to "" },
    private val onProxyStateChanged: (enabled: Boolean, httpPort: Int) -> Boolean = { _, _ -> true },
) {
    private val appContext: Context = context.applicationContext

    @Volatile
    private var customBridgesOverride: Pair<Boolean, String>? = null

    private val nativeLibDir: File
        get() = File(appContext.applicationInfo.nativeLibraryDir)

    private val torBinary: File
        get() = File(nativeLibDir, "libtor.so")

    private val lyrebirdBinary: File
        get() = File(nativeLibDir, "liblyrebird.so")

    private val torAssetsDir: File
        get() = File(appContext.filesDir, "tor-assets")

    private val torDataDir: File
        get() = File(appContext.filesDir, "tor-data")

    private val transportFile: File
        get() = File(torDataDir, "transport.txt")

    private val lock = Any()
    private val sessionGen = AtomicLong(0L)
    private val lastActivityMs = AtomicLong(0L)

    @Volatile
    private var activeProcess: Process? = null

    @Volatile
    private var supervisorThread: Thread? = null

    @Volatile
    private var kotlinBridge: TorHttpBridge? = null

    private val _status = MutableStateFlow(buildIdleStatus())
    val status: StateFlow<TorStatus> = _status.asStateFlow()

    fun isAvailable(): Boolean = torBinary.isFile && lyrebirdBinary.isFile

    fun setCustomBridges(enabled: Boolean, raw: String) {
        customBridgesOverride = enabled to raw
    }

    fun restartIfActive() {
        if (_status.value.isActive) {
            stop()
            ensureStarted()
        }
    }

    fun touchActivity() {
        lastActivityMs.set(System.currentTimeMillis())
    }

    /**
     * Ensures the built-in Tor daemon is running (or falls back to an active local SOCKS5 proxy
     * if `libtor.so` is not bundled in a local dev APK). Non-blocking on the caller thread.
     */
    fun ensureStarted() {
        touchActivity()
        val gen: Long
        synchronized(lock) {
            val cur = _status.value
            if (cur.phase == TorPhase.CONNECTED) {
                if (cur.isExternal || activeProcess?.isAlive == true) {
                    return
                }
            }
            if (cur.phase == TorPhase.CONNECTING && supervisorThread?.isAlive == true) {
                return
            }

            gen = sessionGen.incrementAndGet()
            val stale = activeProcess
            activeProcess = null
            if (stale != null) {
                destroyProcessAsync(stale)
            }

            val hasBinary = isAvailable()
            _status.value = TorStatus(
                phase = TorPhase.CONNECTING,
                bootstrapPct = 5,
                port = 0,
                transport = if (hasBinary) loadSavedTransport() else "",
                available = hasBinary,
                message = "Запуск встроенного Tor…",
                isExternal = false,
            )

            val thread = Thread({ runSupervisor(gen) }, "LittleChrome-Tor-$gen").apply {
                isDaemon = true
            }
            supervisorThread = thread
            thread.start()
        }
    }

    /**
     * Stops the Tor daemon immediately, clears WebView ProxyOverride FIRST, stops the HTTP->SOCKS5
     * bridge, and resets state to IDLE. Safe to call from any thread (non-blocking on Main thread).
     */
    fun stop() {
        val procToKill: Process?
        synchronized(lock) {
            sessionGen.incrementAndGet()
            procToKill = activeProcess
            activeProcess = null
            supervisorThread?.interrupt()
            supervisorThread = null
        }

        onProxyStateChanged(false, 0)
        stopHttpBridge()
        if (procToKill != null) {
            destroyProcessAsync(procToKill)
        }
        _status.value = buildIdleStatus()
    }

    private fun startHttpBridge(socksPort: Int): Int {
        stopHttpBridge()
        val nativePort = LittleChromeNative.startTorHttpBridge(socksPort)
        if (nativePort != null && nativePort > 0) {
            return nativePort
        }
        val bridge = TorHttpBridge(socksPort = socksPort)
        val port = bridge.start()
        if (port > 0) {
            kotlinBridge = bridge
        } else {
            bridge.stop()
        }
        return port
    }

    private fun stopHttpBridge() {
        LittleChromeNative.stopTorHttpBridge()
        kotlinBridge?.let {
            kotlinBridge = null
            runCatching { it.stop() }
        }
    }

    /**
     * Stops Tor automatically after 10 minutes of inactivity when no Tor tab is active.
     * Returns `true` if Tor was stopped due to idle timeout.
     */
    fun checkIdleTimeout(hasActiveTorTab: Boolean = false): Boolean {
        if (!_status.value.isActive) return false
        if (hasActiveTorTab) {
            touchActivity()
            return false
        }
        val last = lastActivityMs.get()
        if (last <= 0L) {
            touchActivity()
            return false
        }
        val idleMs = System.currentTimeMillis() - last
        if (idleMs >= IDLE_TIMEOUT_MS) {
            Log.i(TAG, "Auto-stopping idle Tor engine after ${idleMs / 1000}s of inactivity")
            stop()
            return true
        }
        return false
    }

    private fun runSupervisor(gen: Long) {
        if (!torBinary.isFile) {
            onProxyStateChanged(false, 0)
            _status.value = TorStatus(
                phase = TorPhase.ERROR,
                bootstrapPct = 0,
                port = 0,
                transport = "",
                available = false,
                message = "Встроенный Tor (libtor.so) не найден в этой сборке.",
                isExternal = false,
            )
            return
        }

        extractAssetsIfNeeded()
        runCatching { torDataDir.mkdirs() }

        val hasLyrebird = lyrebirdBinary.isFile
        if (!hasLyrebird) {
            onProxyStateChanged(false, 0)
            _status.value = TorStatus(
                phase = TorPhase.ERROR,
                bootstrapPct = 0,
                port = 0,
                transport = "",
                available = false,
                message = "Модуль мостов Tor (liblyrebird.so) не найден в этой сборке.",
                isExternal = false,
            )
            return
        }

        val (useCustom, customRaw) = customBridgesOverride ?: customBridgesProvider()
        val customBridges = if (useCustom) parseCustomBridges(customRaw) else emptyList()
        val savedTransport = loadSavedTransport()
        val plan = buildTransportPlan(
            savedTransport = savedTransport,
            hasLyrebird = hasLyrebird,
            hasCustomBridges = customBridges.isNotEmpty(),
        )
        if (plan.isEmpty()) {
            onProxyStateChanged(false, 0)
            _status.value = TorStatus(
                phase = TorPhase.ERROR,
                bootstrapPct = 0,
                port = 0,
                transport = "",
                available = false,
                message = "Подключение Tor без мостов запрещено.",
                isExternal = false,
            )
            return
        }

        var lastFailureReason: String? = null

        for ((index, transport) in plan.withIndex()) {
            if (sessionGen.get() != gen) return

            val port = pickFreeLocalPort()
            _status.value = TorStatus(
                phase = TorPhase.CONNECTING,
                bootstrapPct = 5,
                port = port,
                transport = transport,
                available = true,
                message = if (index == 0) {
                    formatConnectingMessage(transport, 5)
                } else {
                    "Переключение на транспорт ${transportLabel(transport)}…"
                },
                isExternal = false,
            )

            when (val outcome = runSingleAttempt(gen, port, transport, customBridges)) {
                AttemptOutcome.Connected -> return
                AttemptOutcome.Cancelled -> return
                is AttemptOutcome.Failed -> {
                    lastFailureReason = outcome.reason
                    Log.w(TAG, "Tor transport '$transport' failed: ${outcome.reason}")
                }
            }
        }

        if (sessionGen.get() != gen) return

        onProxyStateChanged(false, 0)
        val detail = lastFailureReason?.takeIf { it.isNotBlank() }?.let { " ($it)" }.orEmpty()
        _status.value = TorStatus(
            phase = TorPhase.ERROR,
            bootstrapPct = 0,
            port = 0,
            transport = "",
            available = true,
            message = "Не удалось подключиться к сети Tor через мосты. Проверьте интернет и попробуйте снова.$detail",
            isExternal = false,
        )
    }

    private sealed class AttemptOutcome {
        data object Connected : AttemptOutcome()
        data object Cancelled : AttemptOutcome()
        data class Failed(val reason: String) : AttemptOutcome()
    }

    private fun runSingleAttempt(
        gen: Long,
        port: Int,
        transport: String,
        customBridges: List<String>,
    ): AttemptOutcome {
        val cmd = buildTorCommand(port, transport, customBridges)
            ?: return AttemptOutcome.Failed("Не найдены мосты или liblyrebird.so для транспорта $transport")
        val proc = try {
            ProcessBuilder(cmd).apply {
                redirectErrorStream(true)
                directory(torDataDir)
                environment()["HOME"] = torDataDir.absolutePath
                environment()["TMPDIR"] = appContext.cacheDir.absolutePath
                environment()["LD_LIBRARY_PATH"] = nativeLibDir.absolutePath
            }.start()
        } catch (e: Exception) {
            return AttemptOutcome.Failed("Не удалось запустить libtor.so: ${e.message ?: e.javaClass.simpleName}")
        }

        synchronized(lock) {
            if (sessionGen.get() != gen) {
                destroyProcessSync(proc)
                return AttemptOutcome.Cancelled
            }
            activeProcess = proc
        }

        val currentPct = AtomicInteger(5)
        val lastLogError = AtomicReference<String?>(null)
        val startedAtMs = System.currentTimeMillis()
        val lastProgressAtMs = AtomicLong(startedAtMs)

        val logThread = Thread({
            try {
                BufferedReader(InputStreamReader(proc.inputStream, Charsets.UTF_8)).use { reader ->
                    while (true) {
                        val line = reader.readLine() ?: break
                        if (sessionGen.get() != gen) break

                        val pct = parseBootstrapPct(line)
                        if (pct != null && pct > currentPct.get()) {
                            currentPct.set(pct)
                            lastProgressAtMs.set(System.currentTimeMillis())
                            if (pct < 100 && sessionGen.get() == gen) {
                                _status.value = TorStatus(
                                    phase = TorPhase.CONNECTING,
                                    bootstrapPct = pct,
                                    port = port,
                                    transport = transport,
                                    available = true,
                                    message = formatConnectingMessage(transport, pct),
                                    isExternal = false,
                                )
                            }
                        }

                        if (line.contains("[err]") || line.contains("[warn]")) {
                            val clean = line.substringAfter("] ", line).trim()
                            if (clean.isNotEmpty()) {
                                lastLogError.set(clean.take(140))
                            }
                        }
                    }
                }
            } catch (_: Exception) {
            }
        }, "LittleChrome-Tor-Log-$gen-$transport").apply {
            isDaemon = true
            start()
        }

        var failureReason = "Превышено время ожидания"

        while (sessionGen.get() == gen) {
            val pct = currentPct.get()
            if (pct >= 100 && isPortOpen(port, 250)) {
                saveWorkingTransport(transport)
                touchActivity()
                val httpPort = startHttpBridge(port)
                if (httpPort <= 0 || !onProxyStateChanged(true, httpPort)) {
                    stopHttpBridge()
                    onProxyStateChanged(false, 0)
                    clearAndDestroy(proc)
                    return AttemptOutcome.Failed("WebView ProxyOverride недоступен (обновите Android System WebView)")
                }
                if (sessionGen.get() != gen) {
                    onProxyStateChanged(false, 0)
                    stopHttpBridge()
                    clearAndDestroy(proc)
                    return AttemptOutcome.Cancelled
                }
                _status.value = TorStatus(
                    phase = TorPhase.CONNECTED,
                    bootstrapPct = 100,
                    port = port,
                    httpProxyPort = httpPort,
                    transport = transport,
                    available = true,
                    message = "Tor подключён (${transportLabel(transport)})",
                    isExternal = false,
                )
                monitorConnectedProcess(gen, proc)
                return AttemptOutcome.Connected
            }

            if (!proc.isAlive) {
                val exitCode = runCatching { proc.exitValue() }.getOrDefault(-1)
                failureReason = lastLogError.get() ?: "Процесс Tor завершился (код $exitCode)"
                break
            }

            val now = System.currentTimeMillis()
            val elapsedMs = now - startedAtMs
            val stalledMs = now - lastProgressAtMs.get()

            when (transport) {
                TRANSPORT_CUSTOM -> {
                    if (pct < 50 && elapsedMs >= CUSTOM_STALL_TIMEOUT_MS) {
                        failureReason = "Свои мосты зависли на $pct% — переход на встроенные мосты"
                        break
                    }
                    if (elapsedMs >= CUSTOM_TOTAL_TIMEOUT_MS || stalledMs >= 28_000L) {
                        failureReason = "Свои мосты не ответили"
                        break
                    }
                }

                TRANSPORT_OBFS4 -> {
                    if (pct < 50 && elapsedMs >= OBFS4_STALL_TIMEOUT_MS) {
                        failureReason = "Мост obfs4 завис на $pct% — переход на Snowflake"
                        break
                    }
                    if (elapsedMs >= OBFS4_TOTAL_TIMEOUT_MS || stalledMs >= 25_000L) {
                        failureReason = "Мост obfs4 не ответил"
                        break
                    }
                }

                else -> {
                    if ((pct < 50 && elapsedMs >= SNOWFLAKE_STALL_TIMEOUT_MS) ||
                        elapsedMs >= SNOWFLAKE_TOTAL_TIMEOUT_MS
                    ) {
                        failureReason = "Мост Snowflake не ответил"
                        break
                    }
                }
            }

            try {
                Thread.sleep(250L)
            } catch (_: InterruptedException) {
                break
            }
        }

        clearAndDestroy(proc)
        runCatching { logThread.interrupt() }
        return if (sessionGen.get() != gen) {
            AttemptOutcome.Cancelled
        } else {
            AttemptOutcome.Failed(failureReason)
        }
    }

    private fun monitorConnectedProcess(gen: Long, proc: Process) {
        try {
            proc.waitFor()
        } catch (_: InterruptedException) {
            return
        }
        if (sessionGen.get() != gen) return

        synchronized(lock) {
            if (activeProcess === proc) {
                activeProcess = null
            }
        }
        onProxyStateChanged(false, 0)
        stopHttpBridge()
        _status.value = buildIdleStatus()
    }

    private fun clearAndDestroy(proc: Process) {
        synchronized(lock) {
            if (activeProcess === proc) {
                activeProcess = null
            }
        }
        destroyProcessSync(proc)
    }

    private fun buildTorCommand(
        port: Int,
        transport: String,
        customBridges: List<String> = emptyList(),
    ): List<String>? {
        if (!lyrebirdBinary.isFile) return null
        val bridges = when (transport) {
            TRANSPORT_CUSTOM -> customBridges
            TRANSPORT_OBFS4, TRANSPORT_SNOWFLAKE -> loadBridges(transport)
            else -> emptyList()
        }
        if (bridges.isEmpty()) return null

        val geoip = File(torAssetsDir, "geoip").takeIf { it.isFile && it.length() > 0L }
        val geoip6 = File(torAssetsDir, "geoip6").takeIf { it.isFile && it.length() > 0L }
        return buildBridgeTorCommandArgs(
            torPath = torBinary.absolutePath,
            lyrebirdPath = lyrebirdBinary.absolutePath,
            dataDirPath = torDataDir.absolutePath,
            socksPort = port,
            bridges = bridges,
            geoipPath = geoip?.absolutePath,
            geoip6Path = geoip6?.absolutePath,
        )
    }

    private fun extractAssetsIfNeeded() {
        runCatching { torAssetsDir.mkdirs() }
        extractAsset("tor/geoip", File(torAssetsDir, "geoip"), overwrite = false)
        extractAsset("tor/geoip6", File(torAssetsDir, "geoip6"), overwrite = false)
        extractAsset("tor/pt_config.json", File(torAssetsDir, "pt_config.json"), overwrite = true)
    }

    private fun extractAsset(assetPath: String, target: File, overwrite: Boolean) {
        if (!overwrite && target.isFile && target.length() > 0L) return
        runCatching {
            appContext.assets.open(assetPath).use { input ->
                val tmp = File(target.parentFile, "${target.name}.tmp")
                tmp.outputStream().use { out ->
                    input.copyTo(out)
                }
                if (target.exists()) {
                    target.delete()
                }
                tmp.renameTo(target)
            }
        }
    }

    private fun loadBridges(transport: String): List<String> {
        val ptFile = File(torAssetsDir, "pt_config.json")
        if (ptFile.isFile) {
            val parsed = runCatching {
                parseBridgesFromJson(ptFile.readText(Charsets.UTF_8), transport)
            }.getOrDefault(emptyList())
            if (parsed.isNotEmpty()) {
                return parsed
            }
        }
        return when (transport) {
            TRANSPORT_OBFS4 -> FALLBACK_OBFS4_BRIDGES
            TRANSPORT_SNOWFLAKE -> FALLBACK_SNOWFLAKE_BRIDGES
            else -> emptyList()
        }
    }

    private fun loadSavedTransport(): String {
        val saved = runCatching {
            if (transportFile.isFile) transportFile.readText(Charsets.UTF_8).trim().lowercase() else ""
        }.getOrDefault("")
        // Bridges-only mode: auto-migrate legacy "direct" (or empty/unknown) to obfs4
        return when (saved) {
            TRANSPORT_OBFS4, TRANSPORT_SNOWFLAKE -> saved
            else -> TRANSPORT_OBFS4
        }
    }

    private fun saveWorkingTransport(transport: String) {
        if (transport != TRANSPORT_OBFS4 && transport != TRANSPORT_SNOWFLAKE) {
            return
        }
        runCatching {
            torDataDir.mkdirs()
            transportFile.writeText(transport, Charsets.UTF_8)
        }
    }

    private fun buildIdleStatus(): TorStatus {
        val avail = isAvailable()
        return TorStatus(
            phase = TorPhase.IDLE,
            bootstrapPct = 0,
            port = 0,
            transport = "",
            available = avail,
            message = if (avail) {
                "Встроенный Tor готов к запуску по требованию (0 МБ ОЗУ в простое)"
            } else {
                "Встроенный Tor недоступен в этой сборке"
            },
            isExternal = false,
        )
    }

    private fun pickFreeLocalPort(): Int {
        for (preferred in PREFERRED_TOR_PORTS) {
            if (canBindLocalPort(preferred)) {
                return preferred
            }
        }
        return runCatching {
            ServerSocket(0, 1, InetAddress.getByName("127.0.0.1")).use { it.localPort }
        }.getOrDefault(9155)
    }

    private fun canBindLocalPort(port: Int): Boolean {
        return try {
            ServerSocket().use { ss ->
                ss.reuseAddress = true
                ss.bind(InetSocketAddress("127.0.0.1", port))
                true
            }
        } catch (_: Exception) {
            false
        }
    }

    private fun isPortOpen(port: Int, timeoutMs: Int): Boolean {
        return try {
            Socket().use { socket ->
                socket.connect(InetSocketAddress("127.0.0.1", port), timeoutMs)
                true
            }
        } catch (_: Exception) {
            false
        }
    }

    private fun destroyProcessSync(proc: Process) {
        runCatching { proc.destroy() }
        val exited = runCatching { proc.waitFor(500L, TimeUnit.MILLISECONDS) }.getOrDefault(false)
        if (!exited) {
            runCatching { proc.destroyForcibly() }
            runCatching { proc.waitFor(400L, TimeUnit.MILLISECONDS) }
        }
    }

    private fun destroyProcessAsync(proc: Process) {
        runCatching { proc.destroy() }
        Thread({
            val exited = runCatching { proc.waitFor(450L, TimeUnit.MILLISECONDS) }.getOrDefault(false)
            if (!exited) {
                runCatching { proc.destroyForcibly() }
                runCatching { proc.waitFor(300L, TimeUnit.MILLISECONDS) }
            }
        }, "LittleChrome-Tor-Stop").apply {
            isDaemon = true
            start()
        }
    }

    companion object {
        private const val TAG = "LittleChromeTor"

        const val TRANSPORT_CUSTOM = "custom"
        const val TRANSPORT_OBFS4 = "obfs4"
        const val TRANSPORT_SNOWFLAKE = "snowflake"
        const val TRANSPORT_WEBTUNNEL = "webtunnel"
        const val TRANSPORT_MEEK_LITE = "meek_lite"
        const val TRANSPORT_EXTERNAL = "external"

        private val SUPPORTED_CUSTOM_TRANSPORTS = setOf(
            TRANSPORT_OBFS4,
            TRANSPORT_SNOWFLAKE,
            TRANSPORT_WEBTUNNEL,
            TRANSPORT_MEEK_LITE,
        )

        private val PREFERRED_TOR_PORTS = intArrayOf(9150, 9050)

        private const val CUSTOM_STALL_TIMEOUT_MS = 28_000L
        private const val CUSTOM_TOTAL_TIMEOUT_MS = 48_000L
        private const val OBFS4_STALL_TIMEOUT_MS = 22_000L
        private const val OBFS4_TOTAL_TIMEOUT_MS = 40_000L
        private const val SNOWFLAKE_STALL_TIMEOUT_MS = 35_000L
        private const val SNOWFLAKE_TOTAL_TIMEOUT_MS = 55_000L
        private const val IDLE_TIMEOUT_MS = 10L * 60L * 1000L

        private val FALLBACK_OBFS4_BRIDGES = listOf(
            "obfs4 37.218.245.14:38224 D9A82D2F9C2F65A18407B1D2B764F130847F8B5D cert=bjRaMrr1BRiAW8IE9U5z27fQaYgOhX1UCmOpg2pFpoMvo6ZgQMzLsaTzzQNTlm7hNcb+Sg iat-mode=0",
            "obfs4 209.148.46.65:443 74FAD13168806246602538555B5521A0383A1875 cert=ssH+9rP8dG2NLDN2XuFw63hIO/9MNNinLmxQDpVa+7kTOa9/m+tGWT1SmSYpQ9uTBGa6Hw iat-mode=0",
            "obfs4 146.57.248.225:22 10A6CD36A537FCE513A322361547444B393989F0 cert=K1gDtDAIcUfeLqbstggjIw2rtgIKqdIhUlHp82XRqNSq/mtAjp1BIC9vHKJ2FAEpGssTPw iat-mode=0",
            "obfs4 45.145.95.6:27015 C5B7CD6946FF10C5B3E89691A7D3F2C122D2117C cert=TD7PbUO0/0k6xYHMPW3vJxICfkMZNdkRrb63Zhl5j9dW3iRGiCx0A7mPhe5T2EDzQ35+Zw iat-mode=0",
            "obfs4 51.222.13.177:80 5EDAC3B810E12B01F6FD8050D2FD3E277B289A08 cert=2uplIpLQ0q9+0qMFrK5pkaYRDOe460LL9WHBvatgkuRr/SL31wBOEupaMMJ6koRE6Ld0ew iat-mode=0",
            "obfs4 212.83.43.95:443 BFE712113A72899AD685764B211FACD30FF52C31 cert=ayq0XzCwhpdysn5o0EyDUbmSOx3X/oTEbzDMvczHOdBJKlvIdHHLJGkZARtT4dcBFArPPg iat-mode=1",
            "obfs4 212.83.43.74:443 39562501228A4D5E27FCA4C0C81A01EE23AE3EE4 cert=PBwr+S8JTVZo6MPdHnkTwXJPILWADLqfMGoVvhZClMq/Urndyd42BwX9YFJHZnBB3H0XCw iat-mode=1",
        )

        private val FALLBACK_SNOWFLAKE_BRIDGES = listOf(
            "snowflake 192.0.2.3:80 2B280B23E1107BB62ABFC40DDCC8824814F80A72 fingerprint=2B280B23E1107BB62ABFC40DDCC8824814F80A72 url=https://1098762253.rsc.cdn77.org/ fronts=app.datapacket.com,www.datapacket.com ice=stun:stun.epygi.com:3478,stun:stun.uls.co.za:3478,stun:stun.voipgate.com:3478,stun:stun.mixvoip.com:3478,stun:stun.telnyx.com:3478,stun:stun.hot-chilli.net:3478,stun:stun.fitauto.ru:3478,stun:stun.m-online.net:3478 utls-imitate=hellorandomizedalpn",
            "snowflake 192.0.2.4:80 8838024498816A039FCBBAB14E6F40A0843051FA fingerprint=8838024498816A039FCBBAB14E6F40A0843051FA url=https://1098762253.rsc.cdn77.org/ fronts=app.datapacket.com,www.datapacket.com ice=stun:stun.epygi.com:3478,stun:stun.uls.co.za:3478,stun:stun.voipgate.com:3478,stun:stun.mixvoip.com:3478,stun:stun.telnyx.com:3478,stun:stun.hot-chilli.net:3478,stun:stun.fitauto.ru:3478,stun:stun.m-online.net:3478 utls-imitate=hellorandomizedalpn",
        )

        fun transportLabel(transport: String): String = when (transport.lowercase()) {
            TRANSPORT_CUSTOM -> "Свои мосты"
            TRANSPORT_OBFS4 -> "obfs4"
            TRANSPORT_SNOWFLAKE -> "Snowflake"
            TRANSPORT_EXTERNAL -> "Локальный SOCKS5"
            else -> "Авто"
        }

        private fun isUnicodeWhitespace(c: Char): Boolean =
            Character.isSpaceChar(c) ||
                c == '\t' ||
                c == '\n' ||
                c == '\u000B' ||
                c == '\u000C' ||
                c == '\r' ||
                c == '\u0085'

        private fun splitUnicodeWhitespace(input: String): List<String> {
            val tokens = ArrayList<String>()
            var start = -1
            for (i in input.indices) {
                if (isUnicodeWhitespace(input[i])) {
                    if (start >= 0) {
                        tokens.add(input.substring(start, i))
                        start = -1
                    }
                } else if (start < 0) {
                    start = i
                }
            }
            if (start >= 0) {
                tokens.add(input.substring(start))
            }
            return tokens
        }

        private fun isValidStrictPort(portStr: String): Boolean {
            if (portStr.isEmpty() || !portStr.all { it in '0'..'9' }) return false
            val port = portStr.toIntOrNull() ?: return false
            return port in 1..65535
        }

        fun parseCustomBridges(raw: String): List<String> {
            if (raw.isEmpty()) return emptyList()
            LittleChromeNative.parseCustomBridgesJson(raw)?.let { json ->
                val parsed = runCatching {
                    val arr = JSONArray(json)
                    List(arr.length()) { i -> arr.optString(i, "").trim { isUnicodeWhitespace(it) } }
                        .filter { it.isNotEmpty() }
                }.getOrNull()
                if (parsed != null) return parsed
            }
            val out = LinkedHashSet<String>()
            for (rawLine in raw.lineSequence()) {
                var line = rawLine.trim { isUnicodeWhitespace(it) }
                if (line.isEmpty() || line.startsWith("#") || line.startsWith("//")) continue
                if (line.length >= 7 &&
                    line.substring(0, 6).equals("bridge", ignoreCase = true) &&
                    isUnicodeWhitespace(line[6])
                ) {
                    line = line.substring(6).trim { isUnicodeWhitespace(it) }
                }
                if (line.isEmpty() || line.startsWith("#") || line.startsWith("//")) continue
                val parts = splitUnicodeWhitespace(line)
                if (parts.size < 3) continue
                val kind = parts[0].lowercase()
                if (kind !in SUPPORTED_CUSTOM_TRANSPORTS) continue
                if (!isValidBridgeEndpoint(parts[1])) continue
                val normalized = buildString {
                    append(kind)
                    for (i in 1 until parts.size) {
                        append(' ')
                        append(parts[i])
                    }
                }
                out.add(normalized)
            }
            return out.toList()
        }

        private fun isValidBridgeEndpoint(endpoint: String): Boolean {
            val trimmed = endpoint.trim { isUnicodeWhitespace(it) }
            if (trimmed.isEmpty() || trimmed.any { isUnicodeWhitespace(it) }) return false
            if (trimmed.startsWith("[")) {
                val closeIdx = trimmed.indexOf(']')
                if (closeIdx <= 1) return false
                val host = trimmed.substring(1, closeIdx).trim { isUnicodeWhitespace(it) }
                if (host.isEmpty()) return false
                val after = trimmed.substring(closeIdx + 1)
                if (!after.startsWith(":")) return false
                return isValidStrictPort(after.substring(1))
            }
            val colonIdx = trimmed.lastIndexOf(':')
            if (colonIdx <= 0) return false
            val host = trimmed.substring(0, colonIdx)
            if (host.contains(':')) return false
            return isValidStrictPort(trimmed.substring(colonIdx + 1))
        }

        internal fun buildBridgeTorCommandArgs(
            torPath: String,
            lyrebirdPath: String,
            dataDirPath: String,
            socksPort: Int,
            bridges: List<String>,
            geoipPath: String? = null,
            geoip6Path: String? = null,
        ): List<String>? {
            if (torPath.isBlank() || lyrebirdPath.isBlank() || bridges.isEmpty()) {
                return null
            }
            val cmd = mutableListOf(
                torPath,
                "--SocksPort", "127.0.0.1:$socksPort",
                "--DataDirectory", dataDirPath,
                "--ClientOnly", "1",
            )
            if (!geoipPath.isNullOrBlank()) {
                cmd += listOf("--GeoIPFile", geoipPath)
            }
            if (!geoip6Path.isNullOrBlank()) {
                cmd += listOf("--GeoIPv6File", geoip6Path)
            }
            cmd += listOf("--UseBridges", "1")
            cmd += listOf(
                "--ClientTransportPlugin",
                "obfs4,snowflake,meek_lite,webtunnel exec $lyrebirdPath",
            )
            for (bridge in bridges) {
                cmd += listOf("--Bridge", bridge)
            }
            return cmd
        }

        internal fun formatConnectingMessage(transport: String, pct: Int): String =
            "Подключение к сети Tor (${transportLabel(transport)}): $pct%…"

        internal fun buildTransportPlan(
            savedTransport: String,
            hasLyrebird: Boolean,
            hasCustomBridges: Boolean = false,
        ): List<String> {
            LittleChromeNative.buildTransportPlanJson(savedTransport, hasLyrebird, hasCustomBridges)?.let { json ->
                val parsed = runCatching {
                    val arr = JSONArray(json)
                    List(arr.length()) { i -> arr.optString(i, "").trim() }.filter { it.isNotEmpty() }
                }.getOrNull()
                if (parsed != null) return parsed
            }
            if (!hasLyrebird) return emptyList()
            val basePlan = when (savedTransport.lowercase()) {
                TRANSPORT_SNOWFLAKE -> listOf(TRANSPORT_SNOWFLAKE, TRANSPORT_OBFS4)
                else -> listOf(TRANSPORT_OBFS4, TRANSPORT_SNOWFLAKE)
            }
            return if (hasCustomBridges) {
                listOf(TRANSPORT_CUSTOM) + basePlan
            } else {
                basePlan
            }
        }

        internal fun parseBootstrapPct(line: String): Int? {
            LittleChromeNative.parseBootstrapPct(line)?.let { return it }
            val idx = line.indexOf("Bootstrapped ")
            if (idx < 0) return null
            val rest = line.substring(idx + "Bootstrapped ".length)
            val pctEnd = rest.indexOf('%')
            if (pctEnd <= 0) return null
            return rest.substring(0, pctEnd).trim().toIntOrNull()?.coerceIn(0, 100)
        }

        internal fun isTlsOrDpiBlockLine(line: String): Boolean {
            val lower = line.lowercase()
            return lower.contains("tls_error") ||
                lower.contains("handshaking (tls)") ||
                lower.contains("unexpected eof while reading") ||
                lower.contains("ssl3_get_record") ||
                lower.contains("connection reset by peer")
        }

        internal fun parseBridgesFromJson(jsonText: String, transport: String): List<String> {
            val root = JSONObject(jsonText)
            val bridgesObj = root.optJSONObject("bridges") ?: return emptyList()
            val arr = bridgesObj.optJSONArray(transport) ?: return emptyList()
            val out = ArrayList<String>(arr.length())
            for (i in 0 until arr.length()) {
                val line = arr.optString(i, "").trim()
                if (line.isNotEmpty()) {
                    out.add(line)
                }
            }
            return out
        }
    }
}
