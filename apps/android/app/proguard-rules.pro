# Plintel-specific ProGuard/R8 rules.
# The debug build is the deliverable; release keeps default rules for now.
#
# The UniFFI-generated bindings use JNA and reflection over the native library;
# keep the generated package and JNA structures intact if minification is ever
# enabled for release.
#-keep class uniffi.plintel_mobile.** { *; }
#-dontwarn com.sun.jna.**
