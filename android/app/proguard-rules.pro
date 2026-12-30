# Keep LittleChrome Rust JNI bridge methods and signatures intact under R8
-keep class com.littlechrome.browser.engine.LittleChromeNative { *; }

# Keep WebView @JavascriptInterface bridges and methods intact under R8
-keepattributes JavascriptInterface,AnnotationDefault
-keepclassmembers class * {
    @android.webkit.JavascriptInterface <methods>;
}
-keep class com.littlechrome.browser.engine.VaultWebBridge { *; }
-keep class com.littlechrome.browser.engine.WebViewTranslator$TranslatorBridge { *; }
-keep class com.littlechrome.browser.engine.WebViewDownloadHelper$DownloadJsBridge { *; }

# Keep Custom Tabs service and routing activities intact under R8
-keep class com.littlechrome.browser.engine.LittleChromeCustomTabsService { *; }
-keep class com.littlechrome.browser.IntentRouterActivity { *; }
-keep class com.littlechrome.browser.CustomTabActivity { *; }
