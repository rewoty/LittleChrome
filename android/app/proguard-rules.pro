# Keep GeckoView JNI callbacks and delegates intact
-keep class org.mozilla.gecko.** { *; }
-keep class org.mozilla.geckoview.** { *; }
-dontwarn org.mozilla.gecko.**
-dontwarn org.mozilla.geckoview.**

# Keep LittleChrome Rust JNI bridge methods and signatures intact under R8
-keep class com.littlechrome.browser.engine.LittleChromeNative { *; }
