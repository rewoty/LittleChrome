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

    const val LIFECYCLE_FOREGROUND_RETURN = 0
    const val LIFECYCLE_BACKGROUND = 1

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

    @JvmStatic
    private external fun nativeGovernorTickEx(
        pssMb: Int,
        privateDirtyMb: Int,
        activeTabs: Int,
        hasAudibleMedia: Boolean,
    ): Int

    @JvmStatic
    external fun nativeGovernorNotifyLifecycle(event: Int)

    @JvmStatic
    private external fun nativeTranslatePlanBatch(textsJson: String, targetLang: String): String

    @JvmStatic
    private external fun nativeTranslateCommitBatch(targetLang: String, pairsJson: String): Int

    @JvmStatic
    private external fun nativeTranslateParseClients5(rawJson: String, expectedLen: Int): String

    @JvmStatic
    private external fun nativeTranslateClearCache(): Int

    @JvmStatic
    private external fun nativeVaultDeriveKeysJson(email: String, masterPassword: String): String

    @JvmStatic
    private external fun nativeVaultEncryptJson(keyB64: String, plaintextJson: String): String

    @JvmStatic
    private external fun nativeVaultDecryptJson(keyB64: String, ivB64: String, ciphertextB64: String): String

    @JvmStatic
    private external fun nativeVaultMergeJson(localJson: String, remoteJson: String): String

    @JvmStatic
    private external fun nativeVaultGeneratePassword(
        length: Int,
        upper: Boolean,
        lower: Boolean,
        digits: Boolean,
        symbols: Boolean,
    ): String

    @JvmStatic
    private external fun nativeVaultEvaluateStrengthJson(password: String): String

    @JvmStatic
    private external fun nativeVaultParseCsvJson(csvText: String, nowMs: Long): String

    @JvmStatic
    private external fun nativeVaultExportCsv(itemsJson: String): String

    @JvmStatic
    private external fun nativeStartTorHttpBridge(socksPort: Int): Int

    @JvmStatic
    private external fun nativeStopTorHttpBridge()

    @JvmStatic
    private external fun nativeParseCustomBridgesJson(raw: String): String

    @JvmStatic
    private external fun nativeParseBootstrapPct(line: String): Int

    @JvmStatic
    private external fun nativeBuildTransportPlanJson(
        saved: String,
        hasLyrebird: Boolean,
        hasCustom: Boolean,
    ): String

    @JvmStatic
    private external fun nativeVaultMatchItemsJson(itemsJson: String, pageUrl: String): String

    @JvmStatic
    private external fun nativeTabStoreSerializeJson(snapshotJson: String): String

    @JvmStatic
    private external fun nativeTabStoreParseJson(rawJson: String): String

    @JvmStatic
    private external fun nativeCompareSemver(latest: String, current: String): Int

    @JvmStatic
    private external fun nativeFindAndroidApkJson(releaseJson: String): String

    @JvmStatic
    private external fun nativeUpgradeHttpToHttps(url: String, exceptionsJson: String): String

    @JvmStatic
    private external fun nativeIsPdfUrl(url: String, title: String): Boolean

    @JvmStatic
    private external fun nativeExtractHost(url: String): String

    @JvmStatic
    private external fun nativeExtractOrigin(url: String): String

    @JvmStatic
    private external fun nativeListIconPresetsJson(): String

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
    fun governorTick(
        pssMb: Int,
        privateDirtyMb: Int,
        activeTabs: Int,
        hasAudibleMedia: Boolean = false,
    ): Int =
        if (isLoaded) {
            runCatching {
                if (hasAudibleMedia) {
                    nativeGovernorTickEx(pssMb, privateDirtyMb, activeTabs, true)
                } else {
                    nativeGovernorTick(pssMb, privateDirtyMb, activeTabs)
                }
            }.getOrDefault(GOVERNOR_ACTION_NONE)
        } else {
            GOVERNOR_ACTION_NONE
        }

    fun governorNotifyLifecycle(event: Int) {
        if (!isLoaded) return
        runCatching { nativeGovernorNotifyLifecycle(event) }
    }

    fun translatePlanBatch(textsJson: String, targetLang: String): String? =
        if (isLoaded) {
            runCatching { nativeTranslatePlanBatch(textsJson, targetLang) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun translateCommitBatch(targetLang: String, pairsJson: String): Int? =
        if (isLoaded) {
            runCatching { nativeTranslateCommitBatch(targetLang, pairsJson) }.getOrNull()
        } else {
            null
        }

    fun translateParseClients5(rawJson: String, expectedLen: Int): String? =
        if (isLoaded) {
            runCatching { nativeTranslateParseClients5(rawJson, expectedLen) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun translateClearCache(): Int? =
        if (isLoaded) {
            runCatching { nativeTranslateClearCache() }.getOrNull()
        } else {
            null
        }

    fun vaultDeriveKeysJson(email: String, masterPassword: String): String? =
        if (isLoaded) {
            runCatching { nativeVaultDeriveKeysJson(email, masterPassword) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun vaultEncryptJson(keyB64: String, plaintextJson: String): String? =
        if (isLoaded) {
            runCatching { nativeVaultEncryptJson(keyB64, plaintextJson) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun vaultDecryptJson(keyB64: String, ivB64: String, ciphertextB64: String): String? =
        if (isLoaded) {
            runCatching { nativeVaultDecryptJson(keyB64, ivB64, ciphertextB64) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun vaultMergeJson(localJson: String, remoteJson: String): String? =
        if (isLoaded) {
            runCatching { nativeVaultMergeJson(localJson, remoteJson) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun vaultGeneratePassword(
        length: Int,
        upper: Boolean,
        lower: Boolean,
        digits: Boolean,
        symbols: Boolean,
    ): String? =
        if (isLoaded) {
            runCatching { nativeVaultGeneratePassword(length, upper, lower, digits, symbols) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun vaultEvaluateStrengthJson(password: String): String? =
        if (isLoaded) {
            runCatching { nativeVaultEvaluateStrengthJson(password) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun vaultParseCsv(csvText: String, nowMs: Long): String? =
        if (isLoaded) {
            runCatching { nativeVaultParseCsvJson(csvText, nowMs) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun vaultExportCsv(itemsJson: String): String? =
        if (isLoaded) {
            runCatching { nativeVaultExportCsv(itemsJson) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun startTorHttpBridge(socksPort: Int): Int? =
        if (isLoaded) {
            runCatching { nativeStartTorHttpBridge(socksPort) }
                .getOrNull()
                ?.takeIf { it > 0 }
        } else {
            null
        }

    fun stopTorHttpBridge(): Boolean =
        if (isLoaded) {
            runCatching {
                nativeStopTorHttpBridge()
                true
            }.getOrDefault(false)
        } else {
            false
        }

    fun parseCustomBridgesJson(raw: String): String? =
        if (isLoaded) {
            runCatching { nativeParseCustomBridgesJson(raw) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun parseBootstrapPct(line: String): Int? =
        if (isLoaded) {
            runCatching { nativeParseBootstrapPct(line) }
                .getOrNull()
                ?.takeIf { it in 0..100 }
        } else {
            null
        }

    fun buildTransportPlanJson(
        saved: String,
        hasLyrebird: Boolean,
        hasCustom: Boolean,
    ): String? =
        if (isLoaded) {
            runCatching { nativeBuildTransportPlanJson(saved, hasLyrebird, hasCustom) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun vaultMatchItemsJson(itemsJson: String, pageUrl: String): String? =
        if (isLoaded) {
            runCatching { nativeVaultMatchItemsJson(itemsJson, pageUrl) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun tabStoreSerializeJson(snapshotJson: String): String? =
        if (isLoaded) {
            runCatching { nativeTabStoreSerializeJson(snapshotJson) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun tabStoreParseJson(rawJson: String): String? =
        if (isLoaded) {
            runCatching { nativeTabStoreParseJson(rawJson) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun compareSemver(latest: String, current: String): Int? =
        if (isLoaded) {
            runCatching { nativeCompareSemver(latest, current) }.getOrNull()
        } else {
            null
        }

    fun findAndroidApkJson(releaseJson: String): String? =
        if (isLoaded) {
            runCatching { nativeFindAndroidApkJson(releaseJson) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun upgradeHttpToHttps(url: String, exceptionsJson: String): String? =
        if (isLoaded) {
            runCatching { nativeUpgradeHttpToHttps(url, exceptionsJson) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

    fun isPdfUrl(url: String, title: String): Boolean? =
        if (isLoaded) {
            runCatching { nativeIsPdfUrl(url, title) }.getOrNull()
        } else {
            null
        }

    fun extractHost(url: String): String? =
        if (isLoaded) {
            runCatching { nativeExtractHost(url) }.getOrNull()
        } else {
            null
        }

    fun extractOrigin(url: String): String? =
        if (isLoaded) {
            runCatching { nativeExtractOrigin(url) }.getOrNull()
        } else {
            null
        }

    fun listIconPresetsJson(): String? =
        if (isLoaded) {
            runCatching { nativeListIconPresetsJson() }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }
}
