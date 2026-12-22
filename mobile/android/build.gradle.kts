// The Android library of outcome-hip4-uniffi: the generated Kotlin (src/main/kotlin) and the
// native libraries mobile/scripts/build-android.sh puts in src/main/jniLibs (arm64-v8a, x86_64).
//
//   ./gradlew testDebugUnitTest            vector tests on the JVM, against target/debug
//   ./gradlew connectedDebugAndroidTest    the same tests on a device or emulator
//   ./gradlew assembleRelease              build/outputs/aar/outcome-hip4-release.aar

import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.library") version "8.7.3"
    id("org.jetbrains.kotlin.android") version "2.0.21"
}

// The six vector files the tests read, from where the Rust tests read them. Only these:
// the parity folder also holds the generators and, after a regeneration, node_modules.
val vectorsDir = layout.buildDirectory.dir("generated/vectors")
val collectVectors by tasks.registering(Sync::class) {
    val parity = rootDir.resolve("../../crates/hip4/tests/parity")
    from(parity.resolve("trading-vectors.json"))
    from(parity.resolve("hip4/vectors")) {
        include(
            "l1-actions.json",
            "user-signed.json",
            "price-format.json",
            "send-to-evm.json",
            "modify-always-place.json",
        )
    }
    into(vectorsDir)
}

// The host library the JVM tests load, from `cargo build -p outcome-hip4-uniffi`
// (mobile/scripts/build-android.sh): CARGO_TARGET_DIR if set (relative to the repository root, where
// the script runs cargo), else the workspace's target/.
val repoRoot = rootDir.resolve("../..").normalize()
val hostLibDir = repoRoot.resolve(System.getenv("CARGO_TARGET_DIR")?.takeIf { it.isNotEmpty() } ?: "target")
    .resolve("debug")

android {
    namespace = "xyz.outcome.hip4"
    compileSdk = 35
    ndkVersion = "29.0.14206865"

    defaultConfig {
        minSdk = 28
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        // JNA's AAR also ships 32-bit libraries; the core is built for these two only.
        ndk.abiFilters += listOf("arm64-v8a", "x86_64")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    sourceSets {
        getByName("test").kotlin.srcDir("src/sharedTest/kotlin")
        getByName("androidTest") {
            kotlin.srcDir("src/sharedTest/kotlin")
            assets.srcDir(vectorsDir)
        }
    }

    testOptions {
        unitTests.all { test ->
            test.systemProperty("jna.library.path", hostLibDir.path)
            test.systemProperty("vectors.dir", vectorsDir.get().asFile.path)
            // Inputs, not just paths: a changed vector or a rebuilt library re-runs the tests.
            test.inputs.files(collectVectors).withPropertyName("vectors")
            test.inputs.files(fileTree(hostLibDir) { include("liboutcome_hip4_uniffi.dylib", "liboutcome_hip4_uniffi.so", "outcome_hip4_uniffi.dll") })
                .withPropertyName("hostLibrary")
        }
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(JvmTarget.JVM_17)
    }
}

// The androidTest APK packs the vectors as assets, so its asset merge needs them first. Lint's
// model and analysis tasks read the same asset folder, so they wait for it too.
val readsVectors = Regex("merge.*AndroidTestAssets|generate.*LintModel|lintAnalyze.*")
tasks.matching { it.name.matches(readsVectors) || it.name.startsWith("connected") }
    .configureEach { dependsOn(collectVectors) }

dependencies {
    implementation("net.java.dev.jna:jna:5.19.1@aar")

    testImplementation("net.java.dev.jna:jna:5.19.1")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20260814")

    androidTestImplementation("androidx.test.ext:junit:1.2.1")
    androidTestImplementation("androidx.test:runner:1.6.2")
}

// The same inputs give the same AAR (and release checksum).
tasks.withType<AbstractArchiveTask>().configureEach {
    isPreserveFileTimestamps = false
    isReproducibleFileOrder = true
}
