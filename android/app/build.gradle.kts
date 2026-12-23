plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// A versão mora só no Cargo.toml da raiz.
val versao = Regex("""(?m)^version = "(\d+)\.(\d+)\.(\d+)"""").find(rootProject.file("../Cargo.toml").readText())!!.groupValues.drop(1).map { it.toInt() }

android {
    namespace = "dev.eliaxzen.nexus"
    compileSdk = 35
    ndkVersion = "27.2.12479018"
    defaultConfig {
        applicationId = "dev.eliaxzen.nexus"
        minSdk = 26
        targetSdk = 35
        versionName = versao.joinToString(".")
        versionCode = versao[0] * 1_000_000 + versao[1] * 1_000 + versao[2]
        ndk { abiFilters += (findProperty("abi") ?: "arm64-v8a").toString() } // -Pabi=x86_64: emulador
    }
    // Atualizar por cima exige a mesma chave em todo lançamento.
    val chave = System.getenv("NEXUS_KEYSTORE")
    if (chave != null) signingConfigs.create("lancamento") {
        storeFile = file(chave)
        storePassword = System.getenv("NEXUS_KEYSTORE_PASSWORD")
        keyAlias = "nexus"
        keyPassword = System.getenv("NEXUS_KEYSTORE_PASSWORD")
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            proguardFiles("proguard.pro")
            signingConfig = signingConfigs.findByName("lancamento") ?: signingConfigs.getByName("debug")
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    packaging { jniLibs { useLegacyPackaging = true } } // comprime: download bem menor
    lint { checkReleaseBuilds = false }
}
