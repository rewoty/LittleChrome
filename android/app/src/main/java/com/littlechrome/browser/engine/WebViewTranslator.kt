package com.littlechrome.browser.engine

import android.os.Handler
import android.os.Looper
import android.webkit.JavascriptInterface
import android.webkit.WebView
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import java.nio.charset.StandardCharsets
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/**
 * Lazy on-demand JS + Rust full-page translator for `android.webkit.WebView`.
 * Replaces the heavy GeckoView WebExtension (`0 MB` idle overhead until triggered).
 */
class WebViewTranslator(
    private val settings: BrowserSettings,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val mainHandler = Handler(Looper.getMainLooper())
    private val kotlinLruCache = LinkedHashMap<String, String>(256, 0.75f, true)
    private val cacheLock = Any()

    fun isExcludedHost(url: String): Boolean {
        val host = UrlHelper.extractHost(url).lowercase()
        if (host.isEmpty()) return false
        return AUTO_TRANSLATE_EXCLUDED_HOSTS.any { excluded ->
            host == excluded || host.endsWith(".$excluded")
        }
    }

    fun isPredominantlyCyrillic(text: String): Boolean {
        var cyr = 0
        var letters = 0
        for (ch in text) {
            when {
                ch in '\u0400'..'\u04FF' -> {
                    cyr++
                    letters++
                }
                ch.isLetter() -> letters++
            }
        }
        return letters >= 12 && cyr * 2 >= letters
    }

    fun maybeAutoTranslate(webView: WebView, tabUrl: String, tabTitle: String) {
        val st = settings.current
        if (!st.autoTranslateEnabled) return
        if (UrlHelper.isHomeUrl(tabUrl) || UrlHelper.isPdfUrl(tabUrl, tabTitle)) return
        if (isExcludedHost(tabUrl)) return
        val targetLang = st.translateTargetLang.lowercase()
        if ((targetLang == "ru" || targetLang == "uk" || targetLang == "be") &&
            isPredominantlyCyrillic(tabTitle)
        ) {
            return
        }
        triggerTranslate(webView, targetLang, force = false)
    }

    fun triggerTranslate(
        webView: WebView,
        targetLang: String = settings.current.translateTargetLang,
        force: Boolean = true,
    ) {
        val safeLang = JSONObject.quote(targetLang.ifBlank { "ru" })
        val js = """
            $COLLECTOR_RUNTIME_JS
            window.__lcRunTranslate && window.__lcRunTranslate($safeLang, ${if (force) "true" else "false"});
        """.trimIndent()
        mainHandler.post {
            runCatching { webView.evaluateJavascript(js, null) }
        }
    }

    fun restoreOriginal(webView: WebView) {
        mainHandler.post {
            runCatching {
                webView.evaluateJavascript("window.__lcRestoreOriginal && window.__lcRestoreOriginal();", null)
            }
        }
    }

    fun createBridge(
        webViewProvider: () -> WebView?,
    ): TranslatorBridge = TranslatorBridge(webViewProvider)

    inner class TranslatorBridge(
        private val webViewProvider: () -> WebView?,
    ) {
        @JavascriptInterface
        fun needsTranslation(sampleText: String?, targetLang: String?): Boolean {
            val sample = sampleText.orEmpty()
            val target = targetLang.orEmpty().ifBlank { "ru" }
            LittleChromeNative.needsTranslation(sample, target)?.let { return it }
            return fallbackNeedsTranslation(sample, target)
        }

        @JavascriptInterface
        fun translateBatch(gen: Int, batchId: Int, targetLang: String?, textsJson: String?) {
            val lang = targetLang.orEmpty().ifBlank { "ru" }
            val json = textsJson ?: return
            scope.launch {
                val translatedArrJson = executeTranslateBatch(lang, json) ?: return@launch
                val quotedResult = JSONObject.quote(translatedArrJson)
                val quotedLang = JSONObject.quote(lang)
                mainHandler.post {
                    val wv = webViewProvider() ?: return@post
                    runCatching {
                        wv.evaluateJavascript(
                            "window.__lcApplyBatchResult && window.__lcApplyBatchResult($gen, $batchId, $quotedResult, $quotedLang);",
                            null,
                        )
                    }
                }
            }
        }
    }

    private suspend fun executeTranslateBatch(targetLang: String, textsJson: String): String? {
        val texts = runCatching {
            val arr = JSONArray(textsJson)
            List(arr.length()) { i -> arr.optString(i, "") }
        }.getOrNull() ?: return null
        if (texts.isEmpty()) return "[]"

        val result = arrayOfNulls<String>(texts.size)
        val chunks = ArrayList<PlanChunk>()

        val nativePlanStr = LittleChromeNative.translatePlanBatch(textsJson, targetLang)
        var usedNativePlan = false
        if (!nativePlanStr.isNullOrEmpty()) {
            runCatching {
                val planObj = JSONObject(nativePlanStr)
                val resolvedArr = planObj.optJSONArray("resolved")
                val chunksArr = planObj.optJSONArray("chunks")
                if (resolvedArr != null && resolvedArr.length() == texts.size && chunksArr != null) {
                    for (i in 0 until resolvedArr.length()) {
                        if (!resolvedArr.isNull(i)) {
                            result[i] = resolvedArr.optString(i, "")
                        }
                    }
                    for (c in 0 until chunksArr.length()) {
                        val chunkItemsArr = chunksArr.optJSONArray(c) ?: continue
                        val items = ArrayList<PlanItem>(chunkItemsArr.length())
                        for (j in 0 until chunkItemsArr.length()) {
                            val obj = chunkItemsArr.optJSONObject(j) ?: continue
                            val text = obj.optString("text", "")
                            val indices = ArrayList<Int>()
                            val idxArr = obj.optJSONArray("indices")
                            if (idxArr != null) {
                                for (k in 0 until idxArr.length()) {
                                    indices.add(idxArr.optInt(k))
                                }
                            } else if (obj.has("idx")) {
                                indices.add(obj.optInt("idx"))
                            }
                            if (text.isNotEmpty() && indices.isNotEmpty()) {
                                items.add(PlanItem(indices, text))
                            }
                        }
                        if (items.isNotEmpty()) {
                            chunks.add(PlanChunk(items))
                        }
                    }
                    usedNativePlan = true
                }
            }
        }

        if (!usedNativePlan) {
            val misses = ArrayList<PlanItem>()
            val missByText = HashMap<String, Int>()
            for (i in texts.indices) {
                val t = texts[i]
                val cached = synchronized(cacheLock) { kotlinLruCache["$targetLang|$t"] }
                if (cached != null) {
                    result[i] = cached
                } else {
                    val existingIdx = missByText[t]
                    if (existingIdx != null) {
                        misses[existingIdx].indices.add(i)
                    } else {
                        missByText[t] = misses.size
                        misses.add(PlanItem(mutableListOf(i), t))
                    }
                }
            }
            var cur = ArrayList<PlanItem>()
            var curLen = 0
            for (item in misses) {
                if (cur.size >= 25 || (cur.isNotEmpty() && curLen + item.text.length > 2400)) {
                    chunks.add(PlanChunk(cur))
                    cur = ArrayList()
                    curLen = 0
                }
                cur.add(item)
                curLen += item.text.length
            }
            if (cur.isNotEmpty()) chunks.add(PlanChunk(cur))
        }

        if (chunks.isEmpty()) {
            return JSONArray(result.toList()).toString()
        }

        val newlyTranslatedPairs = ConcurrentHashMap<String, String>()
        val cursor = AtomicInteger(0)
        val workerCount = minOf(4, chunks.size)

        coroutineScope {
            val jobs = (0 until workerCount).map {
                async(Dispatchers.IO) {
                    while (true) {
                        val idx = cursor.getAndIncrement()
                        if (idx >= chunks.size) break
                        val chunk = chunks[idx]
                        var parsed = fetchTranslateChunk(chunk.items, targetLang)
                        if (parsed == null && chunk.items.size > 1) {
                            val mid = (chunk.items.size + 1) / 2
                            val left = fetchTranslateChunk(chunk.items.subList(0, mid), targetLang)
                                ?: List(mid) { null }
                            val right = fetchTranslateChunk(chunk.items.subList(mid, chunk.items.size), targetLang)
                                ?: List(chunk.items.size - mid) { null }
                            parsed = left + right
                        }
                        if (parsed != null) {
                            for (j in chunk.items.indices) {
                                val tr = parsed.getOrNull(j)
                                if (!tr.isNullOrEmpty()) {
                                    val item = chunk.items[j]
                                    for (origIdx in item.indices) {
                                        if (origIdx in result.indices) {
                                            result[origIdx] = tr
                                        }
                                    }
                                    newlyTranslatedPairs[item.text] = tr
                                    synchronized(cacheLock) {
                                        if (kotlinLruCache.size >= 500) {
                                            val firstKey = kotlinLruCache.keys.firstOrNull()
                                            if (firstKey != null) kotlinLruCache.remove(firstKey)
                                        }
                                        kotlinLruCache["$targetLang|${item.text}"] = tr
                                    }
                                }
                            }
                        }
                    }
                }
            }
            jobs.awaitAll()
        }

        if (newlyTranslatedPairs.isNotEmpty() && LittleChromeNative.isLoaded) {
            val pairsArr = JSONArray()
            for ((src, dst) in newlyTranslatedPairs) {
                pairsArr.put(JSONArray().put(src).put(dst))
            }
            LittleChromeNative.translateCommitBatch(targetLang, pairsArr.toString())
        }

        val outArr = JSONArray()
        for (v in result) {
            if (v != null) outArr.put(v) else outArr.put(JSONObject.NULL)
        }
        return outArr.toString()
    }

    private fun fetchTranslateChunk(items: List<PlanItem>, targetLang: String): List<String?>? {
        if (items.isEmpty()) return emptyList()
        var conn: HttpURLConnection? = null
        return try {
            val formBody = items.joinToString("&") { item ->
                "q=" + URLEncoder.encode(item.text, StandardCharsets.UTF_8.name())
            }
            val encLang = URLEncoder.encode(targetLang, StandardCharsets.UTF_8.name())
            val url = URL("https://clients5.google.com/translate_a/t?client=dict-chrome-ex&sl=auto&tl=$encLang")
            conn = (url.openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                connectTimeout = 8_000
                readTimeout = 12_000
                doOutput = true
                setRequestProperty("Content-Type", "application/x-www-form-urlencoded; charset=utf-8")
                setRequestProperty(
                    "User-Agent",
                    "Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36",
                )
            }
            val bytes = formBody.toByteArray(StandardCharsets.UTF_8)
            conn.setFixedLengthStreamingMode(bytes.size)
            conn.outputStream.use { it.write(bytes) }

            if (conn.responseCode !in 200..299) return null
            val rawJson = conn.inputStream.bufferedReader(StandardCharsets.UTF_8).use { it.readText() }
            parseClients5(rawJson, items.size)
        } catch (_: Throwable) {
            null
        } finally {
            runCatching { conn?.disconnect() }
        }
    }

    private fun parseClients5(rawJson: String, expectedLen: Int): List<String?>? {
        val nativeParsed = LittleChromeNative.translateParseClients5(rawJson, expectedLen)
        if (!nativeParsed.isNullOrEmpty()) {
            val parsed = runCatching {
                val arr = JSONArray(nativeParsed)
                List(arr.length()) { i -> if (arr.isNull(i)) null else arr.optString(i, "") }
            }.getOrNull()
            if (parsed != null) return parsed
        }
        return runCatching {
            val arr = JSONArray(rawJson)
            if (expectedLen == 1) {
                val first = arr.opt(0)
                when (first) {
                    is String -> listOf(first)
                    is JSONArray -> listOf(first.optString(0, "").takeIf { it.isNotEmpty() })
                    else -> null
                }
            } else {
                List(expectedLen) { j ->
                    when (val entry = arr.opt(j)) {
                        is JSONArray -> entry.optString(0, "").takeIf { it.isNotEmpty() }
                        is String -> entry.takeIf { it.isNotEmpty() }
                        else -> null
                    }
                }
            }
        }.getOrNull()
    }

    private fun fallbackNeedsTranslation(sample: String, targetLang: String): Boolean {
        var cyr = 0
        var lat = 0
        var cjk = 0
        var total = 0
        val limit = minOf(sample.length, 3000)
        for (i in 0 until limit) {
            val c = sample[i].code
            when {
                c in 0x0400..0x04FF -> { cyr++; total++ }
                (c in 65..90) || (c in 97..122) || (c in 0x00C0..0x024F) -> { lat++; total++ }
                (c in 0x3040..0x9FFF) || (c in 0xAC00..0xD7AF) -> { cjk++; total++ }
            }
        }
        if (total < 24) return false
        return when (targetLang.lowercase()) {
            "ru", "uk", "be" -> (cyr.toDouble() / total) < 0.42 && ((lat + cjk).toDouble() / total) >= 0.35
            "en" -> (lat.toDouble() / total) < 0.55
            else -> true
        }
    }

    private data class PlanItem(val indices: MutableList<Int>, val text: String)
    private data class PlanChunk(val items: List<PlanItem>)

    companion object {
        const val JS_BRIDGE_NAME = "__lcTranslateBridge"

        private val AUTO_TRANSLATE_EXCLUDED_HOSTS = listOf(
            "spotify.com",
            "music.youtube.com",
            "soundcloud.com",
            "music.apple.com",
            "deezer.com",
            "tidal.com",
            "music.yandex.ru",
        )

        private val COLLECTOR_RUNTIME_JS = """
            (function() {
              if (window.top !== window) return;
              if (window.__lcTranslatorReady) return;
              window.__lcTranslatorReady = true;
              var SKIP_TAGS = {
                SCRIPT: 1, STYLE: 1, NOSCRIPT: 1, CODE: 1, PRE: 1, KBD: 1, SAMP: 1, VAR: 1,
                TEXTAREA: 1, SVG: 1, MATH: 1, CANVAS: 1, IFRAME: 1, OBJECT: 1, EMBED: 1, TEMPLATE: 1
              };
              var LETTER_RE = /[A-Za-z\u00C0-\u024F\u0400-\u04FF\u3040-\u9FFF\uAC00-\uD7AF]/;
              var textOriginals = new WeakMap();
              var translatedTexts = new WeakSet();
              var attrOriginals = new WeakMap();
              var translatedAttrs = new WeakMap();
              var trackedTextNodes = [];
              var trackedAttrEls = [];
              var pendingBatches = new Map();
              var batchSeq = 0;
              var translateGen = 0;
              var originalTitle = null;
              var isTranslated = false;
              var pillEl = null;

              function isExcluded(el) {
                if (!el || el.nodeType !== 1) return true;
                if (SKIP_TAGS[el.tagName]) return true;
                if (el.id === 'lc-translate-pill') return true;
                if (el.isContentEditable) return true;
                if (el.getAttribute && el.getAttribute('translate') === 'no') return true;
                if (el.classList && el.classList.contains('notranslate')) return true;
                return false;
              }
              function isTranslatable(s) {
                if (!s) return false;
                var t = s.trim();
                if (!t || t.length > 3500) return false;
                if (!LETTER_RE.test(t)) return false;
                if (/^(https?:\/\/|www\.|mailto:|[\w.+-]+@[\w.-]+\.[a-z]{2,})/i.test(t)) return false;
                return true;
              }
              function sampleText(maxChars) {
                if (!document.body) return '';
                var parts = [], len = 0, stack = [document.body];
                while (stack.length > 0 && len < maxChars) {
                  var cur = stack.pop();
                  if (!cur) continue;
                  if (cur.nodeType === 3) {
                    var v = cur.nodeValue;
                    if (v && v.trim()) { parts.push(v); len += v.length + 1; }
                  } else if (cur.nodeType === 1 && !SKIP_TAGS[cur.tagName]) {
                    var ch = cur.childNodes;
                    for (var i = ch.length - 1; i >= 0; i--) stack.push(ch[i]);
                  }
                }
                return parts.join(' ').slice(0, maxChars);
              }
              function collectTargets(root, outVis, outOff, vh) {
                if (!root || (root.nodeType === 1 && isExcluded(root))) return;
                var stack = [root];
                while (stack.length > 0) {
                  var cur = stack.pop();
                  if (!cur) continue;
                  if (cur.nodeType === 3) {
                    if (translatedTexts.has(cur)) continue;
                    var parent = cur.parentElement;
                    if (!parent || isExcluded(parent)) continue;
                    var raw = cur.nodeValue;
                    if (!isTranslatable(raw)) continue;
                    var rect = parent.getBoundingClientRect();
                    var item = { kind: 'text', node: cur, raw: raw, trimmed: raw.trim() };
                    if ((rect.width > 0 || rect.height > 0) && rect.bottom >= -150 && rect.top <= vh + 300) {
                      outVis.push(item);
                    } else {
                      outOff.push(item);
                    }
                    continue;
                  }
                  if (cur.nodeType === 1) {
                    if (isExcluded(cur)) continue;
                    var attrs = [];
                    if (cur.hasAttribute('placeholder')) attrs.push('placeholder');
                    if (cur.hasAttribute('title')) attrs.push('title');
                    if (cur.tagName === 'INPUT' && /^(button|submit|reset)$/i.test(cur.getAttribute('type') || '') && cur.hasAttribute('value')) {
                      attrs.push('value');
                    }
                    if (attrs.length > 0) {
                      var done = translatedAttrs.get(cur);
                      var rect2 = cur.getBoundingClientRect();
                      var inView = (rect2.width > 0 || rect2.height > 0) && rect2.bottom >= -150 && rect2.top <= vh + 300;
                      for (var a = 0; a < attrs.length; a++) {
                        var attr = attrs[a];
                        if (done && done.has(attr)) continue;
                        var rv = cur.getAttribute(attr);
                        if (!isTranslatable(rv)) continue;
                        (inView ? outVis : outOff).push({ kind: 'attr', el: cur, attr: attr, raw: rv, trimmed: rv.trim() });
                      }
                    }
                    if (cur.shadowRoot) stack.push(cur.shadowRoot);
                  }
                  var ch2 = cur.childNodes;
                  if (ch2 && ch2.length) {
                    for (var i = ch2.length - 1; i >= 0; i--) stack.push(ch2[i]);
                  }
                }
              }
              function showPill(lang) {
                if (pillEl && pillEl.isConnected) {
                  var sp = pillEl.querySelector('span');
                  if (sp) sp.textContent = 'Переведено (' + lang.toUpperCase() + ')';
                  return;
                }
                pillEl = document.createElement('div');
                pillEl.id = 'lc-translate-pill';
                pillEl.className = 'notranslate';
                pillEl.setAttribute('translate', 'no');
                pillEl.style.cssText = 'position:fixed;right:12px;bottom:14px;z-index:2147483647;display:flex;align-items:center;gap:8px;background:#292a2d;color:#e8eaed;border:1px solid #3c4043;border-radius:20px;padding:6px 12px;font:500 12px/1.2 system-ui,-apple-system,sans-serif;box-shadow:0 4px 14px rgba(0,0,0,.38);';
                var label = document.createElement('span');
                label.textContent = 'Переведено (' + lang.toUpperCase() + ')';
                var btnOrig = document.createElement('button');
                btnOrig.textContent = 'Оригинал';
                btnOrig.style.cssText = 'background:#8ab4f8;color:#062e6f;border:none;border-radius:12px;padding:3px 9px;font:600 11px system-ui;cursor:pointer;';
                btnOrig.onclick = function() { window.__lcRestoreOriginal(); };
                var btnClose = document.createElement('button');
                btnClose.textContent = '×';
                btnClose.style.cssText = 'background:transparent;color:#9aa0a6;border:none;font-size:15px;line-height:1;padding:0 2px;cursor:pointer;';
                btnClose.onclick = function() { if (pillEl) pillEl.remove(); };
                pillEl.append(label, btnOrig, btnClose);
                document.documentElement.appendChild(pillEl);
              }
              function sendChunk(items, targetLang, gen) {
                if (!items.length || !window.__lcTranslateBridge) return;
                var unique = [], map = new Map(), pending = [];
                for (var i = 0; i < items.length; i++) {
                  var it = items[i];
                  var idx = map.get(it.trimmed);
                  if (idx === undefined) {
                    idx = unique.length;
                    map.set(it.trimmed, idx);
                    unique.push(it.trimmed);
                  }
                  pending.push({ item: it, qIdx: idx });
                }
                if (!unique.length) return;
                var id = ++batchSeq;
                pendingBatches.set(id, pending);
                window.__lcTranslateBridge.translateBatch(gen, id, targetLang, JSON.stringify(unique));
              }
              window.__lcApplyBatchResult = function(gen, batchId, translatedJson, targetLang) {
                var pending = pendingBatches.get(batchId);
                pendingBatches.delete(batchId);
                if (!pending || gen !== translateGen) return;
                var arr;
                try { arr = JSON.parse(translatedJson); } catch (_) { return; }
                if (!Array.isArray(arr)) return;
                for (var i = 0; i < pending.length; i++) {
                  var entry = pending[i];
                  var tr = arr[entry.qIdx];
                  if (typeof tr !== 'string' || !tr.length) continue;
                  var it = entry.item;
                  if (it.kind === 'title') {
                    if (originalTitle === null) originalTitle = document.title;
                    document.title = tr;
                  } else if (it.kind === 'text') {
                    if (!it.node.isConnected) continue;
                    if (!textOriginals.has(it.node)) {
                      textOriginals.set(it.node, it.raw);
                      trackedTextNodes.push(it.node);
                    }
                    var lead = it.raw.match(/^\s*/)[0];
                    var trail = it.raw.match(/\s*$/)[0];
                    it.node.nodeValue = lead + tr + trail;
                    translatedTexts.add(it.node);
                  } else if (it.kind === 'attr') {
                    if (!it.el.isConnected) continue;
                    var origMap = attrOriginals.get(it.el);
                    if (!origMap) {
                      origMap = new Map();
                      attrOriginals.set(it.el, origMap);
                      trackedAttrEls.push(it.el);
                    }
                    if (!origMap.has(it.attr)) origMap.set(it.attr, it.raw);
                    it.el.setAttribute(it.attr, tr);
                    var doneSet = translatedAttrs.get(it.el);
                    if (!doneSet) { doneSet = new Set(); translatedAttrs.set(it.el, doneSet); }
                    doneSet.add(it.attr);
                  }
                }
                showPill(targetLang);
              };
              window.__lcRestoreOriginal = function() {
                translateGen++;
                pendingBatches.clear();
                if (originalTitle !== null) {
                  document.title = originalTitle;
                  originalTitle = null;
                }
                for (var i = 0; i < trackedTextNodes.length; i++) {
                  var n = trackedTextNodes[i];
                  translatedTexts.delete(n);
                  if (n.isConnected && textOriginals.has(n)) {
                    n.nodeValue = textOriginals.get(n);
                  }
                }
                trackedTextNodes = [];
                for (var j = 0; j < trackedAttrEls.length; j++) {
                  var el = trackedAttrEls[j];
                  var origMap = attrOriginals.get(el);
                  if (el.isConnected && origMap) {
                    origMap.forEach(function(val, attr) { el.setAttribute(attr, val); });
                  }
                  translatedAttrs.delete(el);
                }
                trackedAttrEls = [];
                isTranslated = false;
                if (pillEl) pillEl.remove();
              };
              window.__lcRunTranslate = function(targetLang, force) {
                if (!window.__lcTranslateBridge || !document.body) return;
                if (!force) {
                  var docLang = (document.documentElement.lang || '').toLowerCase().split('-')[0];
                  if (docLang && docLang === targetLang.toLowerCase()) return;
                  var sample = sampleText(3000);
                  if (!window.__lcTranslateBridge.needsTranslation(sample, targetLang)) return;
                }
                if (isTranslated) window.__lcRestoreOriginal();
                var gen = ++translateGen;
                isTranslated = true;
                var vh = window.innerHeight || 900;
                var vis = [], off = [];
                if (document.title && isTranslatable(document.title)) {
                  vis.push({ kind: 'title', raw: document.title, trimmed: document.title.trim() });
                }
                collectTargets(document.body, vis, off, vh);
                for (var i = 0; i < vis.length; i += 45) {
                  sendChunk(vis.slice(i, i + 45), targetLang, gen);
                }
                for (var j = 0; j < off.length; j += 60) {
                  sendChunk(off.slice(j, j + 60), targetLang, gen);
                }
              };
            })();
        """.trimIndent()
    }
}
