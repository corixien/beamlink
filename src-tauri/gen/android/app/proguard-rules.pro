# Add project specific ProGuard rules here.
# You can control the set of applied configuration files using the
# proguardFiles setting in build.gradle.
#
# For more details, see
#   http://developer.android.com/guide/developing/tools/proguard.html

# If your project uses WebView with JS, uncomment the following
# and specify the fully qualified class name to the JavaScript interface
# class:
#-keepclassmembers class fqcn.of.javascript.interface.for.webview {
#   public *;
#}

# Uncomment this to preserve the line number information for
# debugging stack traces.
#-keepattributes SourceFile,LineNumberTable

# If you keep the line number information, uncomment this to
# hide the original source file name.
#-renamesourcefileattribute SourceFile
# BeamLink: Methoden der JS-Brücke ruft nur die WebView auf, R8 darf sie nicht entfernen.
-keepclassmembers class dev.beamlink.app.MainActivity$Bridge {
    @android.webkit.JavascriptInterface <methods>;
}
-keepattributes JavascriptInterface

# QR-Scanner (tauri-plugin-barcode-scanner): CameraX und ML Kit finden Teile per
# Reflection bzw. über Manifest-Einträge; ohne diese Regeln stürzt der Scan im
# Release-Build ab (NullPointerException in umbenannten Klassen).
-keep class app.tauri.** { *; }
-keep @app.tauri.annotation.InvokeArg class * { *; }
-keep class com.google.mlkit.** { *; }
-keep class com.google.android.gms.internal.mlkit_vision_** { *; }
-keep class com.google.android.gms.common.** { *; }
-keep class com.google.firebase.components.** { *; }
-keep class androidx.camera.** { *; }
-dontwarn com.google.mlkit.**
