// LittleChrome Full-Page Fast Translator — Background Worker (Android GeckoView)
// 4-lane parallel POST batched Google Translate (`clients5.google.com/translate_a/t`)
// with automatic half-split retry & lightweight 500-entry JS fallback LRU (Rust holds 5,000).

const MAX_CACHE = 500;
const cache = new Map();
const NATIVE_PLAN_TIMEOUT_MS = 250;

const config = {
  autoTranslate: true,
  targetLang: "ru",
};

let nativePort = null;
let planReqSeq = 0;
const pendingPlanRequests = new Map();

function settlePendingPlan(reqId, plan) {
  const entry = pendingPlanRequests.get(reqId);
  if (!entry) return;
  clearTimeout(entry.timer);
  pendingPlanRequests.delete(reqId);
  entry.resolve(plan);
}

function rejectAllPendingPlans() {
  for (const [reqId, entry] of pendingPlanRequests.entries()) {
    clearTimeout(entry.timer);
    pendingPlanRequests.delete(reqId);
    entry.resolve(null);
  }
}

function requestNativePlanBatch(texts, targetLang) {
  if (!nativePort || !Array.isArray(texts) || texts.length === 0) {
    return Promise.resolve(null);
  }
  return new Promise((resolve) => {
    const reqId = ++planReqSeq;
    const timer = setTimeout(() => {
      pendingPlanRequests.delete(reqId);
      resolve(null);
    }, NATIVE_PLAN_TIMEOUT_MS);
    pendingPlanRequests.set(reqId, { resolve, timer });
    try {
      nativePort.postMessage({
        type: "plan_batch",
        reqId,
        texts,
        targetLang,
      });
    } catch (_) {
      settlePendingPlan(reqId, null);
    }
  });
}

function commitNativeBatch(targetLang, pairs) {
  if (!nativePort || !Array.isArray(pairs) || pairs.length === 0) return;
  try {
    nativePort.postMessage({
      type: "commit_batch",
      targetLang,
      pairs,
    });
  } catch (_) {}
}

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
      } else if (msg.type === "plan_batch_result") {
        let parsed = null;
        if (typeof msg.planJson === "string" && msg.planJson.length > 0) {
          try {
            parsed = JSON.parse(msg.planJson);
          } catch (_) {
            parsed = null;
          }
        }
        settlePendingPlan(msg.reqId, parsed);
      }
    });
    nativePort.onDisconnect.addListener(() => {
      nativePort = null;
      rejectAllPendingPlans();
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

function parseClients5Response(data, expectedLen) {
  if (!Array.isArray(data)) return null;
  if (expectedLen === 1) {
    if (typeof data[0] === "string") return [data[0]];
    if (Array.isArray(data[0]) && typeof data[0][0] === "string") return [data[0][0]];
    return null;
  }
  const out = new Array(expectedLen).fill(null);
  for (let j = 0; j < expectedLen; j++) {
    const entry = data[j];
    if (Array.isArray(entry) && typeof entry[0] === "string") {
      out[j] = entry[0];
    } else if (typeof entry === "string") {
      out[j] = entry;
    }
  }
  return out;
}

async function fetchTranslateChunk(chunk, tl) {
  const params = new URLSearchParams();
  for (const item of chunk) {
    params.append("q", item.text);
  }
  const url = `https://clients5.google.com/translate_a/t?client=dict-chrome-ex&sl=auto&tl=${encodeURIComponent(tl)}`;
  try {
    const resp = await fetch(url, {
      method: "POST",
      headers: { "Content-Type": "application/x-www-form-urlencoded; charset=utf-8" },
      body: params.toString(),
      credentials: "omit",
    });
    if (resp.ok) {
      const data = await resp.json();
      const parsed = parseClients5Response(data, chunk.length);
      if (parsed) return parsed;
    }
  } catch (_) {}
  return null;
}

async function translateBatch(texts, targetLang) {
  const tl = targetLang || config.targetLang || "ru";
  let result = new Array(texts.length).fill(null);
  let chunks = null;

  // Prefer Rust JNI O(1) LRU cache + deduplicating batch planner when native port is ready.
  const nativePlan = await requestNativePlanBatch(texts, tl);
  if (
    nativePlan &&
    Array.isArray(nativePlan.resolved) &&
    nativePlan.resolved.length === texts.length &&
    Array.isArray(nativePlan.chunks)
  ) {
    result = nativePlan.resolved.map((v) => (typeof v === "string" ? v : null));
    chunks = nativePlan.chunks;
    if (chunks.length === 0) return result;
  }

  // Seamless JS fallback when nativePort is unavailable or times out.
  if (!chunks) {
    const uniqueMisses = [];
    const missByText = new Map();

    for (let i = 0; i < texts.length; i++) {
      const t = texts[i];
      const hit = cacheGet(`${tl}|${t}`);
      if (hit !== undefined) {
        result[i] = hit;
      } else if (missByText.has(t)) {
        uniqueMisses[missByText.get(t)].indices.push(i);
      } else {
        missByText.set(t, uniqueMisses.length);
        uniqueMisses.push({ indices: [i], text: t });
      }
    }

    if (uniqueMisses.length === 0) return result;

    chunks = [];
    let cur = [];
    let curLen = 0;
    for (const item of uniqueMisses) {
      if (cur.length >= 25 || (cur.length > 0 && curLen + item.text.length > 2400)) {
        chunks.push(cur);
        cur = [];
        curLen = 0;
      }
      cur.push(item);
      curLen += item.text.length;
    }
    if (cur.length > 0) chunks.push(cur);
  }

  const newlyTranslatedPairs = [];
  const CONCURRENCY = 4;
  let cursor = 0;
  async function worker() {
    while (cursor < chunks.length) {
      const chunk = chunks[cursor++];
      let parsed = await fetchTranslateChunk(chunk, tl);
      if (!parsed && chunk.length > 1) {
        await new Promise((r) => setTimeout(r, 220));
        const mid = Math.ceil(chunk.length / 2);
        const left = await fetchTranslateChunk(chunk.slice(0, mid), tl);
        const right = await fetchTranslateChunk(chunk.slice(mid), tl);
        parsed = [
          ...(left || new Array(mid).fill(null)),
          ...(right || new Array(chunk.length - mid).fill(null)),
        ];
      } else if (!parsed) {
        await new Promise((r) => setTimeout(r, 220));
        parsed = await fetchTranslateChunk(chunk, tl);
      }
      if (parsed) {
        for (let j = 0; j < chunk.length; j++) {
          const translated = parsed[j];
          if (typeof translated === "string" && translated.length > 0) {
            const item = chunk[j];
            const indices = Array.isArray(item.indices) ? item.indices : [item.idx];
            for (const idx of indices) {
              result[idx] = translated;
            }
            cacheSet(`${tl}|${item.text}`, translated);
            newlyTranslatedPairs.push([item.text, translated]);
          }
        }
      }
    }
  }

  const workers = [];
  for (let w = 0; w < Math.min(CONCURRENCY, chunks.length); w++) {
    workers.push(worker());
  }
  await Promise.all(workers);

  if (newlyTranslatedPairs.length > 0) {
    commitNativeBatch(tl, newlyTranslatedPairs);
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
