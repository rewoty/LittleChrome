// ============================================================================
// LittleChrome Fast Page Translator — Viewport-First Content Script (Desktop)
// Translates visible screen FIRST (~150-300ms, Google Translate speed) with
// zero 80MB Bergamot WASM models, plus instant "Оригинал" restore pill.
// ============================================================================
(() => {
  if (window.__lcDesktopTranslatorLoaded) return;
  if (!/^https?:$/i.test(location.protocol)) return;
  if (location.hostname === "127.0.0.1" || location.hostname === "localhost") return;
  window.__lcDesktopTranslatorLoaded = true;

  const SKIP_TAGS = new Set([
    "SCRIPT", "STYLE", "NOSCRIPT", "CODE", "PRE", "KBD", "SAMP",
    "TEXTAREA", "INPUT", "SELECT", "OPTION", "SVG", "MATH", "CANVAS",
  ]);

  const originals = new WeakMap();
  const translatedNodes = new WeakSet();
  const translatedRefs = new Set();
  const supportsWeakRef = typeof WeakRef === "function";
  let isTranslated = false;
  let activeLang = "ru";
  let observer = null;
  let pillEl = null;

  function trackTranslatedNode(node) {
    translatedNodes.add(node);
    if (supportsWeakRef) {
      if (translatedRefs.size > 600) {
        for (const ref of translatedRefs) {
          const n = ref.deref();
          if (!n || !n.isConnected) translatedRefs.delete(ref);
        }
      }
      translatedRefs.add(new WeakRef(node));
    }
  }

  function analyzeScript(text) {
    let cyr = 0, lat = 0, cjk = 0, total = 0;
    const len = Math.min(text.length, 1500);
    for (let i = 0; i < len; i++) {
      const c = text.charCodeAt(i);
      if (c >= 0x0400 && c <= 0x04FF) { cyr++; total++; }
      else if ((c >= 65 && c <= 90) || (c >= 97 && c <= 122) || (c >= 0x00C0 && c <= 0x024F)) { lat++; total++; }
      else if ((c >= 0x3040 && c <= 0x9FFF) || (c >= 0xAC00 && c <= 0xD7AF)) { cjk++; total++; }
    }
    return { cyr, lat, cjk, total };
  }

  function needsTranslation(targetLang) {
    const docLang = (document.documentElement.lang || "").toLowerCase().split("-")[0];
    if (docLang && docLang === targetLang) return false;
    const sample = (document.body?.textContent || "").slice(0, 1500);
    const { cyr, lat, cjk, total } = analyzeScript(sample);
    if (total < 24) return false;
    if (targetLang === "ru" || targetLang === "uk") {
      return (cyr / total) < 0.42 && ((lat + cjk) / total) >= 0.40;
    }
    if (targetLang === "en") {
      return (lat / total) < 0.55;
    }
    return docLang !== targetLang;
  }

  function collectTextNodes(root) {
    const visible = [];
    const offscreen = [];
    const vh = window.innerHeight || 900;
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
      acceptNode(node) {
        const parent = node.parentElement;
        if (!parent || SKIP_TAGS.has(parent.tagName)) return NodeFilter.FILTER_REJECT;
        if (parent.closest("[translate='no'], .notranslate, #lc-translate-pill")) {
          return NodeFilter.FILTER_REJECT;
        }
        if (parent.isContentEditable) return NodeFilter.FILTER_REJECT;
        const val = node.nodeValue;
        if (!val || val.trim().length < 2) return NodeFilter.FILTER_SKIP;
        if (/^[\d\s.,:%+\-–—$€£₽/\\@#()[\]{}|<>!?*]+$/.test(val)) return NodeFilter.FILTER_SKIP;
        return NodeFilter.FILTER_ACCEPT;
      },
    });
    let node;
    while ((node = walker.nextNode())) {
      if (translatedNodes.has(node)) continue;
      const rect = node.parentElement.getBoundingClientRect();
      if (rect.width === 0 && rect.height === 0) continue;
      if (rect.bottom >= -150 && rect.top <= vh + 250) {
        visible.push(node);
      } else {
        offscreen.push(node);
      }
    }
    return { visible, offscreen };
  }

  async function translateNodes(nodes, targetLang) {
    if (!nodes.length) return;
    const texts = [];
    const targets = [];
    for (const n of nodes) {
      if (!n.isConnected || translatedNodes.has(n)) continue;
      const raw = n.nodeValue;
      if (!raw || raw.trim().length < 2) continue;
      if (!originals.has(n)) originals.set(n, raw);
      texts.push(raw.trim());
      targets.push({ node: n, lead: raw.match(/^\s*/)[0], trail: raw.match(/\s*$/)[0] });
      trackTranslatedNode(n);
    }
    if (!texts.length) return;

    try {
      const resp = await browser.runtime.sendMessage({
        type: "TRANSLATE_BATCH",
        texts,
        targetLang,
      });
      if (!resp || !Array.isArray(resp.translated)) return;
      for (let i = 0; i < targets.length; i++) {
        const t = resp.translated[i];
        if (t && targets[i].node.isConnected) {
          targets[i].node.nodeValue = targets[i].lead + t + targets[i].trail;
        }
      }
    } catch {}
  }

  function showPill(targetLang) {
    if (pillEl && pillEl.isConnected) return;
    pillEl = document.createElement("div");
    pillEl.id = "lc-translate-pill";
    pillEl.className = "notranslate";
    pillEl.setAttribute("translate", "no");
    pillEl.style.cssText =
      "position:fixed;right:14px;bottom:14px;z-index:2147483647;display:flex;align-items:center;gap:8px;" +
      "background:#292a2d;color:#e8eaed;border:1px solid #3c4043;border-radius:20px;padding:6px 12px;" +
      "font:500 12px/1.2 'Segoe UI',system-ui,sans-serif;box-shadow:0 4px 14px rgba(0,0,0,.42);";
    const label = document.createElement("span");
    label.textContent = `🌐 Переведено (${targetLang.toUpperCase()})`;
    const btnOrig = document.createElement("button");
    btnOrig.textContent = "Оригинал";
    btnOrig.style.cssText =
      "background:#8ab4f8;color:#062e6f;border:none;border-radius:12px;padding:3px 9px;font:600 11px 'Segoe UI',system-ui;cursor:pointer;";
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
    if (observer) { observer.disconnect(); observer = null; }
    for (const ref of Array.from(translatedRefs)) {
      const n = ref.deref();
      if (n) {
        translatedNodes.delete(n);
        if (n.isConnected && originals.has(n)) {
          n.nodeValue = originals.get(n);
        }
      }
      translatedRefs.delete(ref);
    }
    isTranslated = false;
    pillEl?.remove();
  }

  async function runTranslate(targetLang, force) {
    activeLang = targetLang || "ru";
    if (!force && !needsTranslation(activeLang)) return;
    isTranslated = true;
    const { visible, offscreen } = collectTextNodes(document.body);
    await translateNodes(visible, activeLang);
    showPill(activeLang);
    if (offscreen.length) {
      translateNodes(offscreen.slice(0, 500), activeLang);
    }
    if (!observer && document.body) {
      let timer = null;
      const pending = new Set();
      observer = new MutationObserver((mutations) => {
        if (!isTranslated) return;
        for (const m of mutations) {
          for (const n of m.addedNodes) {
            if (n.nodeType === 1 && n.id !== "lc-translate-pill") pending.add(n);
          }
        }
        if (pending.size && !timer) {
          timer = setTimeout(() => {
            timer = null;
            const roots = Array.from(pending);
            pending.clear();
            const batch = [];
            for (const r of roots) {
              if (!r.isConnected) continue;
              const { visible: v, offscreen: o } = collectTextNodes(r);
              batch.push(...v, ...o);
            }
            if (batch.length) translateNodes(batch.slice(0, 120), activeLang);
          }, 260);
        }
      });
      observer.observe(document.body, { childList: true, subtree: true });
    }
  }

  browser.runtime.onMessage.addListener((msg) => {
    if (!msg || typeof msg !== "object") return;
    if (msg.type === "LC_TRANSLATE_NOW") {
      if (isTranslated) restoreOriginal();
      runTranslate(msg.targetLang || activeLang, true);
    } else if (msg.type === "LC_TRANSLATE_RESTORE") {
      restoreOriginal();
    }
  });

  // Читаем конфиг напрямую из browser.storage.local без пробуждения background-скрипта на каждой странице!
  browser.storage.local.get("translateConfig").then((res) => {
    const cfg = (res && res.translateConfig) || { autoTranslate: true, targetLang: "ru" };
    const auto = typeof cfg.autoTranslate === "boolean" ? cfg.autoTranslate : true;
    const lang = cfg.targetLang || "ru";
    if (auto) {
      runTranslate(lang, false);
    }
  }).catch(() => {});
})();
