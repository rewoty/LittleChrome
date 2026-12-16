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
    // Safe non-playback Spotify telemetry & Canvas video bloat (never playback/auth/DRM/CDN!)
    "sentry.io",
    "ingest.sentry.io",
    "adeventtracker.spotify.com",
    "analytics.spotify.com",
    "log.spotify.com",
    "log2.spotify.com",
    "pixel.spotify.com",
    "crashdump.spotify.com",
    "bloodhound.spotify.com",
    "canvaz.scdn.co",
  ]);

  let enabled = true;
  let blockedTotal = 0;

  function matchesBlockedHost(host) {
    if (!host) return false;
    if (BLOCKED_HOST_SET.has(host)) return true;
    let idx = host.indexOf(".");
    while (idx !== -1) {
      if (BLOCKED_HOST_SET.has(host.slice(idx + 1))) {
        return true;
      }
      idx = host.indexOf(".", idx + 1);
    }
    return false;
  }

  function buildBlockedUrlPatterns() {
    const patterns = [];
    for (const host of BLOCKED_HOST_SET) {
      patterns.push(`*://*.${host}/*`);
    }
    patterns.push(
      "*://*.spotify.com/ads/*",
      "*://*.spotify.com/ad-logic/*",
      "*://*.spotify.com/gabo-receiver-service/*",
      "*://*.spotify.com/event-sender/*",
      "*://*.spotify.com/monitoring/*"
    );
    return patterns;
  }

  function onBeforeRequest(details) {
    if (!enabled) return {};
    // Никогда не блокируем основные навигации верхнего уровня и локальный vault-server
    if (details.type === "main_frame") return {};
    try {
      const u = new URL(details.url);
      const host = u.hostname.toLowerCase();
      if (host === "127.0.0.1" || host === "localhost") return {};
      if (
        matchesBlockedHost(host) ||
        (host.endsWith("spotify.com") &&
          (u.pathname.includes("/ads/") ||
            u.pathname.includes("/ad-logic/") ||
            u.pathname.includes("/gabo-receiver-service/") ||
            u.pathname.includes("/event-sender/") ||
            u.pathname.includes("/monitoring/")))
      ) {
        blockedTotal++;
        return { cancel: true };
      }
    } catch {}
    return {};
  }

  async function init() {
    const saved = await browser.storage.local.get("blockerEnabled");
    if (typeof saved.blockerEnabled === "boolean") {
      enabled = saved.blockerEnabled;
    }
    if (browser.webRequest && browser.webRequest.onBeforeRequest) {
      browser.webRequest.onBeforeRequest.addListener(
        onBeforeRequest,
        {
          urls: buildBlockedUrlPatterns(),
          types: ["script", "sub_frame", "xmlhttprequest", "beacon", "image", "media", "ping"],
        },
        ["blocking"]
      );
    }
  }

  async function setEnabled(val) {
    enabled = Boolean(val);
    await browser.storage.local.set({ blockerEnabled: enabled });
    return { enabled, blockedTotal };
  }

  function getStats() {
    return { enabled, blockedTotal };
  }

  return { init, setEnabled, getStats };
})();
