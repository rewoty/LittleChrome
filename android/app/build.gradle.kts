import java.io.File
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URI
import javax.inject.Inject
import org.gradle.api.DefaultTask
import org.gradle.api.GradleException
import org.gradle.api.file.ArchiveOperations
import org.gradle.api.file.DirectoryProperty
import org.gradle.api.file.FileSystemOperations
import org.gradle.api.provider.MapProperty
import org.gradle.api.provider.Property
import org.gradle.api.tasks.Input
import org.gradle.api.tasks.Internal
import org.gradle.api.tasks.TaskAction

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "com.littlechrome.browser"
    compileSdk {
        version = release(37) {
            minorApiLevel = 2
        }
    }

    defaultConfig {
        applicationId = "com.littlechrome.browser"
        minSdk = 26
        targetSdk = 36
        versionCode = 13
        versionName = "2.0.0"

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        vectorDrawables {
            useSupportLibrary = true
        }
    }

    flavorDimensions += "abi"
    productFlavors {
        create("arm64") {
            dimension = "abi"
            ndk {
                abiFilters += listOf("arm64-v8a")
            }
        }
        create("universal") {
            dimension = "abi"
        }
    }

    val releaseKeystorePath = System.getenv("LITTLECHROME_KEYSTORE_PATH")
        ?.takeIf { it.isNotBlank() && file(it).isFile }
    val releaseKeystorePassword = System.getenv("LITTLECHROME_KEYSTORE_PASSWORD").orEmpty()
    val releaseKeyAlias = System.getenv("LITTLECHROME_KEY_ALIAS").orEmpty()
    val releaseKeyPassword = System.getenv("LITTLECHROME_KEY_PASSWORD").orEmpty()
    val hasReleaseSigning = releaseKeystorePath != null &&
        releaseKeystorePassword.isNotBlank() &&
        releaseKeyAlias.isNotBlank()

    signingConfigs {
        if (hasReleaseSigning) {
            create("release") {
                storeFile = file(releaseKeystorePath!!)
                storePassword = releaseKeystorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword.ifBlank { releaseKeystorePassword }
                storeType = if (releaseKeystorePath.endsWith(".p12", ignoreCase = true) ||
                    releaseKeystorePath.endsWith(".pfx", ignoreCase = true)
                ) "PKCS12" else "JKS"
                enableV1Signing = true
                enableV2Signing = true
                enableV3Signing = true
            }
        }
    }

    buildTypes {
        debug {
            applicationIdSuffix = ".debug"
            versionNameSuffix = "-debug"
        }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            // Uses the permanent release keystore (for seamless in-place APK updates without uninstalling)
            // when LITTLECHROME_KEYSTORE_* env vars are provided (CI/Release); falls back to debug locally.
            signingConfig = if (hasReleaseSigning) {
                signingConfigs.getByName("release")
            } else {
                signingConfigs.getByName("debug")
            }
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    packaging {
        jniLibs {
            // Compresses native .so libs (liblittlechrome_core.so, libtor.so, liblyrebird.so) inside the APK
            useLegacyPackaging = true
        }
        resources {
            excludes += "/META-INF/{AL2.0,LGPL2.1}"
        }
    }

    testOptions {
        unitTests.isReturnDefaultValues = true
    }
}

dependencies {
    implementation("androidx.webkit:webkit:1.12.1")
    implementation("androidx.browser:browser:1.8.0")

    implementation("androidx.core:core-ktx:1.19.1")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.11.0")
    implementation("androidx.activity:activity-compose:1.13.0")
    implementation("androidx.swiperefreshlayout:swiperefreshlayout:1.1.0")

    implementation(platform("androidx.compose:compose-bom:2026.12.00"))
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-graphics")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-core")

    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.10.2")

    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20250517")
}

abstract class StageTorExpertBundleTask : DefaultTask() {
    @get:Inject
    abstract val archiveOps: ArchiveOperations

    @get:Inject
    abstract val fsOps: FileSystemOperations

    @get:Input
    abstract val abiMapping: MapProperty<String, String>

    @get:Input
    abstract val pinnedFallbackVersion: Property<String>

    @get:Internal
    abstract val cacheDir: DirectoryProperty

    @get:Internal
    abstract val jniLibsBaseDir: DirectoryProperty

    @get:Internal
    abstract val torAssetsDir: DirectoryProperty

    @get:Internal
    abstract val tempExtractBaseDir: DirectoryProperty

    @TaskAction
    fun stage() {
        val mapping = abiMapping.get()
        val pinnedVersion = pinnedFallbackVersion.get()
        val cacheRoot = cacheDir.get().asFile
        val jniRoot = jniLibsBaseDir.get().asFile
        val assetsRoot = torAssetsDir.get().asFile
        val extractRoot = tempExtractBaseDir.get().asFile

        cacheRoot.mkdirs()
        assetsRoot.mkdirs()

        val geoipFile = File(assetsRoot, "geoip")
        val geoip6File = File(assetsRoot, "geoip6")
        val ptConfigFile = File(assetsRoot, "pt_config.json")

        val allStagedAlready = mapping.values.all { androidAbi ->
            val abiDir = File(jniRoot, androidAbi)
            val libTor = File(abiDir, "libtor.so")
            val libLyrebird = File(abiDir, "liblyrebird.so")
            libTor.isFile && libTor.length() >= MIN_BINARY_BYTES &&
                libLyrebird.isFile && libLyrebird.length() >= MIN_BINARY_BYTES
        } && geoipFile.isFile && geoipFile.length() > 0L &&
            geoip6File.isFile && geoip6File.length() > 0L &&
            ptConfigFile.isFile && ptConfigFile.length() > 0L

        if (allStagedAlready) {
            logger.lifecycle("Tor Expert Bundle already staged (${mapping.values.joinToString(", ")}); skipping download.")
            return
        }

        var resolvedVersion: String? = null
        var resolvedBaseUrl: String? = null

        for ((bundleArch, androidAbi) in mapping) {
            val abiDir = File(jniRoot, androidAbi)
            abiDir.mkdirs()
            val libTorOut = File(abiDir, "libtor.so")
            val libLyrebirdOut = File(abiDir, "liblyrebird.so")
            val needJni = !(libTorOut.isFile && libTorOut.length() >= MIN_BINARY_BYTES &&
                libLyrebirdOut.isFile && libLyrebirdOut.length() >= MIN_BINARY_BYTES)
            val needGeo = !(geoipFile.isFile && geoipFile.length() > 0L &&
                geoip6File.isFile && geoip6File.length() > 0L &&
                ptConfigFile.isFile && ptConfigFile.length() > 0L)

            if (!needJni && !needGeo) {
                continue
            }

            val archiveFile = findCachedArchive(cacheRoot, bundleArch) ?: run {
                if (resolvedVersion == null || resolvedBaseUrl == null) {
                    val discovered = resolveBundleSource(pinnedVersion)
                    resolvedVersion = discovered.first
                    resolvedBaseUrl = discovered.second
                }
                val ver = resolvedVersion!!
                val base = resolvedBaseUrl!!
                val fileName = "tor-expert-bundle-android-$bundleArch-$ver.tar.gz"
                val dest = File(cacheRoot, fileName)
                if (!dest.isFile || dest.length() < MIN_ARCHIVE_BYTES) {
                    val candidates = linkedSetOf(
                        "$base/$ver/$fileName",
                        "https://dist.torproject.org/torbrowser/$ver/$fileName",
                        "https://archive.torproject.org/tor-package-archive/torbrowser/$ver/$fileName",
                        "https://dist.torproject.org/torbrowser/$pinnedVersion/tor-expert-bundle-android-$bundleArch-$pinnedVersion.tar.gz",
                        "https://archive.torproject.org/tor-package-archive/torbrowser/$pinnedVersion/tor-expert-bundle-android-$bundleArch-$pinnedVersion.tar.gz",
                    )
                    downloadFirstAvailable(candidates, dest, logger)
                }
                dest
            }

            val extractDir = File(extractRoot, bundleArch)
            if (extractDir.exists()) {
                extractDir.deleteRecursively()
            }
            extractDir.mkdirs()

            try {
                fsOps.copy {
                    from(archiveOps.tarTree(archiveOps.gzip(archiveFile)))
                    into(extractDir)
                }

                val torBin = listOf(
                    File(extractDir, "tor/tor"),
                    File(extractDir, "tor/libTor.so"),
                    File(extractDir, "tor/libtor.so"),
                ).firstOrNull { it.isFile && it.length() > 0L }
                    ?: throw GradleException("Tor binary not found inside ${archiveFile.name}")
                torBin.copyTo(libTorOut, overwrite = true)
                libTorOut.setExecutable(true, false)

                val lyrebirdBin = listOf(
                    File(extractDir, "tor/pluggable_transports/lyrebird"),
                    File(extractDir, "tor/pluggable_transports/liblyrebird.so"),
                ).firstOrNull { it.isFile && it.length() > 0L }
                    ?: throw GradleException("Lyrebird binary not found inside ${archiveFile.name}")
                lyrebirdBin.copyTo(libLyrebirdOut, overwrite = true)
                libLyrebirdOut.setExecutable(true, false)

                val torSubDir = File(extractDir, "tor")
                torSubDir.listFiles()
                    ?.filter { f ->
                        f.isFile &&
                            f.name.endsWith(".so") &&
                            f.name !in setOf("libtor.so", "libTor.so", "liblyrebird.so", "liblittlechrome_core.so")
                    }
                    ?.forEach { companion ->
                        companion.copyTo(File(abiDir, companion.name), overwrite = true)
                    }

                if (!geoipFile.isFile || geoipFile.length() == 0L) {
                    val srcGeoip = listOf(
                        File(extractDir, "data/geoip"),
                        File(extractDir, "tor/geoip"),
                    ).firstOrNull { it.isFile && it.length() > 0L }
                        ?: throw GradleException("geoip asset not found inside ${archiveFile.name}")
                    srcGeoip.copyTo(geoipFile, overwrite = true)
                }

                if (!geoip6File.isFile || geoip6File.length() == 0L) {
                    val srcGeoip6 = listOf(
                        File(extractDir, "data/geoip6"),
                        File(extractDir, "tor/geoip6"),
                    ).firstOrNull { it.isFile && it.length() > 0L }
                        ?: throw GradleException("geoip6 asset not found inside ${archiveFile.name}")
                    srcGeoip6.copyTo(geoip6File, overwrite = true)
                }

                if (!ptConfigFile.isFile || ptConfigFile.length() == 0L) {
                    val srcPtConfig = listOf(
                        File(extractDir, "tor/pluggable_transports/pt_config.json"),
                        File(extractDir, "tor/pt_config.json"),
                    ).firstOrNull { it.isFile && it.length() > 0L }
                    srcPtConfig?.copyTo(ptConfigFile, overwrite = true)
                }
            } finally {
                extractDir.deleteRecursively()
            }
        }

        for ((_, androidAbi) in mapping) {
            val abiDir = File(jniRoot, androidAbi)
            val libTor = File(abiDir, "libtor.so")
            val libLyrebird = File(abiDir, "liblyrebird.so")
            if (!libTor.isFile || libTor.length() < MIN_BINARY_BYTES) {
                throw GradleException("Missing or invalid staged libtor.so for $androidAbi (${libTor.length()} bytes)")
            }
            if (!libLyrebird.isFile || libLyrebird.length() < MIN_BINARY_BYTES) {
                throw GradleException("Missing or invalid staged liblyrebird.so for $androidAbi (${libLyrebird.length()} bytes)")
            }
        }
        if (!geoipFile.isFile || geoipFile.length() <= 0L) {
            throw GradleException("Missing or empty staged assets/tor/geoip")
        }
        if (!geoip6File.isFile || geoip6File.length() <= 0L) {
            throw GradleException("Missing or empty staged assets/tor/geoip6")
        }
        if (!ptConfigFile.isFile || ptConfigFile.length() <= 0L) {
            throw GradleException("Missing or empty assets/tor/pt_config.json")
        }
    }

    companion object {
        private const val MIN_BINARY_BYTES = 1_048_576L
        private const val MIN_ARCHIVE_BYTES = 5_000_000L
        private val VERSION_HREF_RE = Regex("""href="([0-9]+(?:\.[0-9]+)+)/"""")

        private fun compareVersionsDesc(a: String, b: String): Int {
            val pa = a.split('.').mapNotNull { it.toIntOrNull() }
            val pb = b.split('.').mapNotNull { it.toIntOrNull() }
            val len = maxOf(pa.size, pb.size)
            for (i in 0 until len) {
                val va = pa.getOrElse(i) { 0 }
                val vb = pb.getOrElse(i) { 0 }
                if (va != vb) return vb.compareTo(va)
            }
            return b.compareTo(a)
        }

        private fun findCachedArchive(cacheRoot: File, bundleArch: String): File? {
            val prefix = "tor-expert-bundle-android-$bundleArch-"
            val suffix = ".tar.gz"
            val candidates = cacheRoot.listFiles()
                ?.filter { f ->
                    f.isFile &&
                        f.name.startsWith(prefix) &&
                        f.name.endsWith(suffix) &&
                        f.length() >= MIN_ARCHIVE_BYTES
                }
                .orEmpty()
            return candidates.maxWithOrNull { f1, f2 ->
                val v1 = f1.name.removePrefix(prefix).removeSuffix(suffix)
                val v2 = f2.name.removePrefix(prefix).removeSuffix(suffix)
                // Reverse of compareVersionsDesc so maxWithOrNull picks newest
                compareVersionsDesc(v2, v1)
            }
        }

        private fun openHttp(url: String, method: String = "GET"): HttpURLConnection {
            val conn = (URI(url).toURL().openConnection() as HttpURLConnection).apply {
                requestMethod = method
                instanceFollowRedirects = true
                connectTimeout = 20_000
                readTimeout = 30_000
                setRequestProperty("User-Agent", "LittleChrome-Gradle/1.0")
            }
            return conn
        }

        private fun fetchText(url: String): String? {
            return runCatching {
                val conn = openHttp(url, "GET")
                try {
                    if (conn.responseCode !in 200..299) return null
                    conn.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() }
                } finally {
                    conn.disconnect()
                }
            }.getOrNull()
        }

        private fun urlExists(url: String): Boolean {
            return runCatching {
                val conn = openHttp(url, "HEAD")
                try {
                    conn.responseCode in 200..299
                } finally {
                    conn.disconnect()
                }
            }.getOrDefault(false)
        }

        private fun resolveBundleSource(pinnedVersion: String): Pair<String, String> {
            val bases = listOf(
                "https://dist.torproject.org/torbrowser",
                "https://archive.torproject.org/tor-package-archive/torbrowser",
            )
            for (base in bases) {
                val html = fetchText("$base/") ?: continue
                val versions = VERSION_HREF_RE.findAll(html)
                    .map { it.groupValues[1] }
                    .distinct()
                    .sortedWith { a, b -> compareVersionsDesc(a, b) }
                    .take(8)
                    .toList()
                for (ver in versions) {
                    val probeUrl = "$base/$ver/tor-expert-bundle-android-aarch64-$ver.tar.gz"
                    if (urlExists(probeUrl)) {
                        return ver to base
                    }
                }
            }
            return pinnedVersion to bases.first()
        }

        private fun downloadFirstAvailable(
            urls: Collection<String>,
            dest: File,
            logger: org.gradle.api.logging.Logger,
        ) {
            val part = File(dest.parentFile, "${dest.name}.part")
            var lastError: Throwable? = null
            for (url in urls) {
                repeat(2) { attempt ->
                    try {
                        logger.lifecycle("Downloading Tor Expert Bundle: $url (attempt ${attempt + 1})")
                        val conn = openHttp(url, "GET")
                        try {
                            val code = conn.responseCode
                            if (code !in 200..299) {
                                throw GradleException("HTTP $code from $url")
                            }
                            conn.inputStream.use { input ->
                                FileOutputStream(part).use { out ->
                                    input.copyTo(out, bufferSize = 64 * 1024)
                                }
                            }
                        } finally {
                            conn.disconnect()
                        }
                        if (!part.isFile || part.length() < MIN_ARCHIVE_BYTES) {
                            throw GradleException("Downloaded archive too small (${part.length()} bytes) from $url")
                        }
                        if (dest.exists()) dest.delete()
                        if (!part.renameTo(dest)) {
                            part.copyTo(dest, overwrite = true)
                            part.delete()
                        }
                        return
                    } catch (t: Throwable) {
                        lastError = t
                        runCatching { part.delete() }
                    }
                }
            }
            throw GradleException(
                "Failed to download Tor Expert Bundle from all mirrors: ${lastError?.message}",
                lastError,
            )
        }
    }
}

val ensureTorExpertBundle = tasks.register<StageTorExpertBundleTask>("ensureTorExpertBundle") {
    group = "littlechrome"
    description = "Downloads, caches, and stages Tor Expert Bundle (libtor.so, liblyrebird.so, geoip) for arm64-v8a."
    abiMapping.set(mapOf("aarch64" to "arm64-v8a"))
    pinnedFallbackVersion.set("16.0.4")
    cacheDir.set(rootProject.layout.projectDirectory.dir(".tor-cache"))
    jniLibsBaseDir.set(layout.projectDirectory.dir("src/main/jniLibs"))
    torAssetsDir.set(layout.projectDirectory.dir("src/main/assets/tor"))
    tempExtractBaseDir.set(layout.buildDirectory.dir("tmp/tor-extract"))
}

val ensureTorExpertBundleUniversal = tasks.register<StageTorExpertBundleTask>("ensureTorExpertBundleUniversal") {
    group = "littlechrome"
    description = "Downloads, caches, and stages Tor Expert Bundle for universal multi-ABI builds."
    abiMapping.set(
        mapOf(
            "aarch64" to "arm64-v8a",
            "armv7" to "armeabi-v7a",
            "x86_64" to "x86_64",
        )
    )
    pinnedFallbackVersion.set("16.0.4")
    cacheDir.set(rootProject.layout.projectDirectory.dir(".tor-cache"))
    jniLibsBaseDir.set(layout.projectDirectory.dir("src/main/jniLibs"))
    torAssetsDir.set(layout.projectDirectory.dir("src/main/assets/tor"))
    tempExtractBaseDir.set(layout.buildDirectory.dir("tmp/tor-extract"))
}

tasks.matching {
    it.name in setOf(
        "mergeArm64DebugJniLibFolders",
        "mergeArm64ReleaseJniLibFolders",
        "mergeArm64DebugAssets",
        "mergeArm64ReleaseAssets",
    )
}.configureEach {
    dependsOn(ensureTorExpertBundle)
}

tasks.matching {
    it.name in setOf(
        "mergeUniversalDebugJniLibFolders",
        "mergeUniversalReleaseJniLibFolders",
        "mergeUniversalDebugAssets",
        "mergeUniversalReleaseAssets",
    )
}.configureEach {
    dependsOn(ensureTorExpertBundleUniversal)
}
