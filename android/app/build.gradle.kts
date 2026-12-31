plugins { id("com.android.application") }

// One version for every platform, kept in the Cargo workspace.
val cargo = rootDir.parentFile
val semver = Regex("""\[workspace\.package]\s*version = "(\d+)\.(\d+)\.(\d+)"""")
    .find(File(cargo, "Cargo.toml").readText())!!.groupValues.drop(1).map { it.toInt() }
val abis = (findProperty("abis") as String? ?: "arm64-v8a").split(",")
val native = layout.buildDirectory.dir("native")

android {
    namespace = "io.github.stalingino.cuelock"
    compileSdk = 36
    ndkVersion = "28.2.13676358"
    defaultConfig {
        applicationId = "io.github.stalingino.cuelock"
        minSdk = 29 // First version that lets apps capture other apps' audio.
        targetSdk = 36
        versionName = semver.joinToString(".")
        versionCode = semver[0] * 10000 + semver[1] * 100 + semver[2]
    }
    sourceSets["main"].jniLibs.directories.add(native.get().asFile.path)
    val store = System.getenv("ANDROID_KEYSTORE")
    if (!store.isNullOrEmpty()) {
        signingConfigs.create("release") {
            storeFile = file(store)
            storePassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")
            keyAlias = System.getenv("ANDROID_KEY_ALIAS")
            keyPassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = false
            // Without the release key this is still installable, just not as
            // an update to a build signed elsewhere.
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs["debug"]
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

// Needs `cargo install cargo-ndk` and the Rust Android targets.
val cargoBuild = tasks.register<Exec>("cargoBuild") {
    workingDir = cargo
    environment("ANDROID_NDK_HOME", androidComponents.sdkComponents.ndkDirectory.get().asFile.path)
    commandLine(
        listOf("cargo", "ndk", "-P", "29") + abis.flatMap { listOf("-t", it) } +
            listOf("build", "--release", "--locked", "-p", "cuelock-android"),
    )
}
val copyNative = tasks.register<Copy>("copyNative") {
    dependsOn(cargoBuild)
    into(native)
    val targets = mapOf("arm64-v8a" to "aarch64-linux-android", "x86_64" to "x86_64-linux-android")
    for (abi in abis) {
        into(abi) {
            from("$cargo/target/${targets[abi]}/release/libcuelock.so")
            from("$cargo/target/sherpa-onnx-prebuilt/jniLibs/$abi") {
                include("libsherpa-onnx-c-api.so", "libonnxruntime.so")
            }
        }
    }
}
tasks.named("preBuild") { dependsOn(copyNative) }
