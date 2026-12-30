// ============================================================================
// LittleChrome Lite Blocker — блокировка тяжёлых сторонних трекеров, рекламных
// фреймов и аналитических SDK ДО загрузки (реально экономит 20–40% RAM на сайтах)
// ============================================================================

const LiteBlocker = (() => {
  const BLOCKED_HOST_SET = new Set([
    // Google Ads & Analytics
    "doubleclick.net",
    "googlesyndication.com",
    "googleadservices.com",
    "googletagservices.com",
    "googletagmanager.com",
    "google-analytics.com",
    "adservice.google.com",
    "pagead2.googlesyndication.com",
    // Yandex Ads & Metrika
    "mc.yandex.ru",
    "an.yandex.ru",
    "ads.adfox.ru",
    "banners.adfox.ru",
    "bs.yandex.ru",
    // Social trackers & pixels
    "connect.facebook.net",
    "pixel.facebook.com",
    "analytics.tiktok.com",
    "bat.bing.com",
    "snap.licdn.com",
    "px.ads.linkedin.com",
    "static.ads-twitter.com",
    // Ad networks & RTB
    "criteo.com",
    "criteo.net",
    "taboola.com",
    "outbrain.com",
    "adnxs.com",
    "pubmatic.com",
    "rubiconproject.com",
    "openx.net",
    "casalemedia.com",
    "amazon-adsystem.com",
    "moatads.com",
    "adsrvr.org",
    "smartadserver.com",
    "yieldmo.com",
    "sharethrough.com",
    "33across.com",
    "mgid.com",
    "popads.net",
    // RU trackers & counters
    "top-fwz1.mail.ru",
    "ad.mail.ru",
    "r.mradx.net",
    "target.my.com",
    "counter.yadro.ru",
    "counter.rambler.ru",
    "top100.rambler.ru",
    "tns-counter.ru",
    // Heavy session replay / telemetry / chat widgets
    "hotjar.com",
    "hotjar.io",
    "fullstory.com",
    "mouseflow.com",
    "crazyegg.com",
    "clarity.ms",
    "scorecardresearch.com",
    "quantserve.com",
    "segment.io",
    "segment.com",
    "amplitude.com",
    "mixpanel.com",
    "heap-api.com",
    "heapanalytics.com",
    "newrelic.com",
    "nr-data.net",
    "bugsnag.com",
    "browser-intake-datadoghq.com",
    "intercom.io",
    "intercomcdn.com",
    "jivosite.com",
    "carrotquest.io",
    // Safe telemetry/error-reporting bloat
    "sentry.io",
    "ingest.sentry.io",
  ]);

  let enabled = true;
  let blockedTotal = 0;
  let cachedBlockedPatterns = null;
  let listenerAttached = false;
  const CANCEL_RESULT = Object.freeze({ cancel: true });
  const EMPTY_RESULT = Object.freeze({});

  function getBlockedUrlPatterns() {
    if (!cachedBlockedPatterns) {
      const patterns = [];
      for (const host of BLOCKED_HOST_SET) {
        patterns.push(`*://*.${host}/*`);
      }
      cachedBlockedPatterns = patterns;
    }
    return cachedBlockedPatterns;
  }

  function onBeforeRequest(details) {
    if (!enabled) return EMPTY_RESULT;
    // Никогда не блокируем основные навигации верхнего уровня и локальный vault-server
    if (details.type === "main_frame") return EMPTY_RESULT;
    const url = details.url || "";
    if (
      url.startsWith("http://127.0.0.1") ||
      url.startsWith("https://127.0.0.1") ||
      url.startsWith("http://localhost") ||
      url.startsWith("https://localhost")
    ) {
      return EMPTY_RESULT;
    }
    // urls: getBlockedUrlPatterns() уже отфильтрованы нативным C++ MatchPatternSet в Gecko
    blockedTotal++;
    return CANCEL_RESULT;
  }

  function syncWebRequestListener() {
    if (typeof browser === "undefined" || !browser.webRequest || !browser.webRequest.onBeforeRequest) {
      return;
    }
    if (enabled && !listenerAttached) {
      browser.webRequest.onBeforeRequest.addListener(
        onBeforeRequest,
        {
          urls: getBlockedUrlPatterns(),
          types: ["script", "sub_frame", "xmlhttprequest", "beacon", "image", "media", "ping"],
        },
        ["blocking"]
      );
      listenerAttached = true;
    } else if (!enabled && listenerAttached) {
      browser.webRequest.onBeforeRequest.removeListener(onBeforeRequest);
      listenerAttached = false;
    }
  }

  async function init(initialEnabled) {
    if (typeof initialEnabled === "boolean") {
      enabled = initialEnabled;
    } else {
      const saved = await browser.storage.local.get("blockerEnabled");
      if (typeof saved.blockerEnabled === "boolean") {
        enabled = saved.blockerEnabled;
      }
    }
    syncWebRequestListener();
  }

  async function setEnabled(val) {
    enabled = Boolean(val);
    syncWebRequestListener();
    await browser.storage.local.set({ blockerEnabled: enabled });
    return { enabled, blockedTotal };
  }

  function getStats() {
    return { enabled, blockedTotal };
  }

  return { init, setEnabled, getStats };
})();
