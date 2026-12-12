import javax.inject.Inject

plugins {
    alias(libs.plugins.android.library)
}

val rustRoot: Directory = rootProject.layout.projectDirectory.dir("rust")
val sharedCrateDir: Directory = rootProject.layout.projectDirectory.dir("../../crates/aerotab-shared")
val androidScript: RegularFile = rootProject.layout.projectDirectory.file("scripts/cargo-android.sh")
val ffiCrate = "aerotab-mobile-ffi"

val rustSources = files(
    rustRoot.asFileTree.matching {
        include("Cargo.toml", "Cargo.lock", "crates/**")
        exclude("**/target/**")
    },
    sharedCrateDir.asFileTree.matching {
        include("Cargo.toml", "src/**")
    },
)

abstract class CargoAndroidTask @Inject constructor(
    private val exec: ExecOperations,
) : DefaultTask() {
    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val sources: ConfigurableFileCollection

    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val script: RegularFileProperty

    @get:Input abstract val crate: Property<String>
    @get:Input abstract val profile: Property<String>
    @get:Input abstract val abis: ListProperty<String>
    @get:Input abstract val ndkDir: Property<String>

    @get:OutputDirectory abstract val outputDir: DirectoryProperty

    @TaskAction
    fun build() {
        val out = outputDir.get().asFile
        out.deleteRecursively()
        out.mkdirs()
        for (abi in abis.get()) {
            exec.exec {
                commandLine(
                    script.get().asFile.absolutePath,
                    abi,
                    profile.get(),
                    crate.get(),
                    out.absolutePath,
                )
                environment("ANDROID_NDK_HOME", ndkDir.get())
            }
        }
    }
}

abstract class UniffiBindgenTask @Inject constructor(
    private val exec: ExecOperations,
) : DefaultTask() {
    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val sources: ConfigurableFileCollection

    @get:Internal abstract val rustDir: DirectoryProperty
    @get:Input abstract val crate: Property<String>

    @get:OutputDirectory abstract val outputDir: DirectoryProperty

    @TaskAction
    fun generate() {
        val root = rustDir.get().asFile
        val out = outputDir.get().asFile
        out.deleteRecursively()
        out.mkdirs()
        val cargoPath = listOf(System.getenv("PATH"), "${System.getProperty("user.home")}/.cargo/bin")
            .filterNotNull()
            .joinToString(File.pathSeparator)
        exec.exec {
            workingDir = root
            environment("PATH", cargoPath)
            commandLine("cargo", "build", "-p", crate.get())
        }
        val lib = crate.get().replace('-', '_')
        val os = System.getProperty("os.name").lowercase()
        val file = when {
            os.contains("mac") -> "lib$lib.dylib"
            os.contains("win") -> "$lib.dll"
            else -> "lib$lib.so"
        }
        exec.exec {
            workingDir = root
            environment("PATH", cargoPath)
            commandLine(
                "cargo", "run", "-q", "-p", "uniffi-bindgen", "--",
                "generate", "--library", "target/debug/$file",
                "--language", "kotlin", "--no-format",
                "--out-dir", out.absolutePath,
            )
        }
    }
}

android {
    namespace = "com.aerotab.mobile.core"
    compileSdk {
        version = release(37) {
            minorApiLevel = 1
        }
    }
    ndkVersion = libs.versions.ndk.get()

    defaultConfig {
        minSdk = 26
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

val cargoAndroid = tasks.register<CargoAndroidTask>("cargoBuildAndroid") {
    sources.from(rustSources)
    script.set(androidScript)
    crate.set(ffiCrate)
    profile.set(providers.gradleProperty("aerotab.rustProfile").orElse("release"))
    abis.set(
        providers.gradleProperty("aerotab.abis").orElse("arm64-v8a,x86_64")
            .map { it.split(',').map(String::trim).filter(String::isNotEmpty) },
    )
    ndkDir.set(androidComponents.sdkComponents.ndkDirectory.map { it.asFile.absolutePath })
    outputDir.set(layout.buildDirectory.dir("rust/jniLibs"))
}

val uniffiBindgen = tasks.register<UniffiBindgenTask>("uniffiBindgen") {
    sources.from(rustSources)
    rustDir.set(rustRoot)
    crate.set(ffiCrate)
    outputDir.set(layout.buildDirectory.dir("generated/uniffi/kotlin"))
}

androidComponents {
    onVariants { variant ->
        variant.sources.jniLibs?.addGeneratedSourceDirectory(cargoAndroid, CargoAndroidTask::outputDir)
        variant.sources.kotlin?.addGeneratedSourceDirectory(uniffiBindgen, UniffiBindgenTask::outputDir)
    }
}

dependencies {
    api("${libs.jna.get()}@aar")
    api(libs.kotlinx.coroutines.android)
    testImplementation(libs.junit)
}
