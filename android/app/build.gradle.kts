plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

val geckoviewVersion = "162.0.20261204170453"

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
        versionCode = 10
        versionName = "1.1.7"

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
            // Compresses libxul.so inside the APK so direct sideload APKs stay ~50 MB instead of ~100 MB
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
    // Official Mozilla GeckoView (Stylo + WebRender + SpiderMonkey + Widevine DRM)
    add("arm64Implementation", "org.mozilla.geckoview:geckoview-omni-arm64-v8a:$geckoviewVersion")
    add("universalImplementation", "org.mozilla.geckoview:geckoview-omni:$geckoviewVersion")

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
