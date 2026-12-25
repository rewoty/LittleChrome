// LittleChrome Full-Page Fast Translator — Viewport-First Content Script (Android)
// Translates viewport FIRST (~150-300ms), then streams 100% of the entire DOM
// (including Shadow DOM, attributes, document.title, dynamic SPA & scrolled nodes).
(() => {
  if (window.__lcTranslatorLoaded) return;
  window.__lcTranslatorLoaded = true;

  function isPdfDocument() {
    try {
      if (document.contentType === "application/pdf") return true;
      if (document.querySelector("#viewer.pdfViewer, #viewerContainer")) return true;
      if (typeof location !== "undefined" && /\.pdf(?:$|[?#])/i.test(location.pathname || "")) {
        if (document.querySelector("embed[type='application/pdf'], #outerContainer")) return true;
      }
    } catch (_) {}
    return false;
  }

  function injectPdfScrollFix() {
    try {
      if (document.getElementById("lc-pdf-scroll-fix")) return;
      const style = document.createElement("style");
      style.id = "lc-pdf-scroll-fix";
      style.textContent =
        "#viewerContainer, #viewer, .pdfViewer, .page { overflow-anchor: none !important; }";
      const target = document.head || document.documentElement;
      if (target) target.appendChild(style);
    } catch (_) {}
  }

  if (isPdfDocument()) {
    injectPdfScrollFix();
    return;
  }

  const SKIP_TAGS = new Set([
    "SCRIPT", "STYLE", "NOSCRIPT", "CODE", "PRE", "KBD", "SAMP", "VAR",
    "TEXTAREA", "SVG", "MATH", "CANVAS", "IFRAME", "OBJECT", "EMBED", "TEMPLATE",
  ]);
  const LETTER_RE = /\p{L}/u;

  const textOriginals = new WeakMap();
  const translatedTexts = new WeakSet();
  const inFlightTexts = new WeakSet();
  const translatedTextRefs = new Set();

  const attrOriginals = new WeakMap();
  const translatedAttrs = new WeakMap();
  const translatedAttrRefs = new Set();

  const supportsWeakRef = typeof WeakRef === "function";
  let originalTitle = null;
  let isTranslated = false;
  let translateGeneration = 0;
  let activeLang = "ru";
  let observer = null;
  let scrollHandler = null;
  let mutatingDepth = 0;
  let pillEl = null;

  function pruneRefs(refSet) {
    if (!supportsWeakRef || refSet.size < 1400) return;
    for (const ref of refSet) {
      const n = ref.deref();
      if (!n || !n.isConnected) refSet.delete(ref);
    }
  }

  function trackTextNode(node) {
    translatedTexts.add(node);
    if (supportsWeakRef) {
      pruneRefs(translatedTextRefs);
      translatedTextRefs.add(new WeakRef(node));
    }
  }

  function trackAttrEl(el, attr) {
    let set = translatedAttrs.get(el);
    if (!set) {
      set = new Set();
      translatedAttrs.set(el, set);
    }
    set.add(attr);
    if (supportsWeakRef) {
      pruneRefs(translatedAttrRefs);
      translatedAttrRefs.add(new WeakRef(el));
    }
  }

  function analyzeScript(text) {
    let cyr = 0, lat = 0, cjk = 0, total = 0;
    const len = Math.min(text.length, 3000);
    for (let i = 0; i < len; i++) {
      const c = text.charCodeAt(i);
      if (c >= 0x0400 && c <= 0x04FF) { cyr++; total++; }
      else if ((c >= 65 && c <= 90) || (c >= 97 && c <= 122) || (c >= 0x00C0 && c <= 0x024F)) { lat++; total++; }
      else if ((c >= 0x3040 && c <= 0x9FFF) || (c >= 0xAC00 && c <= 0xD7AF)) { cjk++; total++; }
    }
    return { cyr, lat, cjk, total };
  }

  function sampleBodyTextNoReflow(maxChars = 3000) {
    const body = document.body;
    if (!body) return "";
    const parts = [];
    let len = 0;
    const stack = [body];
    while (stack.length > 0 && len < maxChars) {
      const cur = stack.pop();
      if (!cur) continue;
      if (cur.nodeType === 3) {
        const val = cur.nodeValue;
        if (val && val.trim()) {
          parts.push(val);
          len += val.length + 1;
        }
        continue;
      }
      if (cur.nodeType === 1) {
        if (SKIP_TAGS.has(cur.tagName)) continue;
        const children = cur.childNodes;
        if (children && children.length) {
          for (let i = children.length - 1; i >= 0; i--) {
            stack.push(children[i]);
          }
        }
      }
    }
    return parts.join(" ").slice(0, maxChars);
  }

  function checkNeedsTranslation(targetLang) {
    const docLang = (document.documentElement.lang || "").toLowerCase().split("-")[0];
    if (docLang && docLang === targetLang) return { need: false, enoughText: true };
    const sample = sampleBodyTextNoReflow(3000);
    const { cyr, lat, cjk, total } = analyzeScript(sample);
    if (total < 24) return { need: false, enoughText: false };
    if (targetLang === "ru" || targetLang === "uk") {
      return { need: (cyr / total) < 0.42 && ((lat + cjk) / total) >= 0.35, enoughText: true };
    }
    if (targetLang === "en") {
      return { need: (lat / total) < 0.55, enoughText: true };
    }
    return { need: docLang !== targetLang, enoughText: true };
  }

  function isExcludedElement(el) {
    if (!el || el.nodeType !== 1) return true;
    if (SKIP_TAGS.has(el.tagName)) return true;
    if (el.id === "lc-translate-pill") return true;
    if (el.isContentEditable) return true;
    if (el.getAttribute && el.getAttribute("translate") === "no") return true;
    if (el.classList && el.classList.contains("notranslate")) return true;
    return false;
  }

  function isTranslatableString(str) {
    if (!str) return false;
    const t = str.trim();
    if (t.length === 0 || t.length > 3500) return false;
    if (!LETTER_RE.test(t)) return false;
    if (/^(https?:\/\/|www\.|mailto:|[\w.+-]+@[\w.-]+\.[a-z]{2,})/i.test(t)) return false;
    return true;
  }

  function collectTargets(root, outVisible, outOffscreen, vh) {
    if (!root) return;
    if (root.nodeType === 1 && isExcludedElement(root)) return;

    const stack = [root];
    while (stack.length > 0) {
      const cur = stack.pop();
      if (!cur) continue;

      if (cur.nodeType === 3) {
        if (translatedTexts.has(cur) || inFlightTexts.has(cur)) continue;
        const parent = cur.parentElement;
        if (!parent || isExcludedElement(parent)) continue;
        const raw = cur.nodeValue;
        if (!isTranslatableString(raw)) continue;
        const rect = parent.getBoundingClientRect();
        const item = { kind: "text", node: cur, raw, trimmed: raw.trim() };
        if ((rect.width > 0 || rect.height > 0) && rect.bottom >= -150 && rect.top <= vh + 300) {
          outVisible.push(item);
        } else {
          outOffscreen.push(item);
        }
        continue;
      }

      if (cur.nodeType === 1) {
        if (isExcludedElement(cur)) continue;
        const attrs = [];
        if (cur.hasAttribute("placeholder")) attrs.push("placeholder");
        if (cur.hasAttribute("title")) attrs.push("title");
        if (
          cur.tagName === "INPUT" &&
          /^(button|submit|reset)$/i.test(cur.getAttribute("type") || "") &&
          cur.hasAttribute("value")
        ) {
          attrs.push("value");
        }
        if (attrs.length > 0) {
          const doneSet = translatedAttrs.get(cur);
          const rect = cur.getBoundingClientRect();
          const inView = (rect.width > 0 || rect.height > 0) && rect.bottom >= -150 && rect.top <= vh + 300;
          for (const attr of attrs) {
            if (doneSet && doneSet.has(attr)) continue;
            const raw = cur.getAttribute(attr);
            if (!isTranslatableString(raw)) continue;
            const item = { kind: "attr", el: cur, attr, raw, trimmed: raw.trim() };
            (inView ? outVisible : outOffscreen).push(item);
          }
        }
        if (cur.shadowRoot) {
          stack.push(cur.shadowRoot);
        }
      }

      const children = cur.childNodes;
      if (children && children.length) {
        for (let i = children.length - 1; i >= 0; i--) {
          stack.push(children[i]);
        }
      }
    }
  }

  async function translateItems(items, targetLang, gen) {
    if (!items.length || gen !== translateGeneration) return;
    const uniqueTexts = [];
    const textToIdx = new Map();
    const pending = [];

    for (const item of items) {
      if (item.kind === "text") {
        if (!item.node.isConnected || translatedTexts.has(item.node) || inFlightTexts.has(item.node)) continue;
        inFlightTexts.add(item.node);
      } else if (item.kind === "attr") {
        if (!item.el.isConnected) continue;
        const done = translatedAttrs.get(item.el);
        if (done && done.has(item.attr)) continue;
      }
      let qIdx = textToIdx.get(item.trimmed);
      if (qIdx === undefined) {
        qIdx = uniqueTexts.length;
        textToIdx.set(item.trimmed, qIdx);
        uniqueTexts.push(item.trimmed);
      }
      pending.push({ item, qIdx });
    }

    if (!uniqueTexts.length) return;

    try {
      const resp = await browser.runtime.sendMessage({
        type: "lc_translate_batch",
        texts: uniqueTexts,
        targetLang,
      });
      if (gen !== translateGeneration || !resp || !Array.isArray(resp.translated)) return;

      mutatingDepth++;
      try {
        for (const { item, qIdx } of pending) {
          const tr = resp.translated[qIdx];
          if (typeof tr !== "string" || !tr.length) continue;

          if (item.kind === "title") {
            if (originalTitle === null) originalTitle = document.title;
            document.title = tr;
          } else if (item.kind === "text") {
            if (!item.node.isConnected) continue;
            if (!textOriginals.has(item.node)) textOriginals.set(item.node, item.raw);
            const lead = item.raw.match(/^\s*/)[0];
            const trail = item.raw.match(/\s*$/)[0];
            item.node.nodeValue = lead + tr + trail;
            trackTextNode(item.node);
          } else if (item.kind === "attr") {
            if (!item.el.isConnected) continue;
            let origMap = attrOriginals.get(item.el);
            if (!origMap) {
              origMap = new Map();
              attrOriginals.set(item.el, origMap);
            }
            if (!origMap.has(item.attr)) origMap.set(item.attr, item.raw);
            item.el.setAttribute(item.attr, tr);
            trackAttrEl(item.el, item.attr);
          }
        }
      } finally {
        mutatingDepth--;
      }
    } catch (_) {
    } finally {
      for (const { item } of pending) {
        if (item.kind === "text") inFlightTexts.delete(item.node);
      }
    }
  }

  async function translateAllBatched(items, targetLang, gen, batchSize = 55) {
    for (let i = 0; i < items.length; i += batchSize) {
      if (gen !== translateGeneration || !isTranslated) return;
      await translateItems(items.slice(i, i + batchSize), targetLang, gen);
      if (i + batchSize < items.length) {
        await new Promise((r) => setTimeout(r, 15));
      }
    }
  }

  function showPill(targetLang) {
    if (pillEl && pillEl.isConnected) {
      const lbl = pillEl.querySelector("span");
      if (lbl) lbl.textContent = `Переведено (${targetLang.toUpperCase()})`;
      return;
    }
    pillEl = document.createElement("div");
    pillEl.id = "lc-translate-pill";
    pillEl.className = "notranslate";
    pillEl.setAttribute("translate", "no");
    pillEl.style.cssText =
      "position:fixed;right:12px;bottom:14px;z-index:2147483647;display:flex;align-items:center;gap:8px;" +
      "background:#292a2d;color:#e8eaed;border:1px solid #3c4043;border-radius:20px;padding:6px 12px;" +
      "font:500 12px/1.2 system-ui,-apple-system,sans-serif;box-shadow:0 4px 14px rgba(0,0,0,.38);";
    const label = document.createElement("span");
    label.textContent = `Переведено (${targetLang.toUpperCase()})`;
    const btnOrig = document.createElement("button");
    btnOrig.textContent = "Оригинал";
    btnOrig.style.cssText =
      "background:#8ab4f8;color:#062e6f;border:none;border-radius:12px;padding:3px 9px;font:600 11px system-ui;cursor:pointer;";
    btnOrig.onclick = () => restoreOriginal();
    const btnClose = document.createElement("button");
    btnClose.textContent = "×";
    btnClose.style.cssText =
      "background:transparent;color:#9aa0a6;border:none;font-size:15px;line-height:1;padding:0 2px;cursor:pointer;";
    btnClose.onclick = () => pillEl?.remove();
    pillEl.append(label, btnOrig, btnClose);
    document.documentElement.appendChild(pillEl);
  }

  function restoreOriginal() {
    translateGeneration++;
    if (observer) { observer.disconnect(); observer = null; }
    if (scrollHandler) {
      window.removeEventListener("scroll", scrollHandler, true);
      scrollHandler = null;
    }
    mutatingDepth++;
    try {
      if (originalTitle !== null) {
        document.title = originalTitle;
        originalTitle = null;
      }
      for (const ref of Array.from(translatedTextRefs)) {
        const n = ref.deref();
        if (n) {
          translatedTexts.delete(n);
          if (n.isConnected && textOriginals.has(n)) {
            n.nodeValue = textOriginals.get(n);
          }
        }
        translatedTextRefs.delete(ref);
      }
      for (const ref of Array.from(translatedAttrRefs)) {
        const el = ref.deref();
        if (el) {
          const origMap = attrOriginals.get(el);
          if (el.isConnected && origMap) {
            for (const [attr, val] of origMap.entries()) {
              el.setAttribute(attr, val);
            }
          }
          translatedAttrs.delete(el);
        }
        translatedAttrRefs.delete(ref);
      }
    } finally {
      mutatingDepth--;
    }
    isTranslated = false;
    pillEl?.remove();
  }

  function startDynamicWatchers(gen) {
    if (!document.body) return;
    if (!observer) {
      let timer = null;
      const pendingRoots = new Set();
      observer = new MutationObserver((mutations) => {
        if (!isTranslated || mutatingDepth > 0 || gen !== translateGeneration) return;
        for (const m of mutations) {
          if (m.type === "characterData") {
            const node = m.target;
            if (node && node.nodeType === 3) {
              translatedTexts.delete(node);
              if (node.parentElement) pendingRoots.add(node.parentElement);
            }
          } else if (m.type === "childList") {
            for (const n of m.addedNodes) {
              if (n.nodeType === 1 && n.id !== "lc-translate-pill") pendingRoots.add(n);
              else if (n.nodeType === 3 && n.parentElement) pendingRoots.add(n.parentElement);
            }
          }
        }
        if (pendingRoots.size && !timer) {
          timer = setTimeout(() => {
            timer = null;
            if (!isTranslated || gen !== translateGeneration) return;
            const roots = Array.from(pendingRoots);
            pendingRoots.clear();
            const vh = window.innerHeight || 900;
            const vis = [], off = [];
            for (const r of roots) {
              if (!r.isConnected) continue;
              collectTargets(r, vis, off, vh);
            }
            if (vis.length) translateAllBatched(vis, activeLang, gen, 55);
            if (off.length) translateAllBatched(off, activeLang, gen, 55);
          }, 220);
        }
      });
      observer.observe(document.body, { childList: true, subtree: true, characterData: true });
    }

    if (!scrollHandler) {
      let scrollTimer = null;
      scrollHandler = () => {
        if (!isTranslated || gen !== translateGeneration || scrollTimer) return;
        scrollTimer = setTimeout(() => {
          scrollTimer = null;
          if (!isTranslated || gen !== translateGeneration || !document.body) return;
          const vis = [], off = [];
          collectTargets(document.body, vis, off, window.innerHeight || 900);
          if (vis.length) translateAllBatched(vis, activeLang, gen, 55);
        }, 320);
      };
      window.addEventListener("scroll", scrollHandler, { passive: true, capture: true });
    }
  }

  const AUTO_TRANSLATE_EXCLUDED_HOSTS = [
    "spotify.com",
    "music.youtube.com",
    "soundcloud.com",
    "music.apple.com",
    "deezer.com",
    "tidal.com",
    "music.yandex.ru",
  ];

  function isAutoTranslateExcludedHost() {
    try {
      const host = String(location.hostname || "").toLowerCase();
      return AUTO_TRANSLATE_EXCLUDED_HOSTS.some((d) => host === d || host.endsWith("." + d));
    } catch (_) {
      return false;
    }
  }

  async function runTranslate(targetLang, force) {
    if (isPdfDocument()) {
      injectPdfScrollFix();
      return "skip";
    }
    if (!force && isAutoTranslateExcludedHost()) {
      return "skip";
    }
    activeLang = targetLang || "ru";
    if (!force) {
      const check = checkNeedsTranslation(activeLang);
      if (!check.need) return check.enoughText ? "skip" : "retry_later";
    }
    const gen = ++translateGeneration;
    isTranslated = true;

    const vh = window.innerHeight || 900;
    const visible = [];
    const offscreen = [];
    if (document.title && isTranslatableString(document.title)) {
      visible.push({ kind: "title", raw: document.title, trimmed: document.title.trim() });
    }
    collectTargets(document.body, visible, offscreen, vh);

    await translateAllBatched(visible, activeLang, gen, 45);
    if (gen !== translateGeneration) return "cancelled";
    showPill(activeLang);

    if (offscreen.length) {
      translateAllBatched(offscreen, activeLang, gen, 60);
    }

    startDynamicWatchers(gen);
    return "translated";
  }

  browser.runtime.onMessage.addListener((msg) => {
    if (!msg || typeof msg !== "object") return;
    if (msg.type === "lc_translate_now") {
      if (isTranslated) restoreOriginal();
      runTranslate(msg.targetLang || activeLang, true);
    } else if (msg.type === "lc_translate_restore") {
      restoreOriginal();
    } else if (msg.type === "lc_translate_config" && msg.config) {
      activeLang = msg.config.targetLang || "ru";
      if (msg.config.autoTranslate && !isTranslated) {
        runTranslate(activeLang, false);
      }
    }
  });

  if (!isAutoTranslateExcludedHost()) {
    browser.runtime.sendMessage({ type: "lc_get_translate_config" }).then(async (cfg) => {
      if (!cfg || !cfg.autoTranslate) return;
      const lang = cfg.targetLang || "ru";
      const status = await runTranslate(lang, false);
      if (status === "retry_later") {
        setTimeout(async () => {
          if (!isTranslated) {
            const st2 = await runTranslate(lang, false);
            if (st2 === "retry_later") {
              setTimeout(() => { if (!isTranslated) runTranslate(lang, false); }, 1600);
            }
          }
        }, 1200);
      }
    }).catch(() => {});
  }
})();
