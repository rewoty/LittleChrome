// ============================================================================
// LittleChrome — Spotify Passive-Listening Frame, Timer & CSS Eco Throttler
// Runs ONLY on https://open.spotify.com/* at document_start.
// - Full 60 FPS native rAF + full CSS/WAAPI animations during active interaction.
// - After >= 2000ms hands-off (or immediately on window blur / tab hidden):
//   paces rAF & UI polling intervals (50..500ms) to 1000ms (~1 FPS), throttles
//   passive HTMLMediaElement timeupdate events to ~1 Hz, pauses CSS/WAAPI
//   animations & equaliser GIF, and stubs blocked telemetry endpoints with 200 OK.
// - Immediately flushes pending rAF/intervals and restores full 60 FPS on any
//   user input (pointer, wheel, keyboard, touch, click).
// ============================================================================
(() => {
  if (window.top !== window || location.hostname !== "open.spotify.com") return;
  if (window.__lcSpotifyEcoLoaded) return;
  window.__lcSpotifyEcoLoaded = true;

  const IDLE_THRESHOLD_MS = 2000;
  const PASSIVE_RAF_INTERVAL_MS = 1000;
  const IDLE_CLASS = "lc-spotify-idle";
  const STYLE_ID = "lc-spotify-eco-style";
  const TELEMETRY_URL_RE =
    /(?:\/gabo-receiver-service\/|\/event-sender\/|\/monitoring\/|(?:^|\/\/)(?:[^/]*\.)?(?:log2|adeventtracker)\.spotify\.com(?:[/?#:]|$))/i;

  let lastUserActivity = performance.now();
  let isIdle = false;
  let idleTimer = null;
  let flushPendingNow = null;
  let resumePacedIntervals = null;
  let lastTimeupdateForwardedAt = 0;
  const pausedWaapiAnims = new Set();

  function ensureEcoStyle() {
    const existing = document.getElementById(STYLE_ID);
    const cssText =
      `html.${IDLE_CLASS} *,\n` +
      `html.${IDLE_CLASS} *::before,\n` +
      `html.${IDLE_CLASS} *::after {\n` +
      `  animation-play-state: paused !important;\n` +
      `  transition-duration: 0s !important;\n` +
      `  transition-delay: 0s !important;\n` +
      `  backdrop-filter: none !important;\n` +
      `  -webkit-backdrop-filter: none !important;\n` +
      `}\n` +
      `html.${IDLE_CLASS} img[src*="equaliser-animated"] {\n` +
      `  visibility: hidden !important;\n` +
      `}\n`;
    if (existing) {
      if (existing.textContent !== cssText) existing.textContent = cssText;
      return;
    }
    const target = document.head || document.documentElement;
    if (!target) return;
    const style = document.createElement("style");
    style.id = STYLE_ID;
    style.textContent = cssText;
    target.appendChild(style);
  }

  function pauseRunningWaapiAnimations() {
    try {
      const anims = typeof document.getAnimations === "function" ? document.getAnimations() : [];
      for (let i = 0; i < anims.length; i++) {
        const anim = anims[i];
        try {
          if (anim && anim.playState === "running") {
            anim.pause();
            if (pausedWaapiAnims.size < 256) {
              pausedWaapiAnims.add(anim);
            }
          }
        } catch {}
      }
    } catch {}
  }

  function resumePausedWaapiAnimations() {
    if (pausedWaapiAnims.size === 0) return;
    for (const anim of pausedWaapiAnims) {
      try {
        if (anim && anim.playState === "paused") {
          anim.play();
        }
      } catch {}
    }
    pausedWaapiAnims.clear();
  }

  function enterIdle(force = false) {
    if (idleTimer !== null) {
      clearTimeout(idleTimer);
      idleTimer = null;
    }
    if (!force && performance.now() - lastUserActivity < IDLE_THRESHOLD_MS) {
      scheduleIdleCheck();
      return;
    }
    if (force) {
      lastUserActivity = performance.now() - IDLE_THRESHOLD_MS - 1;
    }
    if (!isIdle) {
      isIdle = true;
      ensureEcoStyle();
      if (document.documentElement) {
        document.documentElement.classList.add(IDLE_CLASS);
      }
      pauseRunningWaapiAnimations();
    }
  }

  function exitIdle() {
    if (!isIdle) return;
    isIdle = false;
    lastTimeupdateForwardedAt = 0;
    if (document.documentElement) {
      document.documentElement.classList.remove(IDLE_CLASS);
    }
    resumePausedWaapiAnimations();
    if (flushPendingNow) {
      flushPendingNow();
    }
    if (resumePacedIntervals) {
      resumePacedIntervals();
    }
  }

  function scheduleIdleCheck() {
    if (idleTimer !== null) clearTimeout(idleTimer);
    const remaining = Math.max(50, IDLE_THRESHOLD_MS - (performance.now() - lastUserActivity));
    idleTimer = setTimeout(() => enterIdle(false), remaining);
  }

  function onUserActivity() {
    const now = performance.now();
    if (!isIdle && now - lastUserActivity < 250) {
      lastUserActivity = now;
      return;
    }
    lastUserActivity = now;
    if (isIdle) {
      exitIdle();
    } else if (flushPendingNow) {
      flushPendingNow();
    }
    scheduleIdleCheck();
  }

  for (const evt of ["pointerdown", "pointermove", "wheel", "keydown", "touchstart", "click"]) {
    window.addEventListener(evt, onUserActivity, { passive: true, capture: true });
  }

  window.addEventListener(
    "blur",
    () => {
      enterIdle(true);
    },
    { passive: true }
  );

  document.addEventListener(
    "visibilitychange",
    () => {
      if (document.hidden) {
        enterIdle(true);
      }
    },
    { passive: true }
  );

  // Capture-phase 1 Hz throttle for passive HTMLMediaElement timeupdate events while idle.
  // Never touches C++ audio/DRM, track start (<1.5s), seeking, paused state, or track end (<2.5s left).
  window.addEventListener(
    "timeupdate",
    (ev) => {
      if (!isIdle) return;
      const el = ev.target;
      if (!(el instanceof HTMLMediaElement)) return;
      if (el.paused || el.seeking) return;
      const cur = el.currentTime;
      if (!Number.isFinite(cur) || cur < 1.5) return;
      const dur = el.duration;
      if (Number.isFinite(dur) && dur - cur < 2.5) return;
      const now = performance.now();
      if (now - lastTimeupdateForwardedAt < 950) {
        ev.stopImmediatePropagation();
      } else {
        lastTimeupdateForwardedAt = now;
      }
    },
    true
  );

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", ensureEcoStyle, { once: true });
  } else {
    ensureEcoStyle();
  }
  scheduleIdleCheck();

  function extractRequestUrl(input) {
    try {
      if (typeof input === "string") return input;
      if (input && typeof input.url === "string") return input.url;
      if (input && typeof input.href === "string") return input.href;
    } catch {}
    return "";
  }

  function isSpotifyTelemetryUrl(url) {
    return typeof url === "string" && url.length > 0 && TELEMETRY_URL_RE.test(url);
  }

  // Wrap page-world APIs via Firefox Xray API (bypasses strict Spotify CSP with zero inline <script> tags).
  try {
    const pageWin = window.wrappedJSObject;
    if (pageWin && typeof exportFunction === "function") {
      pageWin.__lcSpotifyEcoActive = true;

      // 1. requestAnimationFrame / cancelAnimationFrame passive 1 Hz pacing
      if (
        typeof pageWin.requestAnimationFrame === "function" &&
        typeof pageWin.cancelAnimationFrame === "function" &&
        !pageWin.__lcSpotifyRafPatched
      ) {
        pageWin.__lcSpotifyRafPatched = true;
        const nativeRaf = pageWin.requestAnimationFrame;
        const nativeCancelRaf = pageWin.cancelAnimationFrame;

        let nextSynthId = 1000000000;
        let batchTimer = null;
        // Map<synthId, { cb, nativeId }>
        const pending = new Map();
        let dispatchedIds = [];

        const cleanupDispatched = exportFunction(() => {
          for (let i = 0; i < dispatchedIds.length; i++) {
            pending.delete(dispatchedIds[i]);
          }
          dispatchedIds = [];
        }, pageWin);

        flushPendingNow = () => {
          if (batchTimer !== null) {
            clearTimeout(batchTimer);
            batchTimer = null;
          }
          if (pending.size === 0) return;
          let scheduledAny = false;
          for (const [id, entry] of pending) {
            if (entry.nativeId !== 0) continue;
            try {
              entry.nativeId = nativeRaf.call(pageWin, entry.cb);
              dispatchedIds.push(id);
              scheduledAny = true;
            } catch {
              pending.delete(id);
            }
          }
          if (scheduledAny) {
            nativeRaf.call(pageWin, cleanupDispatched);
          }
        };

        const wrappedRaf = (cb) => {
          if (typeof cb !== "function") {
            return nativeRaf.call(pageWin, cb);
          }
          if (!isIdle && performance.now() - lastUserActivity < IDLE_THRESHOLD_MS) {
            return nativeRaf.call(pageWin, cb);
          }
          const id = nextSynthId++;
          if (nextSynthId >= 2000000000) nextSynthId = 1000000000;
          pending.set(id, { cb, nativeId: 0 });
          if (batchTimer === null) {
            batchTimer = setTimeout(flushPendingNow, PASSIVE_RAF_INTERVAL_MS);
          }
          return id;
        };

        const wrappedCancelRaf = (id) => {
          const entry = pending.get(id);
          if (entry) {
            pending.delete(id);
            if (entry.nativeId !== 0) {
              try {
                nativeCancelRaf.call(pageWin, entry.nativeId);
              } catch {}
            }
            if (pending.size === 0 && batchTimer !== null) {
              clearTimeout(batchTimer);
              batchTimer = null;
            }
            return;
          }
          nativeCancelRaf.call(pageWin, id);
        };

        exportFunction(wrappedRaf, pageWin, { defineAs: "requestAnimationFrame" });
        exportFunction(wrappedCancelRaf, pageWin, { defineAs: "cancelAnimationFrame" });
      }

      // 2. Idle-only setInterval pacing for UI polling intervals (50 <= delay < 500 -> 1000ms while idle)
      if (
        typeof pageWin.setInterval === "function" &&
        typeof pageWin.clearInterval === "function" &&
        !pageWin.__lcSpotifyIntervalPatched
      ) {
        pageWin.__lcSpotifyIntervalPatched = true;
        const nativeSetInterval = pageWin.setInterval;
        const nativeClearInterval = pageWin.clearInterval;

        let nextIntervalId = 1500000000;
        // Map<synthId, { fn, args, delay, timerId, cancelled }>
        const pacedIntervals = new Map();

        const runAndReschedule = (id, entry) => {
          entry.timerId = null;
          if (entry.cancelled || !pacedIntervals.has(id)) return;
          try {
            if (entry.args.length === 0) {
              entry.fn.call(pageWin);
            } else {
              entry.fn.apply(pageWin, entry.args);
            }
          } catch {}
          if (!entry.cancelled && pacedIntervals.has(id)) {
            schedulePacedInterval(id, entry);
          }
        };

        const schedulePacedInterval = (id, entry) => {
          if (entry.cancelled || !pacedIntervals.has(id)) return;
          const waitMs = isIdle ? PASSIVE_RAF_INTERVAL_MS : entry.delay;
          entry.timerId = setTimeout(() => runAndReschedule(id, entry), waitMs);
        };

        resumePacedIntervals = () => {
          for (const [id, entry] of pacedIntervals) {
            if (entry.cancelled) continue;
            if (entry.timerId !== null) {
              clearTimeout(entry.timerId);
              entry.timerId = null;
            }
            entry.timerId = setTimeout(
              () => runAndReschedule(id, entry),
              Math.min(entry.delay, 50)
            );
          }
        };

        const wrappedSetInterval = function (fn, delay, ...args) {
          const ms = Number(delay);
          if (
            typeof fn !== "function" ||
            !Number.isFinite(ms) ||
            ms < 50 ||
            ms >= 500
          ) {
            return args.length > 0
              ? nativeSetInterval.call(pageWin, fn, delay, ...args)
              : nativeSetInterval.call(pageWin, fn, delay);
          }
          const id = nextIntervalId++;
          if (nextIntervalId >= 2000000000) nextIntervalId = 1500000000;
          const entry = { fn, args, delay: ms, timerId: null, cancelled: false };
          pacedIntervals.set(id, entry);
          schedulePacedInterval(id, entry);
          return id;
        };

        const wrappedClearInterval = function (id) {
          const entry = pacedIntervals.get(id);
          if (entry) {
            entry.cancelled = true;
            pacedIntervals.delete(id);
            if (entry.timerId !== null) {
              clearTimeout(entry.timerId);
              entry.timerId = null;
            }
            return;
          }
          nativeClearInterval.call(pageWin, id);
        };

        exportFunction(wrappedSetInterval, pageWin, { defineAs: "setInterval" });
        exportFunction(wrappedClearInterval, pageWin, { defineAs: "clearInterval" });
      }

      // 3. Benign 200 OK stub for Spotify's blocked telemetry endpoints (prevents retry/error CPU churn)
      if (
        typeof pageWin.fetch === "function" &&
        typeof cloneInto === "function" &&
        !pageWin.__lcSpotifyFetchPatched
      ) {
        pageWin.__lcSpotifyFetchPatched = true;
        const nativeFetch = pageWin.fetch;
        const wrappedFetch = function (input, init) {
          try {
            if (isSpotifyTelemetryUrl(extractRequestUrl(input))) {
              const respInit = cloneInto(
                { status: 200, headers: { "Content-Type": "application/json" } },
                pageWin
              );
              return pageWin.Promise.resolve(new pageWin.Response("{}", respInit));
            }
          } catch {}
          return arguments.length > 1
            ? nativeFetch.call(pageWin, input, init)
            : nativeFetch.call(pageWin, input);
        };
        exportFunction(wrappedFetch, pageWin, { defineAs: "fetch" });
      }

      try {
        const pageNav = pageWin.navigator;
        if (
          pageNav &&
          typeof pageNav.sendBeacon === "function" &&
          !pageWin.__lcSpotifyBeaconPatched
        ) {
          pageWin.__lcSpotifyBeaconPatched = true;
          const nativeSendBeacon = pageNav.sendBeacon;
          const wrappedSendBeacon = function (url, data) {
            try {
              if (isSpotifyTelemetryUrl(extractRequestUrl(url))) {
                return true;
              }
            } catch {}
            return arguments.length > 1
              ? nativeSendBeacon.call(pageNav, url, data)
              : nativeSendBeacon.call(pageNav, url);
          };
          exportFunction(wrappedSendBeacon, pageNav, { defineAs: "sendBeacon" });
        }
      } catch {}
    }
  } catch {
    // Fallback gracefully if wrappedJSObject/exportFunction is unavailable
  }
})();
