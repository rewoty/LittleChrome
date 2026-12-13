package com.littlechrome.browser.engine

/**
 * Native JNI bridge to LittleChrome's Rust core (`liblittlechrome_core.so`, arm64-v8a).
 * Gracefully degrades to Kotlin fallback in local JVM unit tests where the Android `.so` is absent.
 */
object LittleChromeNative {

    const val GOVERNOR_ACTION_NONE = 0
    const val GOVERNOR_ACTION_RECLAIM_HEAP = 1
    const val GOVERNOR_ACTION_DEEP_CLEAN = 2
    const val GOVERNOR_ACTION_HEAP_MINIMIZE = 4

    @Volatile
    var isLoaded: Boolean = false
        private set

    init {
        isLoaded = try {
            System.loadLibrary("littlechrome_core")
            true
        } catch (_: Throwable) {
            false
        }
    }

    @JvmStatic
    private external fun nativeEngineVersion(): String

    @JvmStatic
    private external fun nativeIsBlockedUrl(url: String, isPrivate: Boolean): Boolean

    @JvmStatic
    private external fun nativeNormalizeUrl(input: String, searchEngine: String, isPrivate: Boolean): String

    @JvmStatic
    private external fun nativeNeedsTranslation(sampleText: String, targetLang: String): Boolean

    @JvmStatic
    private external fun nativeGetDnsConfigJson(providerId: String): String

    @JvmStatic
    private external fun nativeSampleMemory(): LongArray

    @JvmStatic
    private external fun nativeSamplePidsMemory(pids: IntArray): LongArray

    @JvmStatic
    private external fun nativeReclaimMemory(): Int

    @JvmStatic
    private external fun nativeGovernorTick(pssMb: Int, privateDirtyMb: Int, activeTabs: Int): Int

    fun engineVersion(): String =
        if (isLoaded) runCatching { nativeEngineVersion() }.getOrDefault("rust-core-loaded")
        else "kotlin-fallback"

    fun isBlockedUrl(url: String, isPrivate: Boolean): Boolean? =
        if (isLoaded) runCatching { nativeIsBlockedUrl(url, isPrivate) }.getOrNull() else null

    fun normalizeUrl(input: String, searchEngine: String, isPrivate: Boolean): String? =
        if (isLoaded) runCatching { nativeNormalizeUrl(input, searchEngine, isPrivate) }.getOrNull() else null

    fun needsTranslation(sampleText: String, targetLang: String): Boolean? =
        if (isLoaded) runCatching { nativeNeedsTranslation(sampleText, targetLang) }.getOrNull() else null

    fun sampleMemory(): MemorySnapshot? {
        if (!isLoaded) return null
        return runCatching {
            val arr = nativeSampleMemory()
            if (arr.size >= 3 && arr[2] > 0L) {
                MemorySnapshot(
                    totalPssMb = (arr[0] / 1024L).toInt().coerceAtLeast(1),
                    privateDirtyMb = (arr[1] / 1024L).toInt().coerceAtLeast(1),
                    processCount = arr[2].toInt().coerceAtLeast(1),
                )
            } else {
                null
            }
        }.getOrNull()
    }

    /**
     * Reads `/proc/<pid>/smaps_rollup` directly in Rust for explicit PIDs.
     * Returns raw `[totalPssKb, privateDirtyKb, sampledProcessCount]` or `null` if unavailable.
     */
    fun samplePidsMemoryKb(pids: IntArray): LongArray? {
        if (!isLoaded || pids.isEmpty()) return null
        return runCatching {
            val arr = nativeSamplePidsMemory(pids)
            if (arr.size >= 3 && arr[2] > 0L) arr else null
        }.getOrNull()
    }

    fun samplePidsMemory(pids: IntArray): MemorySnapshot? {
        val arr = samplePidsMemoryKb(pids) ?: return null
        return MemorySnapshot(
            totalPssMb = (arr[0] / 1024L).toInt().coerceAtLeast(1),
            privateDirtyMb = (arr[1] / 1024L).toInt().coerceAtLeast(1),
            processCount = arr[2].toInt().coerceAtLeast(1),
        )
    }

    fun reclaimNativeHeap(): Boolean =
        if (isLoaded) runCatching { nativeReclaimMemory() > 0 }.getOrDefault(false) else false

    /**
     * Stateful Rust memory governor tick: tracks rolling PSS/PrivateDirty trends and detects spikes.
     * Returns action bitmask:
     * - [GOVERNOR_ACTION_NONE] (`0`): no action needed.
     * - [GOVERNOR_ACTION_RECLAIM_HEAP] (`1`): purge freed native heap pages via `mallopt`.
     * - [GOVERNOR_ACTION_DEEP_CLEAN] (`2`): hibernate background tabs + clear caches + reclaim heap.
     */
    fun governorTick(pssMb: Int, privateDirtyMb: Int, activeTabs: Int): Int =
        if (isLoaded) {
            runCatching { nativeGovernorTick(pssMb, privateDirtyMb, activeTabs) }
                .getOrDefault(GOVERNOR_ACTION_NONE)
        } else {
            GOVERNOR_ACTION_NONE
        }
}
