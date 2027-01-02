// Top-level build file. Kotlin support is built into AGP 9; the Compose
// compiler Gradle plugin is the only Kotlin-family plugin we apply explicitly.
plugins {
    alias(libs.plugins.android.application) apply false
    alias(libs.plugins.kotlin.compose) apply false
}
