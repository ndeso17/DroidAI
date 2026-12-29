plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "dev.local.androidai"
    compileSdk = 36
    ndkVersion = "28.2.13676358"

    defaultConfig {
        applicationId = "dev.local.androidai"
        minSdk = 26
        targetSdk = 36
        versionCode = 2
        versionName = "0.2"
        // arm64 only: llama.cpp and the bundled rustxng binary are built for it.
        ndk.abiFilters += "arm64-v8a"
    }

    signingConfigs {
        // Committed debug key: the phone already trusts it, and every builder
        // (CI runner included) signs with the same cert, so `adb install -r`
        // keeps working instead of failing on a signature mismatch.
        // Debug only - release still needs a real key.
        getByName("debug") {
            val ks = rootProject.file("keystore/debug.jks")
            if (ks.exists()) {
                storeFile = ks
                storePassword = "android"
                keyAlias = "androiddebugkey"
                keyPassword = "android"
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
        debug {
            // Debug builds skip shrinkers but must still ship the .so files.
            isDebuggable = true
            signingConfig = signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    buildFeatures {
        compose = true
    }

    packaging {
        // libandroid_ai.so must stay uncompressed and page-aligned; AGP does
        // that for jniLibs automatically. rustxng is a binary named lib*.so, so
        // Android extracts and chmods it with the rest.
        jniLibs.useLegacyPackaging = false
    }

    sourceSets.getByName("main") {
        // Filled by build-android.sh (cargo output + prebuilt llama/rustxng).
        jniLibs.srcDir(layout.projectDirectory.dir("src/main/jniLibs"))
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2025.02.00"))
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.activity:activity-compose:1.10.0")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.8.7")
    implementation("com.squareup.okhttp3:okhttp:4.12.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
    debugImplementation("androidx.compose.ui:ui-tooling")
}
