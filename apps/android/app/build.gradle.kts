plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

android {
    namespace = "dev.valentinvera.plintel"
    compileSdk = 36

    defaultConfig {
        applicationId = "dev.valentinvera.plintel"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"

        // Only package JNA for ABIs built by tools/build-android-core.sh.
        ndk {
            val requestedAbi = providers.gradleProperty("plintelAbi").orNull
            val available = listOf("arm64-v8a", "x86_64").filter { abi ->
                file("src/main/jniLibs/$abi/libplintel_mobile.so").isFile
            }
            if (requestedAbi == null || requestedAbi == "all") {
                abiFilters += available
            } else {
                require(requestedAbi in available) { "Build android-core for $requestedAbi first" }
                abiFilters += requestedAbi
            }
        }

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
    }

    lint {
        abortOnError = true
        warningsAsErrors = false
    }
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.androidx.lifecycle.viewmodel.ktx)
    implementation(libs.androidx.lifecycle.runtime.compose)

    // The Android AAR supplies libjnidispatch.so for the UniFFI bindings.
    implementation(variantOf(libs.jna) { artifactType("aar") })

    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.ui.tooling.preview)
    implementation(libs.androidx.compose.material3)
    implementation(libs.androidx.compose.material.icons.core)
    implementation(libs.kotlinx.coroutines.android)

    debugImplementation(libs.androidx.compose.ui.tooling)

    testImplementation(libs.junit)
    testImplementation(libs.kotlinx.coroutines.test)
}
