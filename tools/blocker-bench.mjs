// Differential test + benchmark: extension/lib/blocker.js JS path vs Rust engine::filter (wasm).
// Usage:
//   node tools/blocker-bench.mjs verify        -> exits 1 on any JS/Rust mismatch
//   node --expose-gc tools/blocker-bench.mjs bench js|wasm [iterations]
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import { PerformanceObserver } from "node:perf_hooks";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const src = readFileSync(join(root, "extension/lib/blocker.js"), "utf8");
const fakeBrowser = {
  storage: { local: { get: async () => ({}), set: async () => {} } },
  runtime: { getURL: (p) => p },
  webRequest: null,
};
const LiteBlocker = new Function("browser", src + "\nreturn LiteBlocker;")(fakeBrowser);
const { jsShouldBlock, nativeShouldBlock, loadNativeFromBytes, buildBlockedUrlPatterns } =
  LiteBlocker._internals;

const patterns = buildBlockedUrlPatterns().map((pt) => {
  const m = /^\*:\/\/\*\.([^/]+)(\/.*)$/.exec(pt);
  return { host: m[1], pathPrefix: m[2] === "/*" ? "" : m[2].slice(0, -1) };
});

// Would Gecko's webRequest filter (match patterns) deliver this URL to onBeforeRequest?
function geckoDelivers(url) {
  let u;
  try {
    u = new URL(url);
  } catch {
    return false;
  }
  if (!/^(https?|wss?):$/.test(u.protocol)) return false;
  const h = u.hostname;
  const p = u.pathname + u.search;
  return patterns.some(
    ({ host, pathPrefix }) => (h === host || h.endsWith("." + host)) && p.startsWith(pathPrefix)
  );
}

function buildCorpus() {
  const blocked = [...new Set(patterns.map((p) => p.host))];
  const normal = [
    "google.com", "www.google.com", "clients5.google.com", "translate.googleapis.com",
    "open.spotify.com", "spclient.wg.spotify.com", "audio-ak-spotify-com.akamaized.net",
    "i.scdn.co", "youtube.com", "i.ytimg.com", "github.com", "avatars.githubusercontent.com",
    "yandex.ru", "mail.ru", "vk.com", "wikipedia.org", "ru.wikipedia.org", "example.org",
    "cdn.jsdelivr.net", "bbc.co.uk", "netflix.com", "twitch.tv", "habr.com", "ozon.ru",
  ];
  const paths = [
    "/", "/js/app.js?x=1", "/ads/x", "/ad-logic/flashconfig", "/AD-LOGIC/x", "/pagead/ads",
    "/collect?v=2&tid=G-1", "/pixel/track?id=1", "/g/collect?v=2", "/static/img/logo.png",
  ];
  const urls = [];
  for (const base of [...blocked, ...normal]) {
    for (const host of [base, "www." + base, "a.b." + base, base.toUpperCase()]) {
      for (const path of paths) {
        urls.push("https://" + host + path);
        urls.push("http://" + host + path);
      }
      urls.push("https://" + host + ":8443/x");
      urls.push("https://user@" + host + "/x");
    }
  }
  urls.push("http://127.0.0.1:8765/api/vault", "http://localhost:8765/api/vault", "not a url");
  return urls;
}

async function loadWasm() {
  const bytes = readFileSync(join(root, "extension/lib/littlechrome_blocker.wasm"));
  if (!(await loadNativeFromBytes(bytes))) throw new Error("wasm failed to load");
}

const corpus = buildCorpus();
const delivered = corpus.filter(geckoDelivers);
const [mode = "verify", engine = "js", itArg] = process.argv.slice(2);

if (mode === "verify") {
  await loadWasm();
  let mismatches = 0;
  for (const url of delivered) {
    const a = jsShouldBlock(url);
    const b = nativeShouldBlock(url);
    if (b === null || a !== b) {
      mismatches++;
      console.log("MISMATCH", url, "js=" + a, "rust=" + b);
    }
  }
  let outside = 0;
  for (const url of corpus) {
    if (geckoDelivers(url)) continue;
    if (jsShouldBlock(url) !== nativeShouldBlock(url)) outside++;
  }
  console.log(
    `corpus=${corpus.length} delivered-by-gecko=${delivered.length} mismatches=${mismatches}` +
      ` (differences on URLs Gecko never delivers: ${outside})`
  );
  process.exit(mismatches === 0 ? 0 : 1);
}

if (mode === "bench") {
  if (engine === "wasm") await loadWasm();
  const decide = engine === "wasm" ? nativeShouldBlock : jsShouldBlock;
  const iterations = Number(itArg || 2_000_000);
  let gcCount = 0;
  const obs = new PerformanceObserver((list) => (gcCount += list.getEntries().length));
  obs.observe({ entryTypes: ["gc"] });
  let sink = 0;
  for (let i = 0; i < 200_000; i++) sink += decide(delivered[i % delivered.length]) ? 1 : 0;
  if (globalThis.gc) globalThis.gc();
  await new Promise((r) => setTimeout(r, 50));
  gcCount = 0;
  const heapBefore = process.memoryUsage().heapUsed;
  const t0 = process.hrtime.bigint();
  for (let i = 0; i < iterations; i++) sink += decide(delivered[i % delivered.length]) ? 1 : 0;
  const ns = Number(process.hrtime.bigint() - t0);
  await new Promise((r) => setTimeout(r, 50));
  obs.disconnect();
  const mu = process.memoryUsage();
  console.log(
    JSON.stringify({
      engine,
      iterations,
      ns_per_op: +(ns / iterations).toFixed(1),
      gc_runs: gcCount,
      heap_growth_kb: Math.round((mu.heapUsed - heapBefore) / 1024),
      rss_mb: +(mu.rss / 1048576).toFixed(1),
      blocked: sink,
    })
  );
}
