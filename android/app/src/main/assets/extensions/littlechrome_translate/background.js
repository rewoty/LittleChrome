// LittleChrome Fast Translator — Background Worker (Android GeckoView)
// 4-lane parallel batched Google Translate endpoint (`clients5.google.com/translate_a/t`)
// with bounded 3,000-entry LRU cache -> Google-Translate viewport speed, zero 80MB WASM RAM.

const MAX_CACHE = 3000;
const cache = new Map();

const config = {
  autoTranslate: true,
  targetLang: "ru",
};

let nativePort = null;

function connectToApp() {
  try {
    nativePort = browser.runtime.connectNative("littlechrome_translate");
    nativePort.onMessage.addListener((msg) => {
      if (!msg || typeof msg !== "object") return;
      if (msg.type === "config") {
        if (typeof msg.autoTranslate === "boolean") config.autoTranslate = msg.autoTranslate;
        if (typeof msg.targetLang === "string" && msg.targetLang) config.targetLang = msg.targetLang;
        broadcastToTabs({ type: "lc_translate_config", config });
      } else if (msg.type === "translate_now") {
        broadcastToTabs({
          type: "lc_translate_now",
          targetLang: msg.targetLang || config.targetLang,
        });
      } else if (msg.type === "restore_original") {
        broadcastToTabs({ type: "lc_translate_restore" });
      }
    });
    nativePort.onDisconnect.addListener(() => {
      nativePort = null;
    });
    nativePort.postMessage({ type: "ready" });
  } catch (_) {
    nativePort = null;
  }
}

function broadcastToTabs(payload) {
  try {
    browser.tabs.query({}).then((tabs) => {
      for (const t of tabs) {
        if (t && t.id != null) {
          browser.tabs.sendMessage(t.id, payload).catch(() => {});
        }
      }
    }).catch(() => {});
  } catch (_) {}
}

function cacheGet(key) {
  if (!cache.has(key)) return undefined;
  const val = cache.get(key);
  cache.delete(key);
  cache.set(key, val);
  return val;
}

function cacheSet(key, val) {
  if (cache.size >= MAX_CACHE) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
  cache.set(key, val);
}

async function translateBatch(texts, targetLang) {
  const tl = targetLang || config.targetLang || "ru";
  const result = new Array(texts.length);
  const missIndexes = [];
  const missTexts = [];

  for (let i = 0; i < texts.length; i++) {
    const t = texts[i];
    const key = `${tl}|${t}`;
    const hit = cacheGet(key);
    if (hit !== undefined) {
      result[i] = hit;
    } else {
      missIndexes.push(i);
      missTexts.push(t);
    }
  }

  if (missTexts.length === 0) return result;

  // Pack up to 1800 chars or 28 segments per fast HTTP/2 batch request
  const chunks = [];
  let cur = [];
  let curLen = 0;
  for (let i = 0; i < missTexts.length; i++) {
    const s = missTexts[i];
    if (cur.length >= 28 || (cur.length > 0 && curLen + s.length > 1800)) {
      chunks.push(cur);
      cur = [];
      curLen = 0;
    }
    cur.push({ idx: missIndexes[i], text: s });
    curLen += s.length;
  }
  if (cur.length > 0) chunks.push(cur);

  // Execute up to 4 batch lanes in parallel for instant viewport translation
  const CONCURRENCY = 4;
  let cursor = 0;
  async function worker() {
    while (cursor < chunks.length) {
      const chunk = chunks[cursor++];
      const params = new URLSearchParams();
      params.set("client", "dict-chrome-ex");
      params.set("sl", "auto");
      params.set("tl", tl);
      for (const item of chunk) {
        params.append("q", item.text);
      }
      try {
        const resp = await fetch(`https://clients5.google.com/translate_a/t?${params.toString()}`, {
          method: "GET",
          credentials: "omit",
        });
        if (!resp.ok) continue;
        const data = await resp.json();
        if (Array.isArray(data)) {
          for (let j = 0; j < chunk.length; j++) {
            const entry = data[j];
            const translated = Array.isArray(entry) ? entry[0] : (typeof entry === "string" ? entry : null);
            if (translated) {
              result[chunk[j].idx] = translated;
              cacheSet(`${tl}|${chunk[j].text}`, translated);
            }
          }
        }
      } catch (_) {}
    }
  }

  const workers = [];
  for (let w = 0; w < Math.min(CONCURRENCY, chunks.length); w++) {
    workers.push(worker());
  }
  await Promise.all(workers);

  for (let i = 0; i < result.length; i++) {
    if (result[i] === undefined) result[i] = texts[i];
  }
  return result;
}

browser.runtime.onMessage.addListener((msg) => {
  if (!msg || typeof msg !== "object") return undefined;
  if (msg.type === "lc_get_translate_config") {
    return Promise.resolve({ ...config });
  }
  if (msg.type === "lc_translate_batch" && Array.isArray(msg.texts)) {
    return translateBatch(msg.texts, msg.targetLang).then((translated) => ({ translated }));
  }
  return undefined;
});

connectToApp();
