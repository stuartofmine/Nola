import java.net.URLClassLoader
import javax.xml.parsers.DocumentBuilderFactory
import java.util.zip.ZipFile
import java.lang.reflect.Modifier
import org.gradle.api.tasks.testing.Test
import org.gradle.testing.jacoco.plugins.JacocoTaskExtension
import org.gradle.testing.jacoco.tasks.JacocoReport

val nolaAndroidAbis = System.getenv("NOLA_ANDROID_ABIS")
    ?.split(',', ' ', ';')
    ?.map(String::trim)
    ?.filter(String::isNotEmpty)
    ?.toSet()
    ?.takeIf(Set<String>::isNotEmpty)
    ?: setOf("arm64-v8a", "x86_64")

plugins {
    jacoco
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.ksp)
    alias(libs.plugins.hilt)
    alias(libs.plugins.kotlin.serialization)
}

jacoco {
    toolVersion = "0.8.12"
}

// JVM provider tests inspect the production wire body. Build only the small Core
// privacy crate for the host JVM, independent of the Android NDK and mobile store.
val privacyTestDir = layout.buildDirectory.dir("model-privacy-jvm").get().asFile
val privacyRustTarget = privacyTestDir.resolve("cargo")
val privacyWorkspace = rootProject.projectDir.parentFile.parentFile
val privacyCore = tasks.register<Exec>("buildJvmModelPrivacyCore") {
    workingDir(privacyWorkspace)
    // The JVM bridge links all workspace crates. Let Cargo validate every
    // included resource and transitive dependency just like the device build.
    outputs.upToDateWhen { false }
    outputs.file(privacyRustTarget.resolve("debug/" + System.mapLibraryName("nola_app")))
    commandLine("cargo", "build", "--locked", "-p", "nola-app", "--lib",
        "--target-dir", privacyRustTarget)
}
val privacyCmake = tasks.register<Exec>("configureJvmModelPrivacy") {
    dependsOn(privacyCore)
    commandLine("cmake", "-S", file("src/test/cpp"), "-B", privacyTestDir,
        "-DRUST_OUTPUT=" + privacyRustTarget.resolve("debug"), "-DCMAKE_BUILD_TYPE=Release")
}
val privacyAdapter = tasks.register<Exec>("buildJvmModelPrivacyAdapter") {
    dependsOn(privacyCmake)
    commandLine("cmake", "--build", privacyTestDir, "--config", "Release")
}

tasks.withType<Test>().configureEach {
    dependsOn(privacyAdapter)
    systemProperty("nola.test.modelPrivacyLibrary", privacyTestDir.resolve("lib/" + System.mapLibraryName("nola_privacy_test")).absolutePath)
    extensions.configure(JacocoTaskExtension::class.java) {
        isIncludeNoLocationClasses = true
        excludes = listOf("jdk.internal.*")
    }
}

tasks.register<JacocoReport>("jacocoDebugUnitTestReport") {
    dependsOn("testDebugUnitTest")

    reports {
        xml.required.set(true)
        html.required.set(true)
        csv.required.set(false)
    }

    val generatedClasses = listOf(
        "**/R.class",
        "**/R$*.class",
        "**/BuildConfig.*",
        "**/Manifest*.*",
        "**/*Test*.*",
        "**/*_Factory.*",
        "**/*_HiltModules*.*",
        "**/Hilt_*.*"
    )
    classDirectories.setFrom(
        files(
            fileTree(layout.buildDirectory.dir("tmp/kotlin-classes/debug")) { exclude(generatedClasses) },
            fileTree(layout.buildDirectory.dir("intermediates/javac/debug/classes")) { exclude(generatedClasses) }
        )
    )
    sourceDirectories.setFrom(files("src/main/java"))
    executionData.setFrom(
        fileTree(layout.buildDirectory) {
            include("jacoco/testDebugUnitTest.exec")
            include("outputs/unit_test_code_coverage/debugUnitTest/testDebugUnitTest.exec")
        }
    )
}

val debugRustDirectory = layout.buildDirectory.dir("rust/debug").get().asFile

android {
    namespace = "com.nola"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.nola"
        minSdk = 26
        targetSdk = 35
        versionCode = 25
        versionName = "0.1.9"
        val updateDistribution = providers.gradleProperty("nolaDistribution").getOrElse("direct")
        require(updateDistribution in listOf("direct", "store")) { "nolaDistribution must be direct or store" }
        buildConfigField("boolean", "STORE_MANAGED_UPDATES", (updateDistribution == "store").toString())

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"

        ndk {
            abiFilters += nolaAndroidAbis
        }
        val llamaPrebuiltDir = layout.buildDirectory.dir("llama-release").get().asFile
        externalNativeBuild {
            cmake {
                cppFlags += "-std=c++17"
                arguments += "-DANDROID_STL=c++_static"
                arguments += "-DNOLA_LLAMA_PREBUILT_DIR=${llamaPrebuiltDir.absolutePath}"
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
        debug {
            isMinifyEnabled = false
            externalNativeBuild {
                cmake {
                    arguments += "-DNOLA_RUST_DIR=${debugRustDirectory.absolutePath}"
                }
            }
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
        buildConfig = true
        compose = true
    }

    val updateManifest = if (providers.gradleProperty("nolaDistribution").getOrElse("direct") == "store")
        "src/storeUpdate/AndroidManifest.xml" else "src/directUpdate/AndroidManifest.xml"
    sourceSets.getByName("debug").manifest.srcFile(updateManifest)
    sourceSets.getByName("release").manifest.srcFile(updateManifest)

    sourceSets.getByName("main").resources.srcDir(
        rootProject.projectDir.parentFile.parentFile.resolve("shared/localization")
    )

    sourceSets.getByName("main").assets.srcDir(
        rootProject.projectDir.parentFile.parentFile.resolve("apps/ios/SharedPrompts")
    )

    // The notices of other projects whose code is in the app.
    sourceSets.getByName("main").assets.srcDir(
        rootProject.projectDir.parentFile.parentFile.resolve("LICENSES")
    )

    sourceSets.getByName("main").jniLibs.srcDir(
        layout.buildDirectory.dir("llama-release/jniLibs")
    )

    sourceSets.getByName("test").resources.srcDir(
        rootProject.projectDir.parentFile.parentFile.resolve("tests/fixtures")
    )

    externalNativeBuild {
        cmake {
            path = file("src/main/cpp/CMakeLists.txt")
        }
    }
}

composeCompiler {
    enableStrongSkippingMode = true
}

// The transport uses reflection so builds without an embedded SDK remain supported.
val tailcatArchives = fileTree(rootProject.projectDir.parentFile.parentFile.resolve("transport/tailcat/build/android")) {
    include("*.aar")
}
val verifyTailcatBindings by tasks.registering {
    onlyIf("An optional Tailcat AAR is present") { !tailcatArchives.isEmpty }
    inputs.files(tailcatArchives)
    val bindingsDirectory = layout.buildDirectory.dir("intermediates/tailcat-bindings")
    outputs.dir(bindingsDirectory)
    doLast {
        val archives = tailcatArchives.files
        try {
            var hasNativeLibrary = false
            val jars = archives.mapNotNull { archive ->
                ZipFile(archive).use { aar ->
                    hasNativeLibrary = hasNativeLibrary || aar.entries().asSequence()
                        .any { it.name.startsWith("jni/") && it.name.endsWith("/libgojni.so") }
                    val classes = aar.getEntry("classes.jar") ?: return@use null
                    val jar = bindingsDirectory.get().file(archive.nameWithoutExtension + ".jar").asFile
                    jar.parentFile.mkdirs()
                    aar.getInputStream(classes).use { source -> jar.outputStream().use { source.copyTo(it) } }
                    jar.toURI().toURL()
                }
            }
            check(hasNativeLibrary) { "Missing libgojni.so" }
            // Inspect signatures without executing static initializers or loading native code on the build host.
            URLClassLoader(jars.toTypedArray(), ClassLoader.getPlatformClassLoader()).use { loader ->
                val sdk = Class.forName("nolatailcat.Nolatailcat", false, loader)
                val session = Class.forName("nolatailcat.Session", false, loader)
                val string = String::class.java
                fun checkMethod(owner: Class<*>, name: String, result: Class<*>, isStatic: Boolean, vararg args: Class<*>) {
                    val method = owner.getMethod(name, *args)
                    check(method.returnType == result && Modifier.isStatic(method.modifiers) == isStatic) { name }
                }
                checkMethod(sdk, "newSession", session, true)
                checkMethod(sdk, "setAndroidNetworkInterfaces", Void.TYPE, true, string)
                checkMethod(session, "publicKey", string, false)
                checkMethod(session, "connect", string, false, string, string, string, Long::class.javaPrimitiveType!!)
                checkMethod(session, "close", Void.TYPE, false)
            }
        } catch (error: Exception) {
            throw GradleException("Incompatible Android Tailcat AAR. Rebuild the Android binding from transport/tailcat using its pinned gomobile toolchain.", error)
        }
    }
}
tasks.named("preBuild") { dependsOn(verifyTailcatBindings) }

dependencies {
    implementation(libs.lifecycle.process)
    // Generated from the pinned optional Tailcat module; never downloaded by Gradle.
    implementation(tailcatArchives)
    // Compose BOM
    val composeBom = platform(libs.compose.bom)
    implementation(composeBom)
    implementation(libs.compose.material3)
    implementation(libs.compose.ui)
    implementation(libs.compose.ui.graphics)
    implementation(libs.compose.ui.tooling.preview)
    implementation(libs.compose.material.icons)
    implementation(libs.androidx.window)
    debugImplementation(libs.compose.ui.tooling)
    debugImplementation(libs.compose.ui.test.manifest)

    // Hilt
    implementation(libs.hilt.android)
    ksp(libs.hilt.compiler)
    implementation(libs.hilt.navigation.compose)

    // Room
    implementation(libs.room.runtime)
    implementation(libs.room.ktx)
    ksp(libs.room.compiler)

    // Ktor
    implementation(libs.ktor.client.core)
    implementation(libs.ktor.client.cio)
    implementation(libs.ktor.client.content.negotiation)
    implementation(libs.ktor.serialization.json)
    implementation(libs.ktor.client.logging)

    // DataStore
    implementation(libs.datastore.preferences)

    // Lifecycle
    implementation(libs.lifecycle.viewmodel.compose)
    implementation(libs.lifecycle.runtime.compose)

    // Navigation
    implementation(libs.navigation.compose)

    // Activity
    implementation(libs.activity.compose)
    implementation(libs.camera.camera2)
    implementation(libs.camera.lifecycle)
    implementation(libs.camera.view)
    implementation(libs.guava.android)
    implementation(libs.zxing.core)

    // Core
    implementation(libs.core.ktx)

    // Markdown rendering
    implementation(libs.markwon.core)
    implementation(libs.markwon.ext.tables)
    implementation(libs.markwon.ext.latex)
    implementation(libs.markwon.ext.strikethrough)
    implementation(libs.markwon.ext.tasklist)
    implementation(libs.markwon.inline.parser)

    // Local PDF text extraction for chat attachments
    implementation("com.tom-roush:pdfbox-android:2.0.27.0")

    // Health Connect
    implementation(libs.health.connect.client)

    // Coroutines
    implementation(libs.coroutines.core)
    implementation(libs.coroutines.android)

    // WorkManager
    implementation(libs.work.runtime)
    implementation(libs.work.hilt)
    ksp(libs.work.hilt.compiler)

    // Third-party auth dependencies are disabled; login uses email/password only.
    // implementation(libs.credentials)
    // implementation(libs.credentials.play.services.auth)
    // implementation(libs.googleid)
    // implementation(libs.browser)

    // Testing
    testImplementation(libs.junit)
    testImplementation(kotlin("test-junit"))
    testImplementation(libs.coroutines.test)
    testImplementation("io.ktor:ktor-client-mock:2.3.12")
    androidTestImplementation(composeBom)
    androidTestImplementation(libs.compose.ui.test)
    androidTestImplementation(libs.coroutines.test)
    androidTestImplementation(libs.room.testing)
}

fun registerRustBuild(taskName: String, outputDir: File, debugAbi: String? = null) = tasks.register<Exec>(taskName) {
    val repoRoot = rootProject.projectDir.parentFile.parentFile
    workingDir(repoRoot)
    commandLine("bash", "scripts/build_android_core.sh", outputDir.absolutePath)
    if (debugAbi != null) {
        environment("NOLA_ANDROID_ABIS", debugAbi)
        environment("NOLA_ANDROID_CARGO_PROFILE", System.getenv("NOLA_ANDROID_CARGO_PROFILE")?.ifBlank { null } ?: "dev")
    }
    // Cargo tracks include_str!/include_bytes!, build scripts, toolchains and
    // environment inputs. A second Gradle source whitelist can silently skip
    // changed embedded resources. Always ask Cargo; it keeps compilation fresh.
    outputs.upToDateWhen { false }
    outputs.dir(if (debugAbi == null) outputDir else outputDir.resolve(debugAbi))
}

val buildRustCore = registerRustBuild("buildRustCore", file("src/main/cpp/rust"))
// Android Studio requests one ABI when running on a device. Only schedule its
// native archive, and keep debug output out of the release linker's search path.
val debugRustBuilds = nolaAndroidAbis.associate { abi ->
    "configureCMakeDebug[$abi]" to registerRustBuild("buildRustCoreDebug[$abi]", debugRustDirectory, abi)
}

val fetchLlamaAndroidRelease by tasks.registering(org.gradle.api.tasks.Exec::class) {
    val repoRoot = rootProject.projectDir.parentFile.parentFile
    val outputDir = layout.buildDirectory.dir("llama-release").get().asFile
    workingDir(repoRoot)
    val fetchScript = repoRoot.resolve("scripts/fetch_android_llama_release.sh")
    inputs.file(fetchScript)
    commandLine("bash", fetchScript.absolutePath, outputDir.absolutePath)
    outputs.dir(outputDir)
}

tasks.configureEach {
    if (name.startsWith("configureCMake")) {
        dependsOn(fetchLlamaAndroidRelease)
        if (name != "configureCMakeDebug") {
            dependsOn(debugRustBuilds[name] ?: buildRustCore)
        }
    }
    if (name.startsWith("merge") && name.endsWith("JniLibFolders")) {
        dependsOn(fetchLlamaAndroidRelease)
    }
}

// Verify update install permission matches the selected distribution channel:
// direct builds must merge REQUEST_INSTALL_PACKAGES; store builds must never acquire it.
tasks.configureEach {
    if (name.startsWith("process") && name.endsWith("MainManifest")) {
        val distribution = providers.gradleProperty("nolaDistribution").getOrElse("direct")
        doLast {
            val manifests = outputs.files.asFileTree.matching { include("**/AndroidManifest.xml") }.files
            check(manifests.isNotEmpty()) { "Update permission audit found no merged manifest" }
            val parser = DocumentBuilderFactory.newInstance().apply { isNamespaceAware = true }.newDocumentBuilder()
            manifests.forEach { manifest ->
                val permissions = parser.parse(manifest).getElementsByTagName("uses-permission")
                val allowsInstallation = (0 until permissions.length).any { index ->
                    permissions.item(index).attributes
                        .getNamedItemNS("http://schemas.android.com/apk/res/android", "name")?.nodeValue ==
                        "android.permission.REQUEST_INSTALL_PACKAGES"
                }
                check(allowsInstallation == (distribution != "store")) {
                    "APK installation permission does not match the $distribution distribution in ${manifest.name}"
                }
            }
        }
    }
}
