// ============================================================================
// LittleChrome Parent-Process Bootstrap (выполняется лаунчером через Firefox RDP)
// 1. Глобальный ребрендинг всех настроек, меню и about:-страниц на LittleChrome.
// 2. Живое отображение потребления ОЗУ (RAM) каждой вкладки при наведении.
// 3. Chrome-подобный Memory Saver: автоусыпление неактивных вкладок,
//    пункт «Выгрузить вкладку» в контекстном меню и кнопка очистки ОЗУ на панели.
// ============================================================================
(function initLittleChromeRuntime() {
  if (globalThis.__littleChromeBootstrapped) {
    return "already_initialized";
  }
  globalThis.__littleChromeBootstrapped = true;

  const BRAND_NAME = "LittleChrome";
  const LC_ICON_SVG =
    "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAYAAABzenr0AAAAAXNSR0IArs4c6QAAAARnQU1BAACxjwv8YQUAAAAJcEhZcwAADsMAAA7DAcdvqGQAAAM9SURBVFhH7ZdLiM9RFMfHY8YjJTZEyYJSRJMNycJCIlIjZae8d7KwligLUeQRRSgLpSykbJSUYqa8hgyllAVZeOT9mPno+59z/p3/+d+f/6Rs5Fu3+597z/e87rnn/qat7V8AMMLm3cDpuPbXEYzvZRA/gPlx748ADNPI6xHB+FYz/s3mh8Bo7bfSUUSJlB0ChtvaNOAj8BMYsFk4Z3IjGxS1ghsx7yfb7yYlvgYcCal3+O9dLpsDKMKFgDHANWBHSPMUOWT7HbY2FngF9NuIcCc2ZDtFmGJF3Q5cNfJ221tnhuYlTlcwGNMf/9ZYCCwCxldmIkR63BSIeBRYHxROsizsAy4AV4BbwItgOGbCfz9WJoDz0VYTgCVG8PR9tdkLbDYwHdgCTA28cca9bPKC5J0rnASeAJsarRosNTcqUqlINPcAExKnIZ12XN9N3p3Q/A64DzwHRkWOExcEQ9G4w9P5yBuN8eSErqTuvTKzVtVvTuTC/GLzqkbrg4r222aMPsP3Ppv8DCtcOaChI3oGvAQ+Ja7gAZ7K9uXAzSBUQj4aQUfS4Q6YHl1XOeicCNfdm+2LqGsmZFJee2tneQmYaVw33m7zQZONzSnifbYvUpWwG38NbNZVzFyH935gmXFyxhz9mStyKfV+AxR1Z5Kvpz2u2dwZ+CUMRJ6TdU1qm0HQI7huMuqSzV3MEDKw2HiloIQPmSvyPduMJHfmDTCxFHVEeKB2Gi8fq+vry1yRYguO8L/3mJyqvikLFr2PPuPkDHhHPZv5UrDUhPK5eR2I3BXkZUjPrEa9twOHjZcDEdyh1XXDgajz7Q0GI7Tm6+py9XYc+Hojzph8lXHpeKqumfk1hJcvn50QM6NOdxE4AByy51tfRUJ23uE6t2W7NViBKa23TbAUhVC1LlTt+boamDLdXMjhDs/SNak4Cof2pFRRaXhxlSAdGnqI5pqNyu8B/yhZEbyuimooiNxaAVcad4S7vFI928iKsiobJUjWz1yv4pqouyWCE3PCKyl46r2i47pf1bje7S18yMYd4ThUnBuBu0FxKzywf1Y8kN+nvQqxWq3hLAeOAXesPXuB6bFSKz9hR1f7bM86/qOEX9zfzzu7NyaRAAAAAElFTkSuQmCC";

  // Очищаем устаревший перехват домашней/новой вкладки из прежней версии расширения,
  // чтобы домашняя страница всегда оставалась чистой (логотип LittleChrome + поиск, без виджетов)
  try {
    const hp = Services.prefs.getStringPref("browser.startup.homepage", "");
    if (hp.startsWith("moz-extension://") && hp.endsWith("/newtab.html")) {
      Services.prefs.clearUserPref("browser.startup.homepage");
    }
    if (Services.prefs.getBoolPref("browser.startup.homepage_override.extensionControlled", false)) {
      Services.prefs.clearUserPref("browser.startup.homepage_override.extensionControlled");
    }
    if (Services.prefs.getBoolPref("browser.newtab.extensionControlled", false)) {
      Services.prefs.clearUserPref("browser.newtab.extensionControlled");
    }
  } catch {}

  // Полное отключение всей телеметрии (вкл. ежедневный пинг использования) + режим «Только HTTPS» по умолчанию во всех окнах
  try {
    const defBranch = Services.prefs.getDefaultBranch("");
    // 1. Дефолт «Только HTTPS во всех окнах» (можно изменить пользователем в настройках — переносим однократно)
    defBranch.setBoolPref("dom.security.https_only_mode", true);
    defBranch.setBoolPref("dom.security.https_only_mode_pbm", true);
    defBranch.setBoolPref("dom.security.https_only_mode_ever_enabled", true);
    defBranch.setBoolPref("dom.security.https_only_mode_ever_enabled_pbm", true);
    if (!Services.prefs.getBoolPref("littlechrome.defaults.httpsOnlyAllWindowsV1", false)) {
      Services.prefs.setBoolPref("dom.security.https_only_mode", true);
      Services.prefs.setBoolPref("dom.security.https_only_mode_pbm", true);
      Services.prefs.setBoolPref("dom.security.https_only_mode_ever_enabled", true);
      Services.prefs.setBoolPref("dom.security.https_only_mode_ever_enabled_pbm", true);
      Services.prefs.setBoolPref("littlechrome.defaults.httpsOnlyAllWindowsV1", true);
    }
    // 2. Полное отключение телеметрии, Glean/Usage Ping, DAP, PPA, Crash Reports и Studies
    const zeroTelemetryBools = [
      ["datareporting.usage.uploadEnabled", false],
      ["datareporting.healthreport.uploadEnabled", false],
      ["datareporting.policy.dataSubmissionEnabled", false],
      ["toolkit.telemetry.enabled", false],
      ["toolkit.telemetry.unified", false],
      ["toolkit.telemetry.archive.enabled", false],
      ["toolkit.telemetry.bhrPing.enabled", false],
      ["toolkit.telemetry.newProfilePing.enabled", false],
      ["toolkit.telemetry.shutdownPingSender.enabled", false],
      ["toolkit.telemetry.shutdownPingSender.enabledFirstSession", false],
      ["toolkit.telemetry.firstShutdownPing.enabled", false],
      ["toolkit.telemetry.updatePing.enabled", false],
      ["toolkit.telemetry.user_characteristics_ping.opt-out", true],
      ["toolkit.telemetry.dap_enabled", false],
      ["toolkit.telemetry.coverage.opt-out", true],
      ["toolkit.coverage.opt-out", true],
      ["dom.private-attribution.submission.enabled", false],
      ["browser.ping-centre.telemetry", false],
      ["browser.newtabpage.activity-stream.telemetry", false],
      ["browser.newtabpage.activity-stream.feeds.telemetry", false],
      ["browser.newtabpage.activity-stream.telemetry.privatePing.enabled", false],
      ["browser.newtabpage.activity-stream.telemetry.structuredIngestion", false],
      ["browser.newtabpage.activity-stream.telemetry.ut.events", false],
      ["browser.search.serpEventTelemetry.enabled", false],
      ["browser.search.serpEventTelemetryCategorization.enabled", false],
      ["browser.urlbar.eventTelemetry.enabled", false],
      ["app.shield.optoutstudies.enabled", false],
      ["app.normandy.enabled", false],
      ["nimbus.rollouts.enabled", false],
      ["nimbus.telemetry.targetingContextEnabled", false],
      ["identity.fxaccounts.telemetry.clientAssociationPing.enabled", false],
      ["identity.fxaccounts.telemetry.clientInfoPing.enabled", false],
      ["browser.discovery.enabled", false],
      ["browser.crashReports.unsubmittedCheck.enabled", false],
      ["browser.crashReports.unsubmittedCheck.autoSubmit2", false],
      ["browser.tabs.crashReporting.sendReport", false],
      ["default-browser-agent.enabled", false],
    ];
    for (const [k, v] of zeroTelemetryBools) {
      try { if (Services.prefs.prefIsLocked(k)) Services.prefs.unlockPref(k); } catch {}
      try { defBranch.setBoolPref(k, v); } catch {}
      try { Services.prefs.setBoolPref(k, v); } catch {}
    }
    const zeroTelemetryStrings = [
      ["toolkit.telemetry.server", "data:,"],
      ["toolkit.telemetry.dap.leader.url", ""],
      ["toolkit.telemetry.dap.helper.url", ""],
      ["toolkit.coverage.endpoint.base", ""],
      ["breakpad.reportURL", ""],
    ];
    for (const [k, v] of zeroTelemetryStrings) {
      try { if (Services.prefs.prefIsLocked(k)) Services.prefs.unlockPref(k); } catch {}
      try { defBranch.setStringPref(k, v); } catch {}
      try { Services.prefs.setStringPref(k, v); } catch {}
    }
  } catch {}

  // ==================== 1. ГЛОБАЛЬНЫЙ РЕБРЕНДИНГ FLUENT (L10nRegistry) ====================
  try {
    const profileDir = Services.dirsvc.get("ProfD", Ci.nsIFile);
    const l10nRoot = profileDir.clone();
    l10nRoot.append("littlechrome-l10n");

    if (l10nRoot.exists() && typeof L10nFileSource !== "undefined" && typeof L10nRegistry !== "undefined") {
      const baseUri = Services.io.newFileURI(l10nRoot).spec;
      const prefix = baseUri.endsWith("/") ? baseUri : baseUri + "/";
      const src = new L10nFileSource(
        "littlechrome-brand-override",
        "app",
        ["ru", "en-US"],
        `${prefix}{locale}/`
      );
      L10nRegistry.getInstance().registerSources([src]);
    }
  } catch {}

  // ==================== 2. РЕБРЕНДИНГ ВСЕХ НАСТРОЕК, МЕНЮ И SHADOW DOM ====================
  const BRAND_RE =
    /\b(?:Mozilla\s+Firefox(?:\s+Developer\s+Edition|\s+Nightly)?|Firefox\s+Developer\s+Edition|Firefox\s+Nightly|Firefox\s+Develope(?:r)?|Firefox)\b/gi;

  function replaceBrandText(str) {
    if (!str || typeof str !== "string") return str;
    if (/firefox\.exe|mozilla\.org|addons\.mozilla/i.test(str)) {
      return str;
    }
    if (!/firefox/i.test(str)) return str;
    return str.replace(BRAND_RE, BRAND_NAME);
  }

  let activeCustomIconId = "default";
  let activeCustomIconLabel = "По умолчанию (LittleChrome)";
  let activeCustomIconDataUrl = "";

  function getActiveBrandIconUrl() {
    return activeCustomIconDataUrl || LC_ICON_SVG;
  }

  function isBrandIconUrl(url) {
    if (!url || typeof url !== "string") return false;
    return (
      url.includes("chrome://branding/content/icon") ||
      url.includes("chrome://branding/content/about-logo") ||
      url.includes("chrome://browser/skin/firefox") ||
      url.includes("firefox-dev") ||
      url.includes("kit-happy.svg") ||
      url.includes("kit-concerned.svg") ||
      url.includes("kit-holding-lock.svg") ||
      url.includes("kit-confetti.svg") ||
      url.includes("browser-icon") ||
      url.includes("custom-icon")
    );
  }

  const TEXT_ATTRS = ["label", "value", "tooltiptext", "title", "aria-label", "placeholder", "alt"];

  function rebrandElement(el) {
    if (!el || el.nodeType !== 1) return;

    for (const attr of TEXT_ATTRS) {
      if (el.hasAttribute && el.hasAttribute(attr)) {
        const cur = el.getAttribute(attr);
        const next = replaceBrandText(cur);
        if (next !== cur) {
          el.setAttribute(attr, next);
        }
      }
    }

    const activeIcon = getActiveBrandIconUrl();
    const docUri = String(el.ownerDocument?.documentURI || "");
    const skipDataImgForCsp =
      activeIcon.startsWith("data:") &&
      (docUri.startsWith("about:home") ||
        docUri.startsWith("about:newtab") ||
        docUri.startsWith("chrome://browser/content/spotlight.html"));
    if (!skipDataImgForCsp) {
      for (const imgAttr of ["src", "image", "iconsrc", "imagesrc"]) {
        if (el.hasAttribute && el.hasAttribute(imgAttr)) {
          const v = el.getAttribute(imgAttr);
          if (isBrandIconUrl(v)) {
            el.setAttribute(imgAttr, activeIcon);
            if (imgAttr === "imagesrc") {
              el.setAttribute("imagedisplay", "contain");
              try { el.imageSrc = activeIcon; } catch {}
            } else if (imgAttr === "iconsrc") {
              try { el.iconSrc = activeIcon; } catch {}
            }
          }
        }
      }
    }

    try {
      if (typeof el.label === "string" && /firefox/i.test(el.label)) {
        const next = replaceBrandText(el.label);
        if (next !== el.label) el.label = next;
      }
    } catch {}

    if (el.shadowRoot) {
      rebrandSubtree(el.shadowRoot);
    }
  }

  function rebrandSubtree(root) {
    if (!root) return;
    try {
      if (root.nodeType === 1) {
        rebrandElement(root);
      }
      const walker = (root.ownerDocument || root).createTreeWalker(root, 0x1 | 0x4);
      let node;
      while ((node = walker.nextNode())) {
        if (node.nodeType === 3) {
          const cur = node.nodeValue;
          const next = replaceBrandText(cur);
          if (next !== cur) node.nodeValue = next;
        } else if (node.nodeType === 1) {
          rebrandElement(node);
        }
      }
    } catch {}
  }

  function isTabDragActive(win) {
    const tc = win?.gBrowser?.tabContainer;
    return Boolean(tc && (tc.hasAttribute("movingtab") || tc.hasAttribute("lc-movingtab")));
  }

  function attachRebranderToDoc(doc) {
    if (!doc || doc.__lcRebrandAttached) return;
    const uri = doc.documentURI || "";
    if (
      !uri.startsWith("about:") &&
      !uri.startsWith("chrome://browser/") &&
      !uri.startsWith("chrome://global/")
    ) {
      return;
    }
    doc.__lcRebrandAttached = true;

    const win = doc.defaultView;
    const isBrowserChrome = uri.startsWith("chrome://browser/content/browser.xhtml");

    const runFull = () => {
      if (isBrowserChrome && isTabDragActive(win)) {
        return;
      }
      if (doc.title && /firefox/i.test(doc.title)) {
        doc.title = replaceBrandText(doc.title);
      }
      if (doc.documentElement) {
        rebrandSubtree(doc.documentElement);
      }
    };

    if (isBrowserChrome) {
      // Синхронно переименовываем заголовок окна на 0 мс (мгновенный брендинг LittleChrome),
      // а тяжёлый проход rebrandSubtree откладываем на 150 мс ради холодного старта < 2000 мс.
      if (doc.title && /firefox/i.test(doc.title)) {
        doc.title = replaceBrandText(doc.title);
      }
      if (win) {
        win.setTimeout(runFull, 150);
      }
    } else if (doc.readyState === "loading") {
      doc.addEventListener("DOMContentLoaded", runFull, { once: true });
    } else {
      runFull();
    }

    // Инъекция нативных настроек LittleChrome в about:preferences + фильтрация поиска в инкогнито + статус браузера по умолчанию
    const isPrefsPage = uri.startsWith("about:preferences") || uri.startsWith("about:settings");
    if (isPrefsPage) {
      hookPrefsShellService(win);
      const mountPrefs = () => {
        hookPrefsShellService(win);
        redirectLegacyGeneralPrefsHash(doc);
        injectAutoCleanPrefsUI(doc);
        filterPrivateSearchDropdown(doc);
        syncDefaultBrowserPrefsUI(doc);
        syncBrowserIconPrefsUI(doc);
      };
      if (doc.readyState === "loading") {
        doc.addEventListener("DOMContentLoaded", mountPrefs, { once: true });
      } else {
        mountPrefs();
      }
      if (win) {
        // Используем таймер главного chrome-окна (не подвержен 5с троттлингу фоновых вкладок addTab!)
        const timerWin = () => Services.wm.getMostRecentWindow("navigator:browser") || win;
        const scheduleChrome = (fn, ms) => {
          const tw = timerWin();
          return tw ? tw.setTimeout(() => { if (!win.closed) fn(); }, ms) : null;
        };
        scheduleChrome(mountPrefs, 220);
        scheduleChrome(mountPrefs, 850);
        // Единственный лёгкий инкрементальный наблюдатель для about:preferences:
        // НИКОГДА не делает полный TreeWalker по всему DOM и не вызывает syncDefaultBrowserPrefsUI/HTTP на каждую мутацию!
        const pendingPrefsNodes = new Set();
        let prefsSyncTimer = null;
        let prefsMutating = false;
        let prefsObs = null;
        const flushPrefsIncremental = () => {
          prefsSyncTimer = null;
          if (win.closed || prefsMutating) return;
          prefsMutating = true;
          try {
            if (doc.title && /firefox/i.test(doc.title)) {
              doc.title = replaceBrandText(doc.title);
            }
            let budget = 80;
            for (const n of Array.from(pendingPrefsNodes)) {
              pendingPrefsNodes.delete(n);
              if (--budget < 0) break;
              if (!n || !n.isConnected) continue;
              if (n.nodeType === 3) {
                const cur = n.nodeValue;
                const next = replaceBrandText(cur);
                if (next !== cur) n.nodeValue = next;
              } else if (n.nodeType === 1) {
                rebrandSubtree(n);
              }
            }
            redirectLegacyGeneralPrefsHash(doc);
            applyDefaultBrowserDomState(doc);
            syncBrowserIconPrefsUI(doc);
          } finally {
            try { prefsObs?.takeRecords(); } catch {}
            prefsMutating = false;
          }
          if (pendingPrefsNodes.size > 0 && !prefsSyncTimer) {
            prefsSyncTimer = scheduleChrome(flushPrefsIncremental, 180);
          }
        };
        const schedulePrefsSync = (delay = 160) => {
          if (prefsSyncTimer) return;
          prefsSyncTimer = scheduleChrome(flushPrefsIncremental, delay);
        };
        try {
          prefsObs = new (win.MutationObserver || MutationObserver)((records) => {
            if (prefsMutating) return;
            let relevant = false;
            for (const rec of records) {
              if (rec.type === "childList") {
                for (const added of rec.addedNodes) {
                  if (added && (added.nodeType === 1 || added.nodeType === 3)) {
                    if (pendingPrefsNodes.size < 250) pendingPrefsNodes.add(added);
                    relevant = true;
                  }
                }
              } else if (rec.type === "attributes" && rec.target) {
                const a = rec.attributeName;
                if (a === "hidden" || a === "current-view" || a === "selected") {
                  relevant = true;
                } else if (a === "label" || a === "value" || a === "title") {
                  const v = rec.target.getAttribute ? rec.target.getAttribute(a) : "";
                  if (v && /firefox/i.test(v)) {
                    if (pendingPrefsNodes.size < 250) pendingPrefsNodes.add(rec.target);
                    relevant = true;
                  }
                }
              }
            }
            if (relevant) schedulePrefsSync(160);
          });
          if (doc.documentElement) {
            prefsObs.observe(doc.documentElement, {
              childList: true,
              subtree: true,
              attributes: true,
              attributeFilter: ["hidden", "current-view", "selected", "label", "value", "title"],
            });
          }
          win.addEventListener("unload", () => {
            try { prefsObs.disconnect(); } catch {}
          }, { once: true });
        } catch {}
        doc.addEventListener("click", () => schedulePrefsSync(120), true);
        win.addEventListener("hashchange", () => {
          schedulePrefsSync(40);
          scheduleChrome(() => syncBrowserIconPrefsUI(doc), 200);
        });
        win.addEventListener("focus", () => {
          refreshDefaultBrowserStatus(doc, false);
        });
        doc.addEventListener("visibilitychange", () => {
          if (doc.visibilityState === "visible") {
            refreshDefaultBrowserStatus(doc, false);
          }
        });
        scheduleChrome(runFull, 400);
      }
      applyBrowserThemeToDoc(doc, getActiveBrowserTheme());
      // Для about:preferences не вешаем второй тяжёлый full-DOM MutationObserver ниже!
      return;
    }
    if (uri.startsWith("about:home") || uri.startsWith("about:newtab")) {
      applyBrowserThemeToDoc(doc, getActiveBrowserTheme());
    }

    if (win && !isBrowserChrome) {
      win.setTimeout(runFull, 250);
      win.setTimeout(runFull, 900);
    }

    // Для главного окна browser.xhtml НИКОГДА не прогоняем полный TreeWalker по всему DOM
    // при каждой мутации — иначе на 165 Гц появляются микрофризы при перетаскивании вкладок!
    // Вместо этого точечно обрабатываем только реально добавленные/изменённые узлы.
    if (isBrowserChrome) {
      const pendingNodes = new Set();
      let flushTimer = null;

      const flushChromeNodes = () => {
        flushTimer = null;
        if (isTabDragActive(win)) {
          if (pendingNodes.size > 0 && win) {
            flushTimer = win.setTimeout(flushChromeNodes, 250);
          }
          return;
        }
        if (doc.title && /firefox/i.test(doc.title)) {
          doc.title = replaceBrandText(doc.title);
        }
        let budget = 60;
        for (const n of Array.from(pendingNodes)) {
          pendingNodes.delete(n);
          if (--budget < 0) break;
          if (!n || !n.isConnected) continue;
          if (n.nodeType === 3) {
            const cur = n.nodeValue;
            const next = replaceBrandText(cur);
            if (next !== cur) n.nodeValue = next;
          } else if (n.nodeType === 1) {
            rebrandElement(n);
          }
        }
      };

      try {
        const isMemSaverNode = (node) => {
          if (!node) return false;
          const el = node.nodeType === 1 ? node : node.parentElement;
          return Boolean(
            el && (el.id === "lc-memory-saver-btn" || (el.closest && el.closest("#lc-memory-saver-btn")))
          );
        };
        const obs = new (win ? win.MutationObserver : MutationObserver)((records) => {
          if (isTabDragActive(win)) return;
          for (const rec of records) {
            if (isMemSaverNode(rec.target)) continue;
            if (rec.type === "attributes" && rec.target) {
              const attrVal =
                rec.attributeName && rec.target.getAttribute
                  ? rec.target.getAttribute(rec.attributeName)
                  : "";
              if (attrVal && /firefox/i.test(attrVal)) {
                pendingNodes.add(rec.target);
              }
            } else if (rec.type === "childList") {
              for (const added of rec.addedNodes) {
                if (added && (added.nodeType === 1 || added.nodeType === 3) && !isMemSaverNode(added)) {
                  pendingNodes.add(added);
                }
              }
            }
          }
          if (pendingNodes.size > 0 && !flushTimer && win) {
            flushTimer = win.setTimeout(flushChromeNodes, 220);
          }
        });
        if (doc.documentElement) {
          obs.observe(doc.documentElement, {
            childList: true,
            subtree: true,
            attributes: true,
            attributeFilter: ["label", "value", "title"],
          });
        }
      } catch {}
      return;
    }

    // Для about:home / about:newtab не держим вечный subtree MutationObserver (исключает рост ОЗУ на домашней вкладке!)
    if (uri.startsWith("about:home") || uri.startsWith("about:newtab")) {
      return;
    }

    let scheduled = false;
    const schedule = () => {
      if (scheduled || !win) return;
      scheduled = true;
      win.setTimeout(() => {
        scheduled = false;
        runFull();
      }, 220);
    };

    try {
      const obs = new (win ? win.MutationObserver : MutationObserver)(() => schedule());
      if (doc.documentElement) {
        obs.observe(doc.documentElement, {
          childList: true,
          subtree: true,
          attributes: true,
          attributeFilter: ["label", "value", "src", "image", "title"],
        });
      }
    } catch {}
  }

  // ==================== 3. ПРОЦЕССЫ И ОЗУ (ChromeUtils.requestProcInfo) ====================
  let cachedProcInfo = null;
  let cachedProcTime = 0;
  let pendingProcPromise = null;

  async function getCachedProcInfo(force = false) {
    const now = Date.now();
    if (!force && cachedProcInfo && now - cachedProcTime < 1200) {
      return cachedProcInfo;
    }
    if (pendingProcPromise) {
      return pendingProcPromise;
    }
    pendingProcPromise = ChromeUtils.requestProcInfo()
      .then((info) => {
        cachedProcInfo = info;
        cachedProcTime = Date.now();
        pendingProcPromise = null;
        return info;
      })
      .catch(() => {
        pendingProcPromise = null;
        return cachedProcInfo;
      });
    return pendingProcPromise;
  }

  function formatRam(bytes) {
    if (!Number.isFinite(bytes) || bytes <= 0) return "0 МБ";
    const mb = bytes / (1024 * 1024);
    if (mb >= 1024) {
      return `${(mb / 1024).toFixed(2).replace(".", ",")} ГБ`;
    }
    return `${Math.round(mb)} МБ`;
  }

  function getTotalBrowserBytes(procInfo) {
    if (!procInfo) return 0;
    let total = procInfo.memory || 0;
    for (const c of procInfo.children || []) {
      total += c.memory || 0;
    }
    return total;
  }

  function getTabPid(tab) {
    try {
      const br = tab && tab.linkedBrowser;
      if (!br) return null;
      const pid =
        br.browsingContext?.currentWindowGlobal?.osPid ??
        br.frameLoader?.remoteTab?.osPid ??
        null;
      if (!pid || pid === getParentOsPid()) return null;
      return pid;
    } catch {
      return null;
    }
  }

  // ==================== «ВСЕГДА АКТИВНЫЕ ВКЛАДКИ» И МЯГКАЯ ЗАМОРОЗКА БЕЗ ПЕРЕЗАГРУЗКИ ====================
  const PREF_ALWAYS_ACTIVE_SITES = "littlechrome.memorySaver.alwaysActiveSites";

  function normalizeSiteHost(raw) {
    if (!raw || typeof raw !== "string") return "";
    let s = raw.trim().toLowerCase();
    if (!s) return "";
    try {
      if (s.includes("://")) {
        s = new URL(s).hostname.toLowerCase();
      } else {
        s = s.split("/")[0].split(":")[0];
      }
    } catch {}
    return s.replace(/^www\./, "");
  }

  function getTabHost(tab) {
    try {
      const spec = tab?.linkedBrowser?.currentURI?.spec || "";
      if (!spec || !/^https?:\/\//i.test(spec)) return "";
      return normalizeSiteHost(spec);
    } catch {
      return "";
    }
  }

  function getAlwaysActiveSites() {
    try {
      const raw = Services.prefs.getStringPref(PREF_ALWAYS_ACTIVE_SITES, "[]");
      const arr = JSON.parse(raw);
      if (Array.isArray(arr)) {
        return Array.from(new Set(arr.map(normalizeSiteHost).filter(Boolean)));
      }
    } catch {}
    return [];
  }

  function saveAlwaysActiveSites(list) {
    const clean = Array.from(new Set((list || []).map(normalizeSiteHost).filter(Boolean)));
    try {
      Services.prefs.setStringPref(PREF_ALWAYS_ACTIVE_SITES, JSON.stringify(clean));
    } catch {}
    refreshAllTabsAlwaysActiveBadges();
    notifyAlwaysActiveUI();
    return clean;
  }

  function isSiteAlwaysActive(host) {
    const h = normalizeSiteHost(host);
    if (!h) return false;
    return getAlwaysActiveSites().some((saved) => h === saved || h.endsWith(`.${saved}`));
  }

  function toggleAlwaysActiveSite(host) {
    const h = normalizeSiteHost(host);
    if (!h) return false;
    const cur = getAlwaysActiveSites();
    if (cur.includes(h)) {
      saveAlwaysActiveSites(cur.filter((x) => x !== h));
      return false;
    }
    saveAlwaysActiveSites([...cur, h]);
    return true;
  }

  const alwaysActiveSyncers = new Set();
  function notifyAlwaysActiveUI() {
    for (const fn of Array.from(alwaysActiveSyncers)) {
      try {
        fn();
      } catch {
        alwaysActiveSyncers.delete(fn);
      }
    }
  }

  function isTabAlwaysActive(tab) {
    if (!tab) return false;
    if (tab.hasAttribute("lc-always-active-manual")) return true;
    const host = getTabHost(tab);
    return Boolean(host && isSiteAlwaysActive(host));
  }

  function syncTabAlwaysActiveAttr(tab) {
    if (!tab) return;
    if (isTabAlwaysActive(tab)) {
      tab.setAttribute("lc-always-active", "true");
      if (tab.hasAttribute("lc-soft-frozen")) {
        wakeSoftFrozenTab(tab);
      }
    } else {
      tab.removeAttribute("lc-always-active");
    }
  }

  function refreshAllTabsAlwaysActiveBadges() {
    try {
      for (const bw of Services.wm.getEnumerator("navigator:browser")) {
        if (!bw?.gBrowser?.tabs) continue;
        for (const t of bw.gBrowser.tabs) {
          syncTabAlwaysActiveAttr(t);
        }
      }
    } catch {}
  }

  function enforceMinimalTabIcon(tab) {
    if (!tab) return;
    try {
      const img = tab.getAttribute("image") || "";
      const spec = tab.linkedBrowser?.currentURI?.spec || "";
      const isSystemPage =
        spec === "about:newtab" ||
        spec === "about:home" ||
        spec === "about:blank" ||
        spec.startsWith("about:preferences") ||
        spec.startsWith("about:settings");
      if (isBrandIconUrl(img) || (isSystemPage && (!img || isBrandIconUrl(img)))) {
        tab.setAttribute("image", LC_ICON_SVG);
        const iconEl = tab.querySelector?.(".tab-icon-image");
        if (iconEl && iconEl.getAttribute("src") !== LC_ICON_SVG) {
          iconEl.setAttribute("src", LC_ICON_SVG);
        }
      }
    } catch {}
  }

  function isTabSleeping(tab) {
    return Boolean(
      !tab ||
        tab.hasAttribute("pending") ||
        tab.hasAttribute("lc-sleeping") ||
        tab.hasAttribute("lc-soft-frozen") ||
        !tab.linkedPanel
    );
  }

  function isTabDiscardEligible(tab) {
    if (!tab || tab.selected || tab.pinned || tab.closing) return false;
    if (isTabAlwaysActive(tab)) return false;
    if (isTabSleeping(tab)) return false;
    if (tab.soundPlaying || tab.hasAttribute("soundplaying")) return false;
    try {
      const uri = tab.linkedBrowser?.currentURI?.spec || "";
      if (uri.startsWith("http://127.0.0.1:8765")) return false;
      if (uri === "about:blank" || uri === "about:newtab" || uri === "about:home") return false;
    } catch {}
    return true;
  }

  // Мягкая заморозка вкладки БЕЗ перезагрузки страницы и потери несохранённых данных:
  // переводит docShell вкладки в неактивное состояние (0% GPU/анимаций, фоновые таймеры 5с),
  // НЕ трогая внутренний br.renderLayers (которым владеет AsyncTabSwitcher Firefox 151!),
  // благодаря чему сохраняются DOM, формы, лёгкое TCP/WebSocket соединение и мгновенное переключение обратно!
  async function softFreezeTab(win, tab, procInfoOverride = null) {
    if (!tab || !win?.gBrowser || tab.closing || isTabAlwaysActive(tab)) {
      return false;
    }
    if (tab.selected) {
      const other = Array.from(win.gBrowser.tabs).find((t) => t !== tab && !t.closing);
      if (!other) return false;
      win.gBrowser.selectedTab = other;
    }
    try {
      const br = tab.linkedBrowser;
      if (br) {
        try { br.docShellIsActive = false; } catch {}
      }
      tab.setAttribute("lc-soft-frozen", "true");
      tab.setAttribute("lc-sleeping", "true");
      getSingleTabEstimatedBytes(win, tab, procInfoOverride)
        .then((savedBytes) => {
          if (savedBytes > 0 && tab.hasAttribute("lc-soft-frozen")) {
            tab.__lcSavedRamBytes = savedBytes;
          }
        })
        .catch(() => {});
      return true;
    } catch {
      return false;
    }
  }

  function wakeSoftFrozenTab(tab) {
    if (!tab) return;
    if (!tab.hasAttribute("lc-soft-frozen") && !tab.hasAttribute("lc-sleeping")) return;
    try {
      const br = tab.linkedBrowser;
      if (br) {
        try { br.docShellIsActive = true; } catch {}
      }
    } catch {}
    tab.removeAttribute("lc-soft-frozen");
    tab.removeAttribute("lc-sleeping");
    delete tab.__lcSavedRamBytes;
  }

  async function getSingleTabEstimatedBytes(win, tab, procInfo) {
    const pid = getTabPid(tab);
    const parentPid = getParentOsPid();
    if (!pid || (parentPid && pid === parentPid)) return 0;

    let shared = 0;
    try {
      for (const t of win.gBrowser.tabs) {
        if (!isTabSleeping(t) && getTabPid(t) === pid) shared++;
      }
    } catch {}

    // Основной путь: точный Private Working Set из Rust-движка (совпадает с Диспетчером задач)
    const rustMem = await fetchRustEngineMemory(false);
    if (rustMem && Array.isArray(rustMem.processes)) {
      const proc = rustMem.processes.find((p) => p && p.pid === pid);
      if (proc) {
        const privBytes =
          proc.private_ws_bytes > 0 ? proc.private_ws_bytes : proc.ws_bytes || 0;
        if (privBytes > 0) {
          return shared > 1 ? Math.round(privBytes / shared) : privBytes;
        }
      }
    }

    // Фоллбэк: ChromeUtils.requestProcInfo(), только если Rust-движок недоступен
    const info = procInfo || (await getCachedProcInfo());
    if (!info || pid === info.pid) return 0;
    const child = (info.children || []).find((c) => c.pid === pid);
    if (!child || typeof child.memory !== "number") return 0;
    return shared > 1 ? Math.round(child.memory / shared) : child.memory;
  }

  async function discardTabWithStats(win, tab, procInfoOverride = null) {
    if (!tab || !win.gBrowser || typeof win.gBrowser.discardBrowser !== "function") {
      return false;
    }
    if (tab.selected) {
      // Если пользователь вручную выгрузил активную вкладку — переключаемся на соседнюю
      const other = Array.from(win.gBrowser.tabs).find((t) => t !== tab && !t.closing);
      if (!other) return false;
      win.gBrowser.selectedTab = other;
    }
    const savedBytes = await getSingleTabEstimatedBytes(win, tab, procInfoOverride);
    if (savedBytes > 0) {
      tab.__lcSavedRamBytes = savedBytes;
    }
    try {
      win.gBrowser.discardBrowser(tab);
      tab.setAttribute("lc-sleeping", "true");
      return true;
    } catch {
      return false;
    }
  }

  function triggerAsyncCacheShed(purgeImages = false) {
    try {
      // При авто-сбросах (post_load / tray_restore) НЕ трогаем декодированные обложки и кэш картинок,
      // чтобы обложки Spotify прогружались мгновенно; сбрасываем только кучу JS/Gecko (`heap-minimize`).
      if (purgeImages) {
        try {
          Services.cache2.purgeFromMemory(Ci.nsICacheStorageService.PURGE_EVERYTHING);
        } catch {}
        try {
          const imgTools = Cc["@mozilla.org/image/tools;1"].getService(Ci.imgITools);
          imgTools.getImgCacheForDocument(null).clearCache(false);
        } catch {}
      }
      Services.obs.notifyObservers(null, "memory-pressure", "heap-minimize");
    } catch {}
  }

  function triggerHeapMinimize() {
    try {
      triggerAsyncCacheShed(true);
      if (typeof Cu !== "undefined") {
        Cu.forceGC();
        Cu.forceCC();
      }
    } catch {}
  }

  async function fetchOsWorkingSet(procInfo) {
    try {
      const info = procInfo || (await getCachedProcInfo(false));
      if (!info) return null;
      const pids = [];
      if (info.pid) pids.push(info.pid);
      for (const c of info.children || []) {
        if (c.pid) pids.push(c.pid);
      }
      if (pids.length === 0) return null;
      const resp = await fetch("http://127.0.0.1:8765/api/system/memory-stats", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ pids }),
      });
      if (!resp.ok) return null;
      const data = await resp.json();
      return Number.isFinite(data.working_set_bytes) ? data.working_set_bytes : null;
    } catch {
      return null;
    }
  }

  // ==================== ТЕМА ВСЕГО БРАУЗЕРА + ЦВЕТ АДРЕСНОЙ СТРОКИ (LIVE PUSH) ====================
  const PREF_BROWSER_THEME = "littlechrome.theme.mode";
  const PREF_DNS_PROVIDER = "littlechrome.dns.provider";
  const PREF_DNS_INITIALIZED = "littlechrome.dns.initialized";
  const DNS_PROVIDERS = {
    cloudflare: { label: "Cloudflare (1.1.1.1)", mode: 2, uri: "https://mozilla.cloudflare-dns.com/dns-query", bootstrap: "1.1.1.1" },
    google: { label: "Google (8.8.8.8)", mode: 2, uri: "https://dns.google/dns-query", bootstrap: "8.8.8.8" },
    opendns: { label: "OpenDNS (208.67.222.222)", mode: 2, uri: "https://doh.opendns.com/dns-query", bootstrap: "208.67.222.222" },
    system: { label: "Системный DNS (без DoH)", mode: 5, uri: "", bootstrap: "" },
  };
  const DOH_PROVIDER_LIST_JSON = JSON.stringify([
    {
      id: "cloudflare",
      uri: "https://mozilla.cloudflare-dns.com/dns-query",
      UIName: "Cloudflare (1.1.1.1)",
      http3First: true,
      autoDefault: true,
      canonicalName: "",
    },
    {
      id: "google",
      uri: "https://dns.google/dns-query",
      UIName: "Google (8.8.8.8)",
      http3First: true,
      autoDefault: false,
      canonicalName: "",
    },
    {
      id: "opendns",
      uri: "https://doh.opendns.com/dns-query",
      UIName: "OpenDNS (208.67.222.222)",
      http3First: false,
      autoDefault: false,
      canonicalName: "",
    },
  ]);
  const BUILTIN_DOH_URIS = new Set([
    "https://mozilla.cloudflare-dns.com/dns-query",
    "https://dns.google/dns-query",
    "https://doh.opendns.com/dns-query",
  ]);
  const TOR_ICON_SVG =
    "data:image/svg+xml," +
    encodeURIComponent(
      '<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="0 0 32 32">' +
        '<circle cx="16" cy="16" r="15" fill="#7D4698"/>' +
        '<circle cx="16" cy="16" r="11" fill="none" stroke="#FFFFFF" stroke-width="2" stroke-dasharray="17.3 17.3" transform="rotate(-90 16 16)"/>' +
        '<circle cx="16" cy="16" r="7" fill="none" stroke="#FFFFFF" stroke-width="2" stroke-dasharray="11 11" transform="rotate(-90 16 16)"/>' +
        '<circle cx="16" cy="16" r="3" fill="#FFFFFF"/>' +
      '</svg>'
    );

  function getSearchService() {
    try {
      const mod = ChromeUtils.importESModule("moz-src:///toolkit/components/search/SearchService.sys.mjs");
      if (mod && mod.SearchService) return mod.SearchService;
    } catch {}
    try {
      if (Services.search) return Services.search;
    } catch {}
    return null;
  }

  function ensureNativeDohProviders() {
    try {
      Services.prefs.setStringPref("doh-rollout.provider-list", DOH_PROVIDER_LIST_JSON);
      Services.prefs.setStringPref(
        "network.trr.default_provider_uri",
        "https://mozilla.cloudflare-dns.com/dns-query"
      );
      // Сбрасываем возможный региональный список (doh-rollout.<region>.provider-list),
      // чтобы DoHConfigController никогда не подставлял NextDNS вместо Google и OpenDNS.
      const homeRegion = Services.prefs.getStringPref("doh-rollout.home-region", "").trim().toLowerCase();
      if (homeRegion) {
        try {
          Services.prefs.clearUserPref(`doh-rollout.${homeRegion}.provider-list`);
        } catch {}
      }
      // Исправляем старую коллизию custom_uri == uri, из-за которой Firefox 151 перебрасывал на пустой «Другой URL»!
      const curCustom = Services.prefs.getStringPref("network.trr.custom_uri", "").trim();
      const curUri = Services.prefs.getStringPref("network.trr.uri", "").trim();
      if (
        (curCustom && BUILTIN_DOH_URIS.has(curCustom)) ||
        (curCustom && curCustom === curUri && BUILTIN_DOH_URIS.has(curUri)) ||
        curUri.toLowerCase().includes("nextdns")
      ) {
        Services.prefs.setStringPref("network.trr.custom_uri", " ");
      }
      if (curUri.toLowerCase().includes("nextdns")) {
        Services.prefs.setStringPref("network.trr.uri", DNS_PROVIDERS.opendns.uri);
        Services.prefs.setStringPref("network.trr.bootstrapAddr", DNS_PROVIDERS.opendns.bootstrap);
        Services.prefs.setStringPref(PREF_DNS_PROVIDER, "opendns");
      }
      if (!Services.prefs.getBoolPref(PREF_DNS_INITIALIZED, false)) {
        const hasExplicitMode = Services.prefs.prefHasUserValue("network.trr.mode");
        const hasExplicitProvider = Services.prefs.prefHasUserValue(PREF_DNS_PROVIDER);
        const active = hasExplicitMode || hasExplicitProvider ? getActiveDnsProvider() : "cloudflare";
        applyDnsProvider(active);
      } else {
        Services.tm.dispatchToMainThread(() => {
          try {
            const dohMod = ChromeUtils.importESModule("moz-src:///toolkit/components/doh/DoHConfig.sys.mjs");
            dohMod?.DoHConfigController?.notifyNewConfig?.();
          } catch {}
        });
      }
    } catch {}
  }

  let currentTheme = { version: 0, urlbar_bg: "", urlbar_border: "", urlbar_text: "", browser_theme: "" };

  function getActiveBrowserTheme() {
    if (currentTheme && currentTheme.browser_theme) return currentTheme.browser_theme;
    try {
      return Services.prefs.getStringPref(PREF_BROWSER_THEME, "system") || "system";
    } catch {
      return "system";
    }
  }

  function syncBrandIconCssOnDoc(doc) {
    if (!doc || !doc.documentElement) return;
    const url = getActiveBrandIconUrl();
    doc.documentElement.style.setProperty("--lc-brand-icon-url", `url("${url}")`);
    if (activeCustomIconId && activeCustomIconId !== "default") {
      doc.documentElement.setAttribute("data-lc-custom-icon", "true");
    } else {
      doc.documentElement.removeAttribute("data-lc-custom-icon");
    }
  }

  function applyBrowserThemeToDoc(doc, mode) {
    if (!doc || !doc.documentElement) return;
    if (!mode || mode === "system") {
      doc.documentElement.removeAttribute("data-lc-theme");
    } else {
      doc.documentElement.setAttribute("data-lc-theme", mode);
    }
    syncBrandIconCssOnDoc(doc);
  }

  function applyBrowserThemePrefs(mode) {
    const clean = ["system", "dark", "light", "amoled", "midnight", "emerald"].includes(mode) ? mode : "system";
    try {
      Services.prefs.setStringPref(PREF_BROWSER_THEME, clean);
      const contentOverride = clean === "light" ? 1 : clean === "system" ? 2 : 0;
      Services.prefs.setIntPref("layout.css.prefers-color-scheme.content-override", contentOverride);
      if (clean === "light") {
        Services.prefs.setIntPref("ui.systemUsesDarkTheme", 0);
      } else if (clean !== "system") {
        Services.prefs.setIntPref("ui.systemUsesDarkTheme", 1);
      } else {
        try { Services.prefs.clearUserPref("ui.systemUsesDarkTheme"); } catch {}
      }
    } catch {}
  }

  function applyDnsProvider(id) {
    const key = DNS_PROVIDERS[id] ? id : "cloudflare";
    const cfg = DNS_PROVIDERS[key];
    try {
      Services.prefs.setStringPref("doh-rollout.provider-list", DOH_PROVIDER_LIST_JSON);
      Services.prefs.setStringPref(PREF_DNS_PROVIDER, key);
      Services.prefs.setBoolPref(PREF_DNS_INITIALIZED, true);
      Services.prefs.setIntPref("network.trr.mode", cfg.mode);
      if (key === "system") {
        try { Services.prefs.clearUserPref("network.trr.uri"); } catch {}
        Services.prefs.setStringPref("network.trr.bootstrapAddr", "");
      } else {
        Services.prefs.setStringPref("network.trr.uri", cfg.uri);
        // ВАЖНО: пробел " " — нативный sentinel Firefox 151 (privacy.mjs:3775), чтобы НЕ перебрасывало на «Другой URL»!
        Services.prefs.setStringPref("network.trr.custom_uri", " ");
        Services.prefs.setStringPref("network.trr.bootstrapAddr", cfg.bootstrap);
      }
      Services.tm.dispatchToMainThread(() => {
        try {
          const dohMod = ChromeUtils.importESModule("moz-src:///toolkit/components/doh/DoHConfig.sys.mjs");
          dohMod?.DoHConfigController?.notifyNewConfig?.();
        } catch {}
      });
    } catch {}
    return key;
  }

  function getActiveDnsProvider() {
    try {
      const mode = Services.prefs.getIntPref("network.trr.mode", 2);
      if (mode === 5) return "system";
      const uri = Services.prefs.getStringPref("network.trr.uri", "").toLowerCase();
      if (uri.includes("dns.google")) return "google";
      if (uri.includes("opendns")) return "opendns";
      if (uri.includes("cloudflare")) return "cloudflare";
      if (mode === 0 && Services.prefs.prefHasUserValue("network.trr.mode")) return "system";
      const saved = Services.prefs.getStringPref(PREF_DNS_PROVIDER, "");
      if (saved && DNS_PROVIDERS[saved]) return saved;
    } catch {}
    return "cloudflare";
  }

  // ==================== ПОИСКОВЫЕ СИСТЕМЫ: TOR (.ONION) И ИНКОГНИТО ТОЛЬКО DDG/TOR ====================
  const PREF_SEARCH_ENGINES_VERSION = "littlechrome.searchEnginesVersion";
  const SEARCH_ENGINES_VERSION = 5;
  const TOR_SEARCH_URL = "http://127.0.0.1:8765/tor?q={searchTerms}";

  async function configureLittleChromeSearchEngines(force = false) {
    try {
      const ss = getSearchService();
      if (!ss) return false;
      if (typeof ss.init === "function") {
        await ss.init();
      }

      if (!force) {
        try {
          const curVer = Services.prefs.getIntPref(PREF_SEARCH_ENGINES_VERSION, 0);
          if (curVer >= SEARCH_ENGINES_VERSION) {
            const existing = await ss.getEngines();
            const tor = existing.find((e) => String(e.name || "").toLowerCase() === "tor" && !e.hidden);
            const torUrl = String(tor?.getSubmission?.("test")?.uri?.spec || "");
            const hasYandex = existing.some((e) => {
              const nm = String(e.name || "").toLowerCase();
              return !e.hidden && (nm.includes("yandex") || nm.includes("яндекс"));
            });
            if (tor && torUrl.includes("127.0.0.1:8765/tor") && !hasYandex) return true;
          }
        } catch {}
      }

      Services.prefs.setBoolPref("browser.search.separatePrivateDefault", true);
      Services.prefs.setBoolPref("browser.search.separatePrivateDefault.enabled", true);
      Services.prefs.setBoolPref("browser.search.separatePrivateDefault.ui.enabled", true);
      Services.prefs.setIntPref("network.cookie.cookieBehavior.pbmode", 2);
      Services.prefs.setBoolPref("browser.privatebrowsing.forceMediaMemoryCache", true);

      const engines = await ss.getEngines();
      for (const eng of engines) {
        const name = String(eng.name || "").toLowerCase();
        const id = String(eng.identifier || eng.id || "").toLowerCase();
        if (name.includes("yandex") || name.includes("яндекс") || id.includes("yandex")) {
          try { eng.hidden = true; } catch {}
          try { await ss.removeEngine(eng); } catch {}
        }
      }

      let freshEngines = await ss.getEngines();
      let torEngine = freshEngines.find((e) => String(e.name || "").toLowerCase() === "tor");
      if (torEngine) {
        // Мигрируем Tor на локальный Tor .onion шлюз (DuckDuckGo .onion + каталог Ahmia .onion + прямой переход на .onion)
        const oldSpec = String(torEngine.getSubmission?.("test")?.uri?.spec || "");
        if (!oldSpec.includes("127.0.0.1:8765/tor")) {
          try { await ss.removeEngine(torEngine); } catch {}
          torEngine = null;
        }
      }
      if (!torEngine) {
        try {
          if (typeof ss.addUserEngine === "function") {
            torEngine = await ss.addUserEngine({
              name: "Tor",
              url: TOR_SEARCH_URL,
              alias: "@tor",
            });
          } else if (typeof ss.addEngineWithDetails === "function") {
            torEngine = await ss.addEngineWithDetails("Tor", {
              template: TOR_SEARCH_URL,
              alias: "@tor",
            });
          }
        } catch {}
      }
      if (torEngine) {
        try { torEngine.hidden = false; } catch {}
        try {
          if (typeof torEngine._setIcon === "function") {
            await torEngine._setIcon(TOR_ICON_SVG, { override: true });
          } else if (typeof torEngine._addIconToMap === "function") {
            torEngine._addIconToMap(TOR_ICON_SVG, 32, true);
          }
        } catch {
          try {
            if (typeof torEngine._addIconToMap === "function") {
              torEngine._addIconToMap(TOR_ICON_SVG, 32, true);
            }
          } catch {}
        }
      }

      freshEngines = await ss.getEngines();
      const ddg = freshEngines.find((e) => String(e.name || "").toLowerCase().includes("duckduckgo"));
      const google = freshEngines.find((e) => String(e.name || "").toLowerCase() === "google");
      torEngine = freshEngines.find((e) => String(e.name || "").toLowerCase() === "tor");
      if (ddg) {
        try { ddg.hidden = false; } catch {}
      }

      const changeReason = ss.CHANGE_REASON?.USER ?? Ci.nsISearchService?.CHANGE_REASON_USER ?? 0;

      try {
        const curDef = await ss.getDefault();
        const defName = String(curDef?.name || "").toLowerCase();
        if (!curDef || defName.includes("yandex") || defName.includes("яндекс")) {
          if (google) await ss.setDefault(google, changeReason);
        }
      } catch {}

      try {
        const curPriv = await ss.getDefaultPrivate();
        const privName = String(curPriv?.name || "").toLowerCase();
        const allowedPrivate = privName.includes("duckduckgo") || privName === "tor";
        if (!allowedPrivate && (ddg || torEngine)) {
          await ss.setDefaultPrivate(ddg || torEngine, changeReason);
        }
      } catch {}

      // Помечаем миграцию завершённой ТОЛЬКО когда Tor реально присутствует в SearchService!
      if (torEngine) {
        try {
          Services.prefs.setIntPref(PREF_SEARCH_ENGINES_VERSION, SEARCH_ENGINES_VERSION);
        } catch {}
        return true;
      }
      return false;
    } catch {
      return false;
    }
  }

  function isAllowedIncognitoEngineName(name) {
    const lower = String(name || "").trim().toLowerCase();
    return lower === "tor" || lower.includes("duckduckgo");
  }

  // ==================== УДАЛЕНИЕ ВИДЖЕТОВ («Закладки», «Вкладки», «Журнал», «Действия») И КНОПОК ИЗ АДРЕСНОЙ СТРОКИ ====================
  const PREF_HIDDEN_LOCAL_MODES = "littlechrome.urlbar.hiddenLocalModes";
  const PREF_HIDE_RESTORE_WIDGETS = "littlechrome.urlbar.hideRestoreWidgets";
  const PREF_HIDE_SEARCH_SETTINGS = "littlechrome.urlbar.hideSearchSettings";
  const LOCAL_SEARCH_MODES_META = [
    { key: "bookmarks", pref: "browser.urlbar.shortcuts.bookmarks", btnClass: "search-button-bookmarks", settingId: "searchmode-bookmarks", label: "Закладки" },
    { key: "tabs", pref: "browser.urlbar.shortcuts.tabs", btnClass: "search-button-tabs", settingId: "searchmode-tabs", label: "Вкладки" },
    { key: "history", pref: "browser.urlbar.shortcuts.history", btnClass: "search-button-history", settingId: "searchmode-history", label: "Журнал" },
    { key: "actions", pref: "browser.urlbar.shortcuts.actions", btnClass: "search-button-actions", settingId: "searchmode-actions", label: "Действия" },
  ];

  function getHideRestoreWidgets() {
    try {
      return Services.prefs.getBoolPref(PREF_HIDE_RESTORE_WIDGETS, false);
    } catch {
      return false;
    }
  }

  function getHideSearchSettings() {
    try {
      return Services.prefs.getBoolPref(PREF_HIDE_SEARCH_SETTINGS, false);
    } catch {
      return false;
    }
  }

  function refreshAllUrlbarSwitchersAndPrefs() {
    for (const bw of Services.wm.getEnumerator("navigator:browser")) {
      decorateUrlbarSearchSwitcher(bw);
      try {
        for (const t of bw.gBrowser?.tabs || []) {
          const cdoc = t.linkedBrowser?.contentDocument;
          if (cdoc && String(cdoc.documentURI || "").startsWith("about:preferences")) {
            decorateLocalShortcutsInPrefs(cdoc);
          }
        }
      } catch {}
    }
  }

  function setHideRestoreWidgets(hide) {
    try {
      Services.prefs.setBoolPref(PREF_HIDE_RESTORE_WIDGETS, Boolean(hide));
    } catch {}
    refreshAllUrlbarSwitchersAndPrefs();
  }

  function setHideSearchSettings(hide) {
    try {
      Services.prefs.setBoolPref(PREF_HIDE_SEARCH_SETTINGS, Boolean(hide));
    } catch {}
    refreshAllUrlbarSwitchersAndPrefs();
  }

  function getHiddenLocalModes() {
    try {
      const raw = Services.prefs.getStringPref(PREF_HIDDEN_LOCAL_MODES, "[]");
      const arr = JSON.parse(raw);
      if (Array.isArray(arr)) {
        return new Set(arr.filter((k) => LOCAL_SEARCH_MODES_META.some((m) => m.key === k)));
      }
    } catch {}
    return new Set();
  }

  function saveHiddenLocalModes(set) {
    const arr = Array.from(set).filter((k) => LOCAL_SEARCH_MODES_META.some((m) => m.key === k));
    try {
      Services.prefs.setStringPref(PREF_HIDDEN_LOCAL_MODES, JSON.stringify(arr));
      for (const m of LOCAL_SEARCH_MODES_META) {
        Services.prefs.setBoolPref(m.pref, !set.has(m.key));
      }
    } catch {}
    // Мгновенно обновляем выпадающий список во всех открытых окнах и на открытых страницах настроек
    refreshAllUrlbarSwitchersAndPrefs();
  }

  function setLocalModeHidden(key, hide) {
    const set = getHiddenLocalModes();
    if (hide) set.add(key);
    else set.delete(key);
    saveHiddenLocalModes(set);
  }

  function restoreAllLocalModes() {
    try {
      Services.prefs.setBoolPref(PREF_HIDE_RESTORE_WIDGETS, false);
      Services.prefs.setBoolPref(PREF_HIDE_SEARCH_SETTINGS, false);
    } catch {}
    saveHiddenLocalModes(new Set());
  }

  function resolveLocalModeKeyFromBtn(btn) {
    if (!btn || !btn.classList) return null;
    for (const m of LOCAL_SEARCH_MODES_META) {
      if (btn.classList.contains(m.btnClass)) return m.key;
    }
    const r = btn.dataset?.restrict || btn.getAttribute("data-restrict") || "";
    if (r === "*") return "bookmarks";
    if (r === "%") return "tabs";
    if (r === "^") return "history";
    if (r === ">") return "actions";
    return null;
  }

  function decorateUrlbarSearchSwitcher(win) {
    if (!win || win.__lcDecoratingUrlbarSwitcher) return;
    win.__lcDecoratingUrlbarSwitcher = true;
    try {
      const doc = win?.document;
      if (!doc) return;
      const list = doc.querySelector(".searchmode-switcher-panel-list");
      if (!list) return;
      const hiddenSet = getHiddenLocalModes();
      const localBtns = Array.from(list.querySelectorAll(".searchmode-switcher-local"));
      let visibleLocalCount = 0;

      for (const btn of localBtns) {
        const key = resolveLocalModeKeyFromBtn(btn);
        if (!key) continue;
        if (hiddenSet.has(key)) {
          if (!btn.hidden) btn.hidden = true;
          if (btn.style.display !== "none") btn.style.setProperty("display", "none", "important");
          continue;
        }
        visibleLocalCount++;
        if (btn.hidden) btn.hidden = false;
        if (btn.style.display === "none") btn.style.removeProperty("display");

        if (!btn.querySelector(".lc-local-mode-del")) {
          const delBtn = doc.createElementNS("http://www.w3.org/1999/xhtml", "span");
          delBtn.className = "lc-local-mode-del";
          delBtn.textContent = "×";
          delBtn.title = "Удалить этот виджет из адресной строки";
          const onDel = (ev) => {
            ev.preventDefault();
            ev.stopPropagation();
            ev.stopImmediatePropagation();
            setLocalModeHidden(key, true);
          };
          delBtn.addEventListener("mousedown", (ev) => {
            ev.preventDefault();
            ev.stopPropagation();
            ev.stopImmediatePropagation();
          }, true);
          delBtn.addEventListener("click", onDel, true);
          btn.appendChild(delBtn);
        }
      }

      // Если скрыты все 4 локальных виджета — скрываем лишний разделитель перед ними
      if (localBtns.length > 0) {
        const prevSep = localBtns[0]?.previousElementSibling;
        if (prevSep && (prevSep.localName === "hr" || prevSep.localName === "toolbarseparator" || prevSep.localName === "menuseparator")) {
          const wantHideSep = visibleLocalCount === 0;
          if (prevSep.hidden !== wantHideSep) prevSep.hidden = wantHideSep;
          if (wantHideSep && prevSep.style.display !== "none") prevSep.style.setProperty("display", "none", "important");
          else if (!wantHideSep && prevSep.style.display === "none") prevSep.style.removeProperty("display");
        }
      }

      // Компактная кнопка восстановления скрытых виджетов с возможностью её удаления (×)
      let restoreEl = list.querySelector(".lc-local-mode-restore");
      const hideRestore = getHideRestoreWidgets();
      if (hiddenSet.size > 0 && !hideRestore) {
        const wantText = `↩ Вернуть скрытые виджеты (${hiddenSet.size})`;
        if (!restoreEl) {
          restoreEl = doc.createElementNS("http://www.w3.org/1999/xhtml", "div");
          restoreEl.className = "lc-local-mode-restore";
          const lblSpan = doc.createElementNS("http://www.w3.org/1999/xhtml", "span");
          lblSpan.className = "lc-local-mode-restore-label";
          lblSpan.textContent = wantText;
          const delBtn = doc.createElementNS("http://www.w3.org/1999/xhtml", "span");
          delBtn.className = "lc-local-mode-del";
          delBtn.textContent = "×";
          delBtn.title = "Убрать пункт «Вернуть скрытые виджеты»";
          delBtn.addEventListener("mousedown", (ev) => {
            ev.preventDefault();
            ev.stopPropagation();
            ev.stopImmediatePropagation();
          }, true);
          delBtn.addEventListener("click", (ev) => {
            ev.preventDefault();
            ev.stopPropagation();
            ev.stopImmediatePropagation();
            setHideRestoreWidgets(true);
          }, true);
          restoreEl.append(lblSpan, delBtn);
          restoreEl.addEventListener("mousedown", (ev) => {
            ev.preventDefault();
            ev.stopPropagation();
          }, true);
          restoreEl.addEventListener("click", (ev) => {
            if (ev.target && ev.target.closest && ev.target.closest(".lc-local-mode-del")) return;
            ev.preventDefault();
            ev.stopPropagation();
            restoreAllLocalModes();
          }, true);
          const footerSep = list.querySelector(".searchmode-switcher-panel-footer-separator") || list.lastElementChild;
          if (footerSep && footerSep.parentNode === list) {
            list.insertBefore(restoreEl, footerSep);
          } else {
            list.appendChild(restoreEl);
          }
        } else {
          const lblSpan = restoreEl.querySelector(".lc-local-mode-restore-label");
          if (lblSpan) {
            if (lblSpan.textContent !== wantText) lblSpan.textContent = wantText;
          } else if (restoreEl.textContent !== wantText) {
            restoreEl.textContent = wantText;
          }
        }
        if (restoreEl.hidden) restoreEl.hidden = false;
      } else if (restoreEl) {
        restoreEl.remove();
      }

      // Кнопка «Настройки» внизу выпадающего списка — тоже с возможностью удаления (×)
      const hideSettings = getHideSearchSettings();
      const settingsBtn = list.querySelector(".searchmode-switcher-panel-search-settings-button");
      const footerSep = list.querySelector(".searchmode-switcher-panel-footer-separator");
      if (settingsBtn) {
        if (hideSettings) {
          if (!settingsBtn.hidden) settingsBtn.hidden = true;
          if (settingsBtn.style.display !== "none") settingsBtn.style.setProperty("display", "none", "important");
        } else {
          if (settingsBtn.hidden) settingsBtn.hidden = false;
          if (settingsBtn.style.display === "none") settingsBtn.style.removeProperty("display");
          if (!settingsBtn.querySelector(".lc-local-mode-del")) {
            const delBtn = doc.createElementNS("http://www.w3.org/1999/xhtml", "span");
            delBtn.className = "lc-local-mode-del";
            delBtn.textContent = "×";
            delBtn.title = "Убрать пункт «Настройки» из адресной строки";
            delBtn.addEventListener("mousedown", (ev) => {
              ev.preventDefault();
              ev.stopPropagation();
              ev.stopImmediatePropagation();
            }, true);
            delBtn.addEventListener("click", (ev) => {
              ev.preventDefault();
              ev.stopPropagation();
              ev.stopImmediatePropagation();
              setHideSearchSettings(true);
            }, true);
            settingsBtn.appendChild(delBtn);
          }
        }
      }
      if (footerSep) {
        if (footerSep.hidden !== hideSettings) footerSep.hidden = hideSettings;
        if (hideSettings && footerSep.style.display !== "none") {
          footerSep.style.setProperty("display", "none", "important");
        } else if (!hideSettings && footerSep.style.display === "none") {
          footerSep.style.removeProperty("display");
        }
      }
    } catch {} finally {
      win.__lcDecoratingUrlbarSwitcher = false;
    }
  }

  function decorateLocalShortcutsInPrefs(doc) {
    if (!doc || doc.__lcDecoratingLocalPrefs) return;
    doc.__lcDecoratingLocalPrefs = true;
    try {
      const hiddenSet = getHiddenLocalModes();
      const htmlNs = "http://www.w3.org/1999/xhtml";
      let anyRowFound = false;
      let engineListContainer = null;

      for (const m of LOCAL_SEARCH_MODES_META) {
        const ctrl =
          doc.getElementById(`setting-control-${m.settingId}`) ||
          doc.getElementById(m.settingId);
        if (!ctrl) continue;
        const boxItem =
          ctrl.localName === "moz-box-item"
            ? ctrl
            : ctrl.querySelector?.("moz-box-item") || doc.getElementById(m.settingId) || ctrl;
        anyRowFound = true;
        if (!engineListContainer) {
          engineListContainer = ctrl.closest?.("moz-box-group") || ctrl.parentElement;
        }

        const wantHidden = hiddenSet.has(m.key);
        if (wantHidden) {
          if (!ctrl.hidden) ctrl.hidden = true;
          if (ctrl.style.display !== "none") ctrl.style.setProperty("display", "none", "important");
          if (boxItem && boxItem !== ctrl) {
            if (!boxItem.hidden) boxItem.hidden = true;
            if (boxItem.style.display !== "none") boxItem.style.setProperty("display", "none", "important");
          }
        } else {
          if (ctrl.hidden) ctrl.hidden = false;
          if (ctrl.style.display === "none") ctrl.style.removeProperty("display");
          if (boxItem && boxItem !== ctrl) {
            if (boxItem.hidden) boxItem.hidden = false;
            if (boxItem.style.display === "none") boxItem.style.removeProperty("display");
          }
          if (boxItem && !boxItem.querySelector(".lc-del-local-shortcut")) {
            const delBtn = doc.createElementNS(htmlNs, "moz-button");
            delBtn.className = "lc-del-local-shortcut";
            delBtn.setAttribute("type", "icon");
            delBtn.setAttribute("slot", "actions");
            delBtn.setAttribute("iconsrc", "chrome://global/skin/icons/delete.svg");
            delBtn.setAttribute("title", `Удалить виджет «${m.label}» из адресной строки`);
            delBtn.setAttribute("aria-label", `Удалить «${m.label}»`);
            try { delBtn.iconSrc = "chrome://global/skin/icons/delete.svg"; } catch {}
            delBtn.addEventListener("click", (ev) => {
              ev.preventDefault();
              ev.stopPropagation();
              setLocalModeHidden(m.key, true);
            });
            boxItem.appendChild(delBtn);
          }
        }
      }

      if (anyRowFound && engineListContainer) {
        let bar = doc.getElementById("lc-restore-local-shortcuts-bar");
        const hideRestore = getHideRestoreWidgets();
        const hideSettings = getHideSearchSettings();
        if (hiddenSet.size > 0 || hideRestore || hideSettings) {
          const parts = [];
          if (hiddenSet.size > 0) {
            const hiddenLabels = LOCAL_SEARCH_MODES_META
              .filter((m) => hiddenSet.has(m.key))
              .map((m) => m.label)
              .join(", ");
            parts.push(hiddenLabels);
          }
          if (hideRestore) parts.push("Вернуть виджеты");
          if (hideSettings) parts.push("Настройки");
          const wantText = `Скрытые пункты адресной строки: ${parts.join(", ")}`;
          if (!bar) {
            bar = doc.createElementNS(htmlNs, "div");
            bar.id = "lc-restore-local-shortcuts-bar";
            bar.className = "lc-restore-local-shortcuts-bar";
            const txt = doc.createElementNS(htmlNs, "span");
            txt.className = "lc-restore-local-shortcuts-text";
            txt.textContent = wantText;
            const btn = doc.createElementNS(htmlNs, "button");
            btn.type = "button";
            btn.className = "lc-restore-local-shortcuts-btn";
            btn.textContent = "↩ Восстановить все";
            btn.addEventListener("click", () => restoreAllLocalModes());
            bar.append(txt, btn);
            engineListContainer.insertAdjacentElement("afterend", bar);
          } else {
            const txtEl = bar.querySelector(".lc-restore-local-shortcuts-text");
            if (txtEl && txtEl.textContent !== wantText) txtEl.textContent = wantText;
          }
          if (bar.hidden) bar.hidden = false;
        } else if (bar) {
          bar.remove();
        }
      }
    } catch (e) {
      globalThis.__lcLastPrefsErr = String(e);
    } finally {
      doc.__lcDecoratingLocalPrefs = false;
    }
  }

  function hookUrlbarSearchSwitcherForWindow(win) {
    try {
      const doc = win?.document;
      if (!doc || doc.__lcUrlbarLocalSwitcherHooked) return;
      doc.__lcUrlbarLocalSwitcherHooked = true;
      const attach = () => {
        const panel = doc.querySelector(".searchmode-switcher-panel");
        const list = doc.querySelector(".searchmode-switcher-panel-list");
        if (panel && !panel.__lcLocalHooked) {
          panel.__lcLocalHooked = true;
          panel.addEventListener("popupshowing", () => {
            decorateUrlbarSearchSwitcher(win);
            win.setTimeout(() => decorateUrlbarSearchSwitcher(win), 0);
            win.setTimeout(() => decorateUrlbarSearchSwitcher(win), 40);
          });
          panel.addEventListener("popupshown", () => decorateUrlbarSearchSwitcher(win));
        }
        if (list && !list.__lcLocalHooked) {
          list.__lcLocalHooked = true;
          list.addEventListener("rebuild", () => decorateUrlbarSearchSwitcher(win));
          let listDebounce = null;
          const obs = new win.MutationObserver(() => {
            if (win.__lcDecoratingUrlbarSwitcher || listDebounce) return;
            listDebounce = win.setTimeout(() => {
              listDebounce = null;
              decorateUrlbarSearchSwitcher(win);
            }, 30);
          });
          obs.observe(list, { childList: true, subtree: false });
        }
        decorateUrlbarSearchSwitcher(win);
      };
      attach();
      win.setTimeout(attach, 350);
      win.setTimeout(attach, 1200);
    } catch {}
  }

  function filterPrivateSearchDropdown(doc) {
    try {
      let inFilter = false;
      const filterSelectEl = (el, keepFn) => {
        if (!el) return;
        for (const opt of Array.from(el.querySelectorAll("moz-option, option"))) {
          const lbl = String(opt.getAttribute("label") || opt.label || opt.textContent || "").trim();
          const hide = !keepFn(lbl);
          if (opt.hidden !== hide) opt.hidden = hide;
          const wantDisp = hide ? "none" : "";
          if (opt.style.display !== wantDisp) {
            if (hide) opt.style.setProperty("display", "none", "important");
            else opt.style.removeProperty("display");
          }
        }
        if (el.shadowRoot) {
          for (const opt of Array.from(el.shadowRoot.querySelectorAll("option"))) {
            const lbl = String(opt.textContent || opt.label || "").trim();
            const hide = !keepFn(lbl);
            if (opt.hidden !== hide) opt.hidden = hide;
            if (opt.disabled !== hide) opt.disabled = hide;
            const wantDisp = hide ? "none" : "";
            if (opt.style.display !== wantDisp) {
              if (hide) opt.style.setProperty("display", "none", "important");
              else opt.style.removeProperty("display");
            }
          }
        }
        if (el.menupopup) {
          for (const item of Array.from(el.menupopup.children)) {
            const lbl = String(item.getAttribute("label") || item.label || "").trim();
            const hide = !keepFn(lbl);
            if (item.hidden !== hide) item.hidden = hide;
          }
        }
      };

      const applyNow = () => {
        if (inFilter) return;
        inFilter = true;
        try {
          const privList = doc.getElementById("defaultPrivateEngine");
          filterSelectEl(privList, (lbl) => isAllowedIncognitoEngineName(lbl));
          const normList = doc.getElementById("defaultEngineNormal") || doc.getElementById("defaultEngine");
          filterSelectEl(normList, (lbl) => {
            const low = lbl.toLowerCase();
            return !low.includes("yandex") && !low.includes("яндекс");
          });
          decorateLocalShortcutsInPrefs(doc);
          if (privList && !privList.__lcPrivateFilterObserved) {
            privList.__lcPrivateFilterObserved = true;
            const pwin = doc.defaultView;
            const MO = pwin ? pwin.MutationObserver : MutationObserver;
            let privTimer = null;
            const obs = new MO(() => {
              if (inFilter || privTimer || !pwin) return;
              privTimer = pwin.setTimeout(() => {
                privTimer = null;
                inFilter = true;
                try {
                  filterSelectEl(privList, (lbl) => isAllowedIncognitoEngineName(lbl));
                } finally {
                  inFilter = false;
                }
              }, 80);
            });
            obs.observe(privList, { childList: true, subtree: true });
          }
        } finally {
          inFilter = false;
        }
      };

      applyNow();
      // В Firefox 151 секция #search рендерится лениво через Lit при переходе на вкладку «Поиск»
      const mainPane = doc.getElementById("mainPrefPane");
      if (mainPane && !mainPane.__lcSearchPaneObserved) {
        mainPane.__lcSearchPaneObserved = true;
        const pwin = doc.defaultView;
        const MO = pwin ? pwin.MutationObserver : MutationObserver;
        let paneTimer = null;
        const paneObs = new MO(() => {
          if (inFilter || doc.__lcDecoratingLocalPrefs || paneTimer || !pwin) return;
          paneTimer = pwin.setTimeout(() => {
            paneTimer = null;
            if (
              doc.getElementById("defaultPrivateEngine") ||
              doc.getElementById("setting-control-searchmode-bookmarks") ||
              doc.getElementById("searchmode-bookmarks")
            ) {
              applyNow();
            }
          }, 150);
        });
        paneObs.observe(mainPane, { childList: true, subtree: true });
      }
    } catch {}
  }

  // ==================== ИНКОГНИТО: ЗАПРЕТ ВСЕХ РАЗРЕШЕНИЙ ВКЛАДОК + ЗАПРЕТ КУКИ + ТОЛЬКО DDG/TOR ====================
  const INCOGNITO_BLOCKED_PROMPT_IDS = new Set([
    "geolocation", "geo", "web-notifications", "desktop-notification",
    "webRTC-shareDevices", "screen", "persistent-storage", "midi",
    "xr", "canvas-permissions-prompt", "clipboard", "pointerLock",
    "autoplay-media", "eme-notification-icon", "storage-access",
    "localhost", "local-network", "speaker", "virtual-reality",
  ]);

  function filterIncognitoUrlbarSearchSwitcher(win) {
    try {
      const doc = win?.document;
      if (!doc) return;
      const list = doc.querySelector(".searchmode-switcher-panel-list");
      if (!list) return;
      for (const item of Array.from(list.querySelectorAll(".searchmode-switcher-installed, .searchmode-switcher-addEngine"))) {
        if (item.classList.contains("searchmode-switcher-addEngine")) {
          item.remove();
          continue;
        }
        const engName = item.dataset?.engineName || item.getAttribute("data-engine-name") || item.getAttribute("label") || "";
        if (!isAllowedIncognitoEngineName(engName)) {
          item.remove();
        }
      }
    } catch {}
  }

  function enforceIncognitoWindowHardening(win) {
    try {
      const pbu = win.PrivateBrowsingUtils || ChromeUtils.importESModule("resource://gre/modules/PrivateBrowsingUtils.sys.mjs").PrivateBrowsingUtils;
      if (!pbu || !pbu.isWindowPrivate(win)) return;

      try { Services.prefs.setIntPref("network.cookie.cookieBehavior.pbmode", 2); } catch {}
      // Убеждаемся, что Tor уже зарегистрирован до первого клика по переключателю поиска в инкогнито
      configureLittleChromeSearchEngines(false);

      // Жёстко оставляем ТОЛЬКО DuckDuckGo и Tor в выпадающем списке «Искать в:» адресной строки инкогнито
      const doc = win.document;
      if (doc && !doc.__lcIncognitoSwitcherHooked) {
        doc.__lcIncognitoSwitcherHooked = true;
        const hookSwitcher = () => {
          const panel = doc.querySelector(".searchmode-switcher-panel");
          const list = doc.querySelector(".searchmode-switcher-panel-list");
          if (panel && !panel.__lcHooked) {
            panel.__lcHooked = true;
            panel.addEventListener("popupshowing", () => {
              filterIncognitoUrlbarSearchSwitcher(win);
              win.setTimeout(() => filterIncognitoUrlbarSearchSwitcher(win), 0);
              win.setTimeout(() => filterIncognitoUrlbarSearchSwitcher(win), 40);
            });
            panel.addEventListener("popupshown", () => filterIncognitoUrlbarSearchSwitcher(win));
          }
          if (list && !list.__lcHooked) {
            list.__lcHooked = true;
            const obs = new win.MutationObserver(() => filterIncognitoUrlbarSearchSwitcher(win));
            obs.observe(list, { childList: true, subtree: false });
          }
          filterIncognitoUrlbarSearchSwitcher(win);
        };
        hookSwitcher();
        win.setTimeout(hookSwitcher, 300);
        win.setTimeout(hookSwitcher, 1200);
      }

      if (win.PopupNotifications && !win.PopupNotifications.__lcIncognitoWrapped) {
        win.PopupNotifications.__lcIncognitoWrapped = true;
        const origShow = win.PopupNotifications.show.bind(win.PopupNotifications);
        win.PopupNotifications.show = function (browser, id, message, anchorID, mainAction, secondaryActions, options) {
          const idStr = String(id || "").toLowerCase();
          const isPermPrompt =
            INCOGNITO_BLOCKED_PROMPT_IDS.has(id) ||
            /geo|notif|webrtc|camera|mic|storage|midi|xr|canvas|clip|autoplay|eme|perm/i.test(idStr);
          if (isPermPrompt) {
            try {
              if (Array.isArray(secondaryActions) && secondaryActions[0] && typeof secondaryActions[0].callback === "function") {
                secondaryActions[0].callback({ checkboxChecked: true });
              } else if (options && typeof options.eventCallback === "function") {
                options.eventCallback("dismissed");
              }
            } catch {}
            return null;
          }
          return origShow(browser, id, message, anchorID, mainAction, secondaryActions, options);
        };
      }
    } catch {}
  }

  // ==================== ПОЛНОЕ УДАЛЕНИЕ ВСЕХ ДАННЫХ БРАУЗЕРА ====================
  async function clearAllBrowserDataDesktop() {
    try {
      const flags =
        Ci.nsIClearDataService.CLEAR_ALL_COOKIES |
        Ci.nsIClearDataService.CLEAR_ALL_CACHES |
        Ci.nsIClearDataService.CLEAR_HISTORY |
        Ci.nsIClearDataService.CLEAR_DOWNLOADS |
        Ci.nsIClearDataService.CLEAR_DOM_STORAGES |
        Ci.nsIClearDataService.CLEAR_AUTH_CACHE |
        Ci.nsIClearDataService.CLEAR_PERMISSIONS |
        Ci.nsIClearDataService.CLEAR_SESSION_HISTORY |
        Ci.nsIClearDataService.CLEAR_FORGET_ABOUT_SITE_DATA;
      await new Promise((resolve) => {
        try {
          Services.clearData.deleteData(Ci.nsIClearDataService.CLEAR_ALL || flags, () => resolve());
        } catch {
          resolve();
        }
      });
    } catch {}

    try {
      for (const bwin of Services.wm.getEnumerator("navigator:browser")) {
        if (!bwin.gBrowser) continue;
        const fresh = bwin.gBrowser.addTrustedTab("about:home");
        bwin.gBrowser.selectedTab = fresh;
        for (const t of Array.from(bwin.gBrowser.tabs)) {
          if (t !== fresh) {
            try { bwin.gBrowser.removeTab(t, { animate: false }); } catch {}
          }
        }
      }
    } catch {}

    try {
      await minimizeMemoryNow(true);
    } catch {}
  }

  function applyUrlbarThemeToWindow(win, theme) {
    if (!win || !win.document || !win.document.documentElement) return;
    const mode = (theme && theme.browser_theme) || getActiveBrowserTheme();
    applyBrowserThemeToDoc(win.document, mode);
    try {
      if (win.gBrowser) {
        for (const t of win.gBrowser.tabs) {
          const cdoc = t.linkedBrowser?.contentDocument;
          if (cdoc) applyBrowserThemeToDoc(cdoc, mode);
        }
      }
    } catch {}
    const style = win.document.documentElement.style;
    if (theme && theme.urlbar_bg) {
      style.setProperty("--lc-custom-urlbar-bg", theme.urlbar_bg);
      style.setProperty(
        "--lc-custom-urlbar-hover",
        `color-mix(in srgb, ${theme.urlbar_bg} 88%, white 12%)`
      );
    } else {
      style.removeProperty("--lc-custom-urlbar-bg");
      style.removeProperty("--lc-custom-urlbar-hover");
    }
    if (theme && theme.urlbar_border) {
      style.setProperty("--lc-custom-urlbar-border", theme.urlbar_border);
    } else {
      style.removeProperty("--lc-custom-urlbar-border");
    }
    if (theme && theme.urlbar_text) {
      style.setProperty("--lc-custom-urlbar-text", theme.urlbar_text);
    } else {
      style.removeProperty("--lc-custom-urlbar-text");
    }
  }

  function applyUrlbarThemeEverywhere(theme) {
    currentTheme = theme || currentTheme;
    if (currentTheme && currentTheme.browser_theme) {
      applyBrowserThemePrefs(currentTheme.browser_theme);
    }
    for (const win of Services.wm.getEnumerator("navigator:browser")) {
      applyUrlbarThemeToWindow(win, currentTheme);
    }
  }

  function sleepMs(ms) {
    return new Promise((resolve) => {
      const w = Services.wm.getMostRecentWindow("navigator:browser");
      if (w) w.setTimeout(resolve, ms);
      else resolve();
    });
  }

  async function startThemeSyncLoop() {
    try {
      const resp = await fetch("http://127.0.0.1:8765/api/system/theme");
      if (resp.ok) {
        applyUrlbarThemeEverywhere(await resp.json());
      }
    } catch {}

    (async function pollThemeChanges() {
      while (true) {
        try {
          const resp = await fetch(
            `http://127.0.0.1:8765/api/system/theme/wait?v=${currentTheme.version || 0}`
          );
          if (resp.ok) {
            const next = await resp.json();
            if (next && next.version !== currentTheme.version) {
              applyUrlbarThemeEverywhere(next);
            }
          } else {
            await sleepMs(4000);
          }
        } catch {
          await sleepMs(4000);
        }
      }
    })();
  }

  // ==================== 3.2 ОПРЕДЕЛЕНИЕ БРАУЗЕРА ПО УМОЛЧАНИЮ (Windows 11 UserChoiceLatest / LittleChromeURL) ====================
  let lcDefaultBrowserKnown = false;
  let lcDefaultBrowserValue = false;
  let lcDefaultBrowserFetchedAt = 0;
  let lcShellSvcGlobalHooked = false;
  let lcDefaultBrowserFetchInFlight = null;

  async function openWindowsDefaultBrowserSettings(prefsDoc) {
    try {
      await fetch("http://127.0.0.1:8765/api/system/default-browser/open", {
        method: "POST",
        cache: "no-store",
      });
    } catch {}
    await sleepMs(1200);
    await refreshDefaultBrowserStatus(prefsDoc, true);
  }

  function hookGlobalShellService() {
    if (lcShellSvcGlobalHooked) return;
    const candidates = [
      "moz-src:///browser/components/shell/ShellService.sys.mjs",
      "resource:///modules/ShellService.sys.mjs",
    ];
    for (const url of candidates) {
      try {
        const mod = ChromeUtils.importESModule(url);
        const svc = mod?.ShellService;
        if (svc && typeof svc.isDefaultBrowser === "function") {
          if (!svc.__lcPatched) {
            const origIsDef = svc.isDefaultBrowser.bind(svc);
            const origSetDef = typeof svc.setDefaultBrowser === "function" ? svc.setDefaultBrowser.bind(svc) : null;
            try {
              svc.isDefaultBrowser = function (...args) {
                if (lcDefaultBrowserKnown) return lcDefaultBrowserValue;
                try {
                  return origIsDef(...args);
                } catch {
                  return false;
                }
              };
              svc.setDefaultBrowser = async function (...args) {
                try {
                  const r = await fetch("http://127.0.0.1:8765/api/system/default-browser/open", {
                    method: "POST",
                    cache: "no-store",
                  });
                  if (r.ok) {
                    await sleepMs(1200);
                    await refreshDefaultBrowserStatus(null);
                    return;
                  }
                } catch {}
                if (origSetDef) return origSetDef(...args);
              };
              svc.__lcPatched = true;
            } catch {}
          }
          lcShellSvcGlobalHooked = true;
          return;
        }
      } catch {}
    }
  }

  function hookPrefsShellService(pwin) {
    if (!pwin || pwin.__lcShellSvcWrapped) return;
    if (typeof pwin.getShellService !== "function") return;
    const origGetShellService = pwin.getShellService.bind(pwin);
    pwin.__lcShellSvcWrapped = true;
    pwin.getShellService = function () {
      const real = origGetShellService();
      if (!real) return real;
      if (real.__lcProxy) return real;
      try {
        return new Proxy(real, {
          get(target, prop) {
            if (prop === "__lcProxy") return true;
            if (prop === "isDefaultBrowser") {
              return (...args) => {
                if (lcDefaultBrowserKnown) return lcDefaultBrowserValue;
                try {
                  return target.isDefaultBrowser(...args);
                } catch {
                  return false;
                }
              };
            }
            if (prop === "setDefaultBrowser") {
              return async () => {
                await openWindowsDefaultBrowserSettings(pwin.document);
              };
            }
            const val = Reflect.get(target, prop, target);
            return typeof val === "function" ? val.bind(target) : val;
          },
        });
      } catch {
        return real;
      }
    };
  }

  function styleLittleChromePromoIcon(promoEl) {
    if (!promoEl) return;
    try {
      const curSrc = promoEl.getAttribute("imagesrc") || promoEl.imageSrc || "";
      if (!curSrc || curSrc.includes("kit-happy") || curSrc.includes("kit-concerned") || isBrandIconUrl(curSrc)) {
        promoEl.setAttribute("imagesrc", LC_ICON_SVG);
        promoEl.setAttribute("imagedisplay", "contain");
        try { promoEl.imageSrc = LC_ICON_SVG; } catch {}
      }
      const sr = promoEl.shadowRoot;
      if (sr && !sr.getElementById("lc-promo-icon-style")) {
        const st = promoEl.ownerDocument.createElementNS("http://www.w3.org/1999/xhtml", "style");
        st.id = "lc-promo-icon-style";
        st.textContent = `
          .image-container, .promo-image-container {
            display: flex !important;
            align-items: center !important;
            justify-content: center !important;
            min-width: 72px !important;
            max-width: 84px !important;
            padding: 12px !important;
            background: transparent !important;
          }
          .image-container img, .promo-image-container img, img.promo-image, img {
            width: 44px !important;
            height: 44px !important;
            object-fit: contain !important;
            border-radius: 10px !important;
          }
        `;
        sr.appendChild(st);
      }
    } catch {}
  }

  function applyDefaultBrowserDomState(doc) {
    if (!doc) return;
    const pwin = doc.defaultView;
    hookPrefsShellService(pwin);

    // Уведомляем Lit Preferences ТОЛЬКО при реальном изменении статуса (иначе возникает бесконечный цикл ререндеров!)
    if (lcDefaultBrowserKnown && pwin && doc.__lcLastEmittedDefaultVal !== lcDefaultBrowserValue) {
      doc.__lcLastEmittedDefaultVal = lcDefaultBrowserValue;
      try {
        const prefsObj = pwin.Preferences;
        if (prefsObj && typeof prefsObj.getSetting === "function") {
          for (const id of ["alwaysCheckDefault", "isDefaultPane", "isNotDefaultPane", "ipProtectionIsDefaultBrowser"]) {
            try {
              const s = prefsObj.getSetting(id);
              if (s && typeof s.emit === "function") s.emit("change");
              else if (s && typeof s.onChange === "function") s.onChange();
            } catch {}
          }
        }
      } catch {}
    }

    const setHiddenSafe = (el, hide) => {
      if (!el) return;
      if (el.hidden !== hide) el.hidden = hide;
      if (hide) {
        if (el.style.display !== "none") el.style.setProperty("display", "none", "important");
      } else if (el.style.display === "none") {
        el.style.removeProperty("display");
      }
    };

    // Приводим все группы defaultBrowser / defaultBrowserHome / defaultBrowserSync в соответствие с реальным статусом ОС
    // и заменяем рыжую лису Firefox на логотип LittleChrome
    const groups = doc.querySelectorAll(
      'setting-group[groupid="defaultBrowser"], setting-group[groupid="defaultBrowserHome"], setting-group[groupid="defaultBrowserSync"]'
    );
    const walkAndPatch = (root) => {
      if (!root) return;
      const promos = root.querySelectorAll ? root.querySelectorAll("moz-promo") : [];
      for (const promo of promos) {
        styleLittleChromePromoIcon(promo);
      }
      const controls = root.querySelectorAll ? root.querySelectorAll("setting-control, #isDefaultPane, #isNotDefaultPane") : [];
      for (const node of controls) {
        const sid = node.getAttribute?.("setting-id") || node.id || "";
        const innerPromo = node.matches?.("moz-promo")
          ? node
          : node.querySelector?.("moz-promo") || node.shadowRoot?.querySelector?.("moz-promo");
        if (innerPromo) styleLittleChromePromoIcon(innerPromo);

        if (lcDefaultBrowserKnown) {
          if (sid === "isDefaultPane") {
            setHiddenSafe(node, !lcDefaultBrowserValue);
          } else if (sid === "isNotDefaultPane") {
            setHiddenSafe(node, lcDefaultBrowserValue);
          }
        }

        if (node.shadowRoot) {
          walkAndPatch(node.shadowRoot);
        }
      }
      const setBtn = root.querySelector ? root.querySelector("#setDefaultButton") : null;
      if (setBtn && !setBtn.__lcWired) {
        setBtn.__lcWired = true;
        setBtn.addEventListener(
          "click",
          (ev) => {
            ev.preventDefault();
            ev.stopPropagation();
            ev.stopImmediatePropagation();
            openWindowsDefaultBrowserSettings(doc);
          },
          true
        );
      }
    };

    for (const grp of groups) {
      walkAndPatch(grp);
      if (grp.shadowRoot) walkAndPatch(grp.shadowRoot);
    }

    // Классические идентификаторы на случай fallback-рендера
    if (lcDefaultBrowserKnown) {
      const classicIs = doc.getElementById("isDefaultPane");
      const classicNot = doc.getElementById("isNotDefaultPane");
      if (classicIs) {
        setHiddenSafe(classicIs, !lcDefaultBrowserValue);
        styleLittleChromePromoIcon(classicIs);
      }
      if (classicNot) {
        setHiddenSafe(classicNot, lcDefaultBrowserValue);
        styleLittleChromePromoIcon(classicNot);
      }
    }
  }

  async function refreshDefaultBrowserStatus(prefsDoc, force = false) {
    if (!force && lcDefaultBrowserKnown && Date.now() - lcDefaultBrowserFetchedAt < 3000) {
      if (prefsDoc) applyDefaultBrowserDomState(prefsDoc);
      return lcDefaultBrowserValue;
    }
    if (lcDefaultBrowserFetchInFlight) {
      const val = await lcDefaultBrowserFetchInFlight;
      if (prefsDoc) applyDefaultBrowserDomState(prefsDoc);
      return val;
    }
    const req = (async () => {
      try {
        const resp = await fetch("http://127.0.0.1:8765/api/system/default-browser", {
          cache: "no-store",
        });
        if (resp.ok) {
          const data = await resp.json();
          if (data && data.ok) {
            lcDefaultBrowserKnown = true;
            lcDefaultBrowserValue = Boolean(data.is_default);
            lcDefaultBrowserFetchedAt = Date.now();
          }
        }
      } catch {}
      hookGlobalShellService();
      // Обновляем все открытые вкладки about:preferences
      try {
        for (const bw of Services.wm.getEnumerator("navigator:browser")) {
          for (const t of bw.gBrowser?.tabs || []) {
            const cdoc = t.linkedBrowser?.contentDocument;
            const curi = String(cdoc?.documentURI || "");
            if (cdoc && (curi.startsWith("about:preferences") || curi.startsWith("about:settings"))) {
              applyDefaultBrowserDomState(cdoc);
            }
          }
        }
      } catch {}
      if (prefsDoc) applyDefaultBrowserDomState(prefsDoc);
      return lcDefaultBrowserValue;
    })();
    lcDefaultBrowserFetchInFlight = req;
    try {
      return await req;
    } finally {
      if (lcDefaultBrowserFetchInFlight === req) {
        lcDefaultBrowserFetchInFlight = null;
      }
    }
  }

  function redirectLegacyGeneralPrefsHash(doc) {
    try {
      const pwin = doc?.defaultView;
      if (!pwin || String(pwin.location?.hash || "").toLowerCase() !== "#general") return;
      const genBtn = doc.getElementById("category-general");
      const genVisible = Boolean(
        genBtn &&
          !genBtn.hidden &&
          typeof genBtn.getBoundingClientRect === "function" &&
          genBtn.getBoundingClientRect().height > 0
      );
      if (genVisible) return;
      const nav = doc.querySelector("moz-page-nav, #categories");
      const homeBtn = doc.getElementById("category-home");
      if (typeof pwin.gotoPref === "function") {
        try { pwin.gotoPref("paneHome"); } catch {}
      }
      if (nav && nav.currentView !== "paneHome") {
        try { nav.currentView = "paneHome"; } catch {}
      }
      if (String(pwin.location?.hash || "").toLowerCase() === "#general") {
        try { pwin.location.hash = "#home"; } catch {}
      }
      if (homeBtn) {
        try { homeBtn.click(); } catch {}
      }
    } catch {}
  }

  function syncDefaultBrowserPrefsUI(doc) {
    if (!doc) return;
    hookGlobalShellService();
    hookPrefsShellService(doc.defaultView);
    applyDefaultBrowserDomState(doc);
    refreshDefaultBrowserStatus(doc);
  }

  // ==================== 3.3 СМЕНА ЗНАЧКА БРАУЗЕРА (.exe, Рабочий стол, Меню «Пуск», Панель задач, Окна) ====================
  const LC_ICON_PRESETS = [
    { id: "default", label: "По умолчанию", bg1: "#202124", bg2: "#3c4043", accent: "#8ab4f8", isDefault: true },
    { id: "minimal-dark", label: "Тёмный минимализм", bg1: "#111318", bg2: "#262b36", accent: "#e8eaed" },
    { id: "minimal-light", label: "Светлый", bg1: "#f1f3f4", bg2: "#dadce0", accent: "#202124", lightText: true },
    { id: "cobalt", label: "Кобальт", bg1: "#1a73e8", bg2: "#0d47a1", accent: "#ffffff" },
    { id: "emerald", label: "Изумруд", bg1: "#137333", bg2: "#0b4f24", accent: "#a8dab5" },
    { id: "crimson", label: "Рубин", bg1: "#c5221f", bg2: "#7a1210", accent: "#fad2cf" },
  ];

  function bytesToBase64(bytes) {
    let bin = "";
    const chunk = 0x8000;
    for (let i = 0; i < bytes.length; i += chunk) {
      bin += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
    }
    return btoa(bin);
  }

  function renderPresetIconToCanvas(doc, preset, size) {
    const htmlNs = "http://www.w3.org/1999/xhtml";
    const canvas = doc.createElementNS(htmlNs, "canvas");
    canvas.width = size;
    canvas.height = size;
    const ctx = canvas.getContext("2d");
    ctx.clearRect(0, 0, size, size);
    const pad = size * 0.06;
    const r = (size - pad * 2) / 2;
    const cx = size / 2;
    const cy = size / 2;
    const grad = ctx.createLinearGradient(0, 0, size, size);
    grad.addColorStop(0, preset.bg1);
    grad.addColorStop(1, preset.bg2);
    ctx.beginPath();
    ctx.arc(cx, cy, r, 0, Math.PI * 2);
    ctx.fillStyle = grad;
    ctx.fill();
    ctx.lineWidth = Math.max(1.5, size * 0.065);
    ctx.strokeStyle = preset.accent;
    ctx.beginPath();
    ctx.arc(cx, cy, r * 0.68, -Math.PI * 0.72, Math.PI * 0.72);
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(cx, cy, r * 0.28, 0, Math.PI * 2);
    ctx.fillStyle = preset.accent;
    ctx.fill();
    return canvas;
  }

  async function buildIconPayloadFromImageSource(doc, imgSource, iconId, label) {
    const htmlNs = "http://www.w3.org/1999/xhtml";
    const frames = [];
    for (const sz of [16, 32, 48, 64]) {
      const c = doc.createElementNS(htmlNs, "canvas");
      c.width = sz;
      c.height = sz;
      const ctx = c.getContext("2d");
      ctx.imageSmoothingEnabled = true;
      ctx.imageSmoothingQuality = "high";
      ctx.clearRect(0, 0, sz, sz);
      if (typeof imgSource === "function") {
        const srcCanvas = imgSource(sz);
        ctx.drawImage(srcCanvas, 0, 0, sz, sz);
      } else {
        const iw = imgSource.naturalWidth || imgSource.width || sz;
        const ih = imgSource.naturalHeight || imgSource.height || sz;
        const scale = Math.min(sz / iw, sz / ih);
        const dw = Math.max(1, Math.round(iw * scale));
        const dh = Math.max(1, Math.round(ih * scale));
        ctx.drawImage(imgSource, Math.floor((sz - dw) / 2), Math.floor((sz - dh) / 2), dw, dh);
      }
      const rgba = ctx.getImageData(0, 0, sz, sz).data;
      frames.push({ size: sz, rgba_base64: bytesToBase64(rgba) });
    }
    const c256 = doc.createElementNS(htmlNs, "canvas");
    c256.width = 256;
    c256.height = 256;
    const ctx256 = c256.getContext("2d");
    ctx256.imageSmoothingEnabled = true;
    ctx256.imageSmoothingQuality = "high";
    ctx256.clearRect(0, 0, 256, 256);
    if (typeof imgSource === "function") {
      ctx256.drawImage(imgSource(256), 0, 0, 256, 256);
    } else {
      const iw = imgSource.naturalWidth || imgSource.width || 256;
      const ih = imgSource.naturalHeight || imgSource.height || 256;
      const scale = Math.min(256 / iw, 256 / ih);
      const dw = Math.max(1, Math.round(iw * scale));
      const dh = Math.max(1, Math.round(ih * scale));
      ctx256.drawImage(imgSource, Math.floor((256 - dw) / 2), Math.floor((256 - dh) / 2), dw, dh);
    }
    const png256DataUrl = c256.toDataURL("image/png");
    const c64 = doc.createElementNS(htmlNs, "canvas");
    c64.width = 64;
    c64.height = 64;
    c64.getContext("2d").drawImage(c256, 0, 0, 64, 64);
    const previewDataUrl = c64.toDataURL("image/png");
    return {
      icon_id: iconId,
      label,
      preview_data_url: previewDataUrl,
      png256_base64: png256DataUrl,
      frames,
    };
  }

  async function refreshActiveCustomIcon() {
    try {
      const resp = await fetch("http://127.0.0.1:8765/api/system/icon", { cache: "no-store" });
      if (resp.ok) {
        const data = await resp.json();
        if (data && data.ok) {
          activeCustomIconId = data.icon_id || "default";
          activeCustomIconLabel = data.label || "По умолчанию (LittleChrome)";
          activeCustomIconDataUrl = data.preview_data_url || "";
          for (const bw of Services.wm.getEnumerator("navigator:browser")) {
            syncBrandIconCssOnDoc(bw.document);
            for (const t of bw.gBrowser?.tabs || []) {
              const cdoc = t.linkedBrowser?.contentDocument;
              if (cdoc && String(cdoc.documentURI || "").startsWith("about:preferences")) {
                syncBrowserIconPrefsUI(cdoc);
              }
            }
          }
        }
      }
    } catch {}
  }

  function patchIconImgsRecursive(root, activeUrl, allowGenericSvg = false) {
    if (!root) return;
    try {
      const nodes = root.querySelectorAll ? root.querySelectorAll("*") : [];
      for (const el of nodes) {
        if (el.localName === "img") {
          const s = el.getAttribute("src") || "";
          if (
            s !== activeUrl &&
            !el.classList.contains("lc-preset-thumb") &&
            (s.includes("firefox") ||
              s.includes("branding") ||
              s.includes("browser-icon") ||
              s.includes("custom-icon") ||
              s.includes("kit-") ||
              (allowGenericSvg && s.endsWith(".svg")))
          ) {
            el.setAttribute("src", activeUrl);
            el.style.objectFit = "contain";
            el.style.borderRadius = "6px";
          }
        } else {
          for (const attr of ["iconsrc", "imagesrc"]) {
            if (el.hasAttribute?.(attr)) {
              const v = el.getAttribute(attr) || "";
              if (
                v !== activeUrl &&
                (v.includes("firefox") ||
                  v.includes("branding") ||
                  v.includes("browser-icon") ||
                  v.includes("custom-icon") ||
                  v.includes("kit-"))
              ) {
                el.setAttribute(attr, activeUrl);
                try { if (attr === "iconsrc") el.iconSrc = activeUrl; } catch {}
                try { if (attr === "imagesrc") el.imageSrc = activeUrl; } catch {}
              }
            }
          }
        }
        if (el.shadowRoot) {
          patchIconImgsRecursive(el.shadowRoot, activeUrl, allowGenericSvg);
        }
      }
      if (root.shadowRoot) {
        patchIconImgsRecursive(root.shadowRoot, activeUrl, allowGenericSvg);
      }
    } catch {}
  }

  function syncBrowserIconPrefsUI(doc) {
    if (!doc) return;
    const pwin = doc.defaultView;
    const htmlNs = "http://www.w3.org/1999/xhtml";
    const activeUrl = getActiveBrandIconUrl();
    const isDefaultWhite = !activeCustomIconId || activeCustomIconId === "default";

    // 1. Заменяем логотип слева от заголовка «Настройки» в Shadow DOM (moz-page-nav > .page-nav-heading-wrapper > .logo)
    try {
      const nav = doc.querySelector("moz-page-nav, #categories");
      const navShadow = nav?.shadowRoot;
      if (navShadow) {
        let styleEl = navShadow.getElementById("lc-nav-logo-override");
        const cssText =
          `.page-nav-heading-wrapper > .logo {\n` +
          `  background: url("${activeUrl}") center / contain no-repeat !important;\n` +
          `  border-radius: 6px !important;\n` +
          `}\n` +
          (isDefaultWhite
            ? `@media (prefers-color-scheme: light) {\n` +
              `  .page-nav-heading-wrapper > .logo { filter: invert(1) !important; }\n` +
              `}\n`
            : "");
        if (!styleEl) {
          styleEl = doc.createElementNS(htmlNs, "style");
          styleEl.id = "lc-nav-logo-override";
          styleEl.textContent = cssText;
          navShadow.appendChild(styleEl);
        } else if (styleEl.textContent !== cssText) {
          styleEl.textContent = cssText;
        }
      }
    } catch {}

    // 2. Заменяем иконку Firefox ТОЛЬКО в карточке «Значок браузера» (оставляя стандартные иконки вкладок нетронутыми!)
    for (const el of doc.querySelectorAll('setting-group[groupid="browserIconEntry"]')) {
      patchIconImgsRecursive(el, activeUrl, true);
      if (el.shadowRoot) {
        patchIconImgsRecursive(el.shadowRoot, activeUrl, true);
      }
    }
    for (const el of doc.querySelectorAll('#category-about-firefox, moz-page-header')) {
      patchIconImgsRecursive(el, activeUrl, false);
      if (el.shadowRoot) {
        patchIconImgsRecursive(el.shadowRoot, activeUrl, false);
      }
    }

    // 2. На подстранице `#browserIcon` заменяем стандартные сетки лис Firefox на наш полноценный редактор иконки!
    const basicGroup = doc.querySelector('setting-group[groupid="browserIconBasic"]');
    const bonusGroup = doc.querySelector('setting-group[groupid="browserIconBonus"]');
    if (!basicGroup && !bonusGroup) return;

    if (basicGroup) {
      if (!basicGroup.hidden) basicGroup.hidden = true;
      if (basicGroup.style.display !== "none") basicGroup.style.setProperty("display", "none", "important");
    }
    if (bonusGroup) {
      if (!bonusGroup.hidden) bonusGroup.hidden = true;
      if (bonusGroup.style.display !== "none") bonusGroup.style.setProperty("display", "none", "important");
    }

    const hostParent = (basicGroup || bonusGroup).parentNode;
    if (!hostParent) return;

    let panel = doc.getElementById("lc-custom-icon-panel");
    const isOnBrowserIconView =
      String(pwin?.location?.hash || "").toLowerCase() === "#browsericon";

    if (!panel) {
      panel = doc.createElementNS(htmlNs, "section");
      panel.id = "lc-custom-icon-panel";
      panel.className = "lc-pref-card";
      panel.style.cssText =
        "margin-top:12px;padding:20px 22px;border-radius:12px;border:1px solid var(--in-content-box-border-color,rgba(128,128,128,.28));background:var(--in-content-box-background,rgba(128,128,128,.08));max-width:700px;";

      const hdr = doc.createElementNS(htmlNs, "div");
      hdr.style.cssText = "display:flex;align-items:center;gap:16px;margin-bottom:16px;";
      const curPreview = doc.createElementNS(htmlNs, "img");
      curPreview.id = "lc-icon-current-preview";
      curPreview.className = "lc-preset-thumb";
      curPreview.style.cssText =
        "width:56px;height:56px;border-radius:12px;object-fit:contain;background:rgba(128,128,128,.12);padding:6px;flex-shrink:0;";
      const hdrText = doc.createElementNS(htmlNs, "div");
      const title = doc.createElementNS(htmlNs, "h2");
      title.style.cssText = "margin:0 0 4px 0;font-size:18px;font-weight:600;";
      title.textContent = "Значок браузера LittleChrome";
      const sub = doc.createElementNS(htmlNs, "p");
      sub.id = "lc-icon-current-label";
      sub.style.cssText = "margin:0;font-size:13px;opacity:.8;";
      hdrText.append(title, sub);
      hdr.append(curPreview, hdrText);

      const desc = doc.createElementNS(htmlNs, "p");
      desc.style.cssText = "margin:0 0 16px 0;font-size:13px;opacity:.85;line-height:1.45;";
      desc.textContent =
        "Выберите готовый вариант или загрузите собственный файл (.ico, .png, .jpg, .webp, .svg). Значок автоматически обновится везде: в LittleChrome.exe, на Рабочем столе, в Меню «Пуск», на Панели задач и в окнах браузера.";

      const presetGrid = doc.createElementNS(htmlNs, "div");
      presetGrid.style.cssText =
        "display:grid;grid-template-columns:repeat(auto-fill,minmax(130px,1fr));gap:10px;margin-bottom:16px;";

      const statusEl = doc.createElementNS(htmlNs, "div");
      statusEl.id = "lc-icon-apply-status";
      statusEl.style.cssText = "margin-top:12px;font-size:13px;min-height:20px;opacity:.9;";

      const applyPayload = async (payload, isReset = false) => {
        statusEl.textContent = "⏳ Обновление значка (.exe, ярлыки, панель задач, реестр)…";
        try {
          const r = await fetch(
            isReset
              ? "http://127.0.0.1:8765/api/system/icon/reset"
              : "http://127.0.0.1:8765/api/system/icon",
            {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: isReset ? "{}" : JSON.stringify(payload),
            }
          );
          const data = await r.json();
          if (data && data.ok) {
            activeCustomIconId = data.icon_id || (isReset ? "default" : "custom");
            activeCustomIconLabel = data.label || "По умолчанию (LittleChrome)";
            activeCustomIconDataUrl = data.preview_data_url || "";
            statusEl.textContent = `✓ ${data.message || "Значок обновлён!"}`;
            updateIconPanelState();
          } else {
            statusEl.textContent = `Ошибка: ${data?.error || "не удалось обновить значок"}`;
          }
        } catch (err) {
          statusEl.textContent = `Ошибка связи с сервером: ${err}`;
        }
      };

      const presetButtons = [];
      for (const preset of LC_ICON_PRESETS) {
        const btn = doc.createElementNS(htmlNs, "button");
        btn.type = "button";
        btn.dataset.presetId = preset.id;
        btn.style.cssText =
          "display:flex;flex-direction:column;align-items:center;gap:8px;padding:12px 8px;border-radius:10px;border:1px solid var(--in-content-box-border-color,rgba(128,128,128,.3));background:var(--in-content-button-background,rgba(128,128,128,.1));color:inherit;cursor:pointer;transition:border-color 120ms,transform 120ms;";
        const thumb = doc.createElementNS(htmlNs, "img");
        thumb.className = "lc-preset-thumb";
        thumb.style.cssText = "width:40px;height:40px;border-radius:10px;object-fit:contain;";
        thumb.src = preset.isDefault
          ? LC_ICON_SVG
          : renderPresetIconToCanvas(doc, preset, 64).toDataURL("image/png");
        const lbl = doc.createElementNS(htmlNs, "span");
        lbl.style.cssText = "font-size:12px;font-weight:500;";
        lbl.textContent = preset.label;
        btn.append(thumb, lbl);
        btn.addEventListener("click", async () => {
          if (preset.isDefault) {
            await applyPayload(null, true);
          } else {
            const payload = await buildIconPayloadFromImageSource(
              doc,
              (sz) => renderPresetIconToCanvas(doc, preset, sz),
              preset.id,
              preset.label
            );
            await applyPayload(payload, false);
          }
        });
        presetGrid.appendChild(btn);
        presetButtons.push(btn);
      }

      const actionsRow = doc.createElementNS(htmlNs, "div");
      actionsRow.style.cssText = "display:flex;flex-wrap:wrap;align-items:center;gap:10px;";

      const fileInput = doc.createElementNS(htmlNs, "input");
      fileInput.id = "lc-custom-icon-file";
      fileInput.type = "file";
      fileInput.accept = ".ico,.png,.jpg,.jpeg,.webp,.svg,.bmp,image/*";
      fileInput.style.display = "none";

      const pickBtn = doc.createElementNS(htmlNs, "button");
      pickBtn.id = "lc-custom-icon-pick-btn";
      pickBtn.type = "button";
      pickBtn.textContent = "📁 Выбрать свой значок (.ico, .png, .jpg, .svg)";
      pickBtn.style.cssText =
        "padding:8px 16px;border-radius:8px;border:none;background:var(--in-content-primary-button-background,#0060df);color:var(--in-content-primary-button-text-color,#fff);font-weight:600;cursor:pointer;";
      pickBtn.addEventListener("click", () => fileInput.click());

      const resetBtn = doc.createElementNS(htmlNs, "button");
      resetBtn.id = "lc-custom-icon-reset-btn";
      resetBtn.type = "button";
      resetBtn.textContent = "↺ Сбросить по умолчанию";
      resetBtn.style.cssText =
        "padding:8px 14px;border-radius:8px;border:1px solid var(--in-content-box-border-color,rgba(128,128,128,.35));background:transparent;color:inherit;cursor:pointer;";
      resetBtn.addEventListener("click", () => applyPayload(null, true));

      fileInput.addEventListener("change", async () => {
        const file = fileInput.files && fileInput.files[0];
        fileInput.value = "";
        if (!file) return;
        statusEl.textContent = "⏳ Чтение изображения…";
        try {
          const dataUrl = await new Promise((resolve, reject) => {
            const fr = new pwin.FileReader();
            fr.onload = () => resolve(String(fr.result || ""));
            fr.onerror = () => reject(new Error("Не удалось прочитать файл"));
            fr.readAsDataURL(file);
          });
          const img = await new Promise((resolve, reject) => {
            const im = new pwin.Image();
            im.onload = () => resolve(im);
            im.onerror = () => reject(new Error("Формат файла не поддерживается"));
            im.src = dataUrl;
          });
          const cleanName = String(file.name || "Свой значок").replace(/\.[^.]+$/, "");
          const payload = await buildIconPayloadFromImageSource(doc, img, "custom", cleanName);
          await applyPayload(payload, false);
        } catch (err) {
          statusEl.textContent = `Ошибка загрузки файла: ${err.message || err}`;
        }
      });

      const updateIconPanelState = () => {
        const url = getActiveBrandIconUrl();
        if (curPreview.getAttribute("src") !== url) {
          curPreview.src = url;
        }
        const nextSub = `Активный значок: ${activeCustomIconLabel}`;
        if (sub.textContent !== nextSub) {
          sub.textContent = nextSub;
        }
        for (const b of presetButtons) {
          const active = b.dataset.presetId === activeCustomIconId;
          const wantBorder = active
            ? "var(--in-content-primary-button-background,#0060df)"
            : "var(--in-content-box-border-color,rgba(128,128,128,.3))";
          const wantShadow = active ? "0 0 0 2px rgba(0,96,223,.35)" : "none";
          if (b.style.borderColor !== wantBorder) b.style.borderColor = wantBorder;
          if (b.style.boxShadow !== wantShadow) b.style.boxShadow = wantShadow;
        }
        const entry = doc.querySelector('setting-group[groupid="browserIconEntry"]');
        if (entry) patchIconImgsRecursive(entry, url, true);
      };
      panel.__lcUpdateState = updateIconPanelState;

      actionsRow.append(pickBtn, resetBtn, fileInput);
      panel.append(hdr, desc, presetGrid, actionsRow, statusEl);
      hostParent.insertBefore(panel, basicGroup || bonusGroup);
    }

    if (typeof panel.__lcUpdateState === "function") {
      panel.__lcUpdateState();
    }
    const showPanel = isOnBrowserIconView;
    if (panel.hidden !== !showPanel) panel.hidden = !showPanel;
    if (showPanel) {
      if (panel.style.display === "none") panel.style.removeProperty("display");
    } else if (panel.style.display !== "none") {
      panel.style.setProperty("display", "none", "important");
    }
  }

  // ==================== 3.1 НАТИВНЫЙ RUST-ДВИЖОК ПАМЯТИ GECKO ====================
  let lastEngineContextJson = "";

  function getParentOsPid() {
    try {
      if (Services.appinfo && typeof Services.appinfo.processID === "number" && Services.appinfo.processID > 0) {
        return Services.appinfo.processID;
      }
    } catch {}
    return cachedProcInfo?.pid || null;
  }

  function pushEngineContext(win, overrides = {}) {
    try {
      const targetWin = win || Services.wm.getMostRecentWindow("navigator:browser");
      const parentPid = getParentOsPid();
      const activeTabPid = targetWin?.gBrowser?.selectedTab
        ? getTabPid(targetWin.gBrowser.selectedTab)
        : null;

      const audibleSet = new Set();
      for (const bw of Services.wm.getEnumerator("navigator:browser")) {
        if (!bw?.gBrowser?.tabs) continue;
        for (const t of bw.gBrowser.tabs) {
          if (t && (t.soundPlaying || t.hasAttribute("soundplaying"))) {
            const pid = getTabPid(t);
            if (pid) audibleSet.add(pid);
          }
        }
      }

      const extensionPids = [];
      for (const c of cachedProcInfo?.children || []) {
        if (c && c.pid && c.type === "extension") {
          extensionPids.push(c.pid);
        }
      }

      const dragging =
        overrides.dragging !== undefined
          ? Boolean(overrides.dragging)
          : Boolean(targetWin && isTabDragActive(targetWin));
      const minimized =
        overrides.minimized !== undefined
          ? Boolean(overrides.minimized)
          : Boolean(targetWin && targetWin.windowState === targetWin.STATE_MINIMIZED);
      const focused =
        overrides.focused !== undefined
          ? Boolean(overrides.focused)
          : Boolean(!minimized && Services.focus && Services.focus.activeWindow);
      const justRestored = Boolean(overrides.just_restored);

      const payload = {
        parent_pid: parentPid,
        active_tab_pid: activeTabPid,
        audible_pids: Array.from(audibleSet),
        extension_pids: extensionPids,
        dragging,
        focused,
        minimized,
        just_restored: justRestored,
      };
      const body = JSON.stringify(payload);
      if (!overrides.force && !justRestored && body === lastEngineContextJson) {
        return;
      }
      lastEngineContextJson = body;

      fetch("http://127.0.0.1:8765/api/engine/context", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body,
      }).catch(() => {});
    } catch {}
  }

  let cachedRustMem = null;
  let cachedRustMemAt = 0;
  let pendingRustMemPromise = null;
  let cachedRustSummary = null;
  let cachedRustSummaryAt = 0;
  let pendingRustSummaryPromise = null;

  function invalidateRustMemCache() {
    cachedRustMemAt = 0;
    cachedRustSummaryAt = 0;
  }

  async function fetchRustEngineMemory(force = false) {
    const now = Date.now();
    if (!force && cachedRustMem && now - cachedRustMemAt < 1500) {
      return cachedRustMem;
    }
    if (!force && pendingRustMemPromise) {
      return pendingRustMemPromise;
    }
    const url = force
      ? "http://127.0.0.1:8765/api/engine/memory?fresh=1"
      : "http://127.0.0.1:8765/api/engine/memory";
    const req = fetch(url, { cache: "no-store" })
      .then((resp) => (resp.ok ? resp.json() : null))
      .then((data) => {
        if (data && data.ok) {
          cachedRustMem = data;
          cachedRustMemAt = Date.now();
          return data;
        }
        return null;
      })
      .catch(() => null)
      .finally(() => {
        if (pendingRustMemPromise === req) {
          pendingRustMemPromise = null;
        }
      });
    pendingRustMemPromise = req;
    return req;
  }

  async function fetchRustEngineMemorySummary(force = false) {
    const now = Date.now();
    if (!force && cachedRustSummary && now - cachedRustSummaryAt < 1500) {
      return cachedRustSummary;
    }
    if (!force && pendingRustSummaryPromise) {
      return pendingRustSummaryPromise;
    }
    const url = force
      ? "http://127.0.0.1:8765/api/engine/memory?summary=1&fresh=1"
      : "http://127.0.0.1:8765/api/engine/memory?summary=1";
    const req = fetch(url, { cache: "no-store" })
      .then((resp) => (resp.ok ? resp.json() : null))
      .then((data) => {
        if (data && data.ok) {
          cachedRustSummary = data;
          cachedRustSummaryAt = Date.now();
          return data;
        }
        return null;
      })
      .catch(() => null)
      .finally(() => {
        if (pendingRustSummaryPromise === req) {
          pendingRustSummaryPromise = null;
        }
      });
    pendingRustSummaryPromise = req;
    return req;
  }

  async function requestOsWorkingSetTrim(procInfo, mode = "all") {
    try {
      const excludePids = [];
      if (mode !== "all") {
        const info = procInfo || cachedProcInfo;
        for (const c of info?.children || []) {
          if (c.pid && c.type === "gpu") excludePids.push(c.pid);
        }
      }
      // Основной путь — нативный Rust-движок (/api/engine/purge: ProcessMemoryPriority + K32EmptyWorkingSet)
      try {
        const engResp = await fetch("http://127.0.0.1:8765/api/engine/purge", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            mode: mode === "all" ? "all" : "background",
            exclude_pids: excludePids,
          }),
        });
        if (engResp.ok) {
          return await engResp.json();
        }
      } catch {}

      // Фоллбэк на старый эндпоинт, если запущен старый vault-server до перезапуска
      const info = procInfo || (await getCachedProcInfo(true));
      if (!info) return null;
      const pids = [];
      if ((mode === "all" || mode === "no-gpu") && info.pid) {
        pids.push(info.pid);
      }
      for (const c of info.children || []) {
        if (!c.pid) continue;
        if (mode !== "all" && c.type === "gpu") continue;
        pids.push(c.pid);
      }
      if (pids.length === 0) return null;
      const resp = await fetch("http://127.0.0.1:8765/api/system/trim-memory", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ pids }),
      });
      if (!resp.ok) return null;
      return await resp.json();
    } catch {
      return null;
    }
  }

  // ==================== 3.2 НАСТРАИВАЕМАЯ АВТООЧИСТКА ПАМЯТИ (about:preferences) ====================
  const PREF_AUTOCLEAN_ENABLED = "littlechrome.autoClean.enabled";
  const PREF_AUTOCLEAN_INTERVAL_LEGACY_MIN = "littlechrome.autoClean.intervalMinutes";
  const PREF_AUTOCLEAN_INTERVAL_SECS = "littlechrome.autoClean.intervalSeconds";
  // ВАЖНО: moz-page-nav-button.css передаёт ТОЛЬКО `-moz-context-properties: fill, fill-opacity` (НЕ stroke!).
  // Поэтому веник нарисован сплошным заполненным контуром `fill="context-fill"`, точно как системные иконки Firefox 151!
  const BROOM_ICON_SVG =
    "data:image/svg+xml," +
    encodeURIComponent(
      '<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="context-fill">' +
        '<path d="M19.36 2.72L20.78 4.14L14.55 10.36L13.14 8.95L19.36 2.72Z"/>' +
        '<path fill-rule="evenodd" clip-rule="evenodd" d="M11.72 8.24L15.26 11.78C13.6 15.1 11.1 18.2 7.2 21.3L2.7 16.8C5.8 12.9 8.9 10.4 11.72 8.24ZM5.4 16.9L7.1 18.6L10.5 15.2L9.4 14.1L5.4 16.9Z"/>' +
      '</svg>'
    );

  function formatIntervalRu(totalSec) {
    const s = Math.max(1, Math.round(totalSec || 0));
    const h = Math.floor(s / 3600);
    const m = Math.floor((s % 3600) / 60);
    const sec = s % 60;
    const parts = [];
    if (h > 0) parts.push(`${h} ч`);
    if (m > 0) parts.push(`${m} мин`);
    if (sec > 0 || parts.length === 0) parts.push(`${sec} сек`);
    return parts.join(" ");
  }

  function splitSecondsToUnit(totalSec) {
    const s = Math.max(5, Math.min(86400, Math.round(totalSec || 600)));
    if (s >= 3600 && s % 3600 === 0) return { value: s / 3600, unit: "hour" };
    if (s >= 60 && s % 60 === 0) return { value: s / 60, unit: "min" };
    return { value: s, unit: "sec" };
  }

  function getAutoCleanConfig() {
    let enabled = false;
    let intervalSeconds = 600;
    try {
      enabled = Services.prefs.getBoolPref(PREF_AUTOCLEAN_ENABLED, false);
    } catch {}
    try {
      if (Services.prefs.prefHasUserValue(PREF_AUTOCLEAN_INTERVAL_SECS)) {
        intervalSeconds = Services.prefs.getIntPref(PREF_AUTOCLEAN_INTERVAL_SECS, 600);
      } else if (Services.prefs.prefHasUserValue(PREF_AUTOCLEAN_INTERVAL_LEGACY_MIN)) {
        const legacyMin = Services.prefs.getIntPref(PREF_AUTOCLEAN_INTERVAL_LEGACY_MIN, 10);
        intervalSeconds = Math.max(1, legacyMin) * 60;
      }
    } catch {}
    intervalSeconds = Math.max(5, Math.min(86400, Math.round(intervalSeconds || 600)));
    return { enabled, intervalSeconds };
  }

  let autoCleanTimerId = null;
  let autoCleanTimerWin = null;
  let autoCleanNextAt = 0;
  let autoCleanLastSummary = "";
  const autoCleanPrefsSyncers = new Set();
  const autoCleanCountdownTickers = new Set();
  let autoCleanCountdownNsTimer = null;

  function ensureAutoCleanCountdownTicker() {
    if (autoCleanCountdownTickers.size === 0 || !autoCleanNextAt) {
      if (autoCleanCountdownNsTimer) {
        try { autoCleanCountdownNsTimer.cancel(); } catch {}
        autoCleanCountdownNsTimer = null;
      }
      return;
    }
    if (autoCleanCountdownNsTimer) return;
    try {
      const t = Cc["@mozilla.org/timer;1"].createInstance(Ci.nsITimer);
      autoCleanCountdownNsTimer = t;
      t.initWithCallback(
        () => {
          if (autoCleanCountdownTickers.size === 0 || !autoCleanNextAt) {
            try { t.cancel(); } catch {}
            if (autoCleanCountdownNsTimer === t) autoCleanCountdownNsTimer = null;
            return;
          }
          for (const fn of Array.from(autoCleanCountdownTickers)) {
            try {
              fn();
            } catch {
              autoCleanCountdownTickers.delete(fn);
            }
          }
        },
        1000,
        Ci.nsITimer.TYPE_REPEATING_SLACK
      );
    } catch {}
  }

  function notifyAutoCleanUI() {
    ensureAutoCleanCountdownTicker();
    for (const fn of Array.from(autoCleanPrefsSyncers)) {
      try {
        fn();
      } catch {
        autoCleanPrefsSyncers.delete(fn);
      }
    }
  }

  function clearAutoCleanTimer() {
    if (autoCleanTimerId && autoCleanTimerWin) {
      try {
        autoCleanTimerWin.clearTimeout(autoCleanTimerId);
      } catch {}
    }
    autoCleanTimerId = null;
    autoCleanTimerWin = null;
  }

  function rescheduleAutoClean(delayOverrideMs = null) {
    clearAutoCleanTimer();
    const cfg = getAutoCleanConfig();
    if (!cfg.enabled) {
      autoCleanNextAt = 0;
      notifyAutoCleanUI();
      return;
    }
    const win = Services.wm.getMostRecentWindow("navigator:browser");
    if (!win) return;

    const delayMs = delayOverrideMs != null ? delayOverrideMs : cfg.intervalSeconds * 1000;
    autoCleanNextAt = Date.now() + delayMs;
    autoCleanTimerWin = win;
    autoCleanTimerId = win.setTimeout(async () => {
      autoCleanTimerId = null;
      autoCleanTimerWin = null;
      if (!getAutoCleanConfig().enabled) {
        autoCleanNextAt = 0;
        notifyAutoCleanUI();
        return;
      }
      const targetWin = Services.wm.getMostRecentWindow("navigator:browser");
      if (!targetWin) return;
      if (isTabDragActive(targetWin)) {
        rescheduleAutoClean(5000);
        return;
      }
      try {
        if (typeof targetWin.__lcTriggerMemoryClean === "function") {
          await targetWin.__lcTriggerMemoryClean("auto");
        } else {
          await minimizeMemoryNow(true);
        }
      } catch {}
      rescheduleAutoClean();
    }, delayMs);

    notifyAutoCleanUI();
  }

  const autoCleanPrefObserver = {
    observe() {
      rescheduleAutoClean();
    },
  };
  try {
    Services.prefs.addObserver("littlechrome.autoClean.", autoCleanPrefObserver);
  } catch {}

  function injectAutoCleanPrefsUI(doc) {
    try {
      if (!doc || doc.getElementById("lc-autoclean-group")) return;
      const nav = doc.querySelector("moz-page-nav, #categories");
      const mainPane = doc.getElementById("mainPrefPane");
      if (!nav || !mainPane) return;

      const pwin = doc.defaultView;
      const htmlNs = "http://www.w3.org/1999/xhtml";

      // Если Firefox 151 открыл скрытую вкладку Sync или устаревший якорь #general — сразу переключаем на «Домашняя страница и запуск»
      const isLegacyGeneral =
        pwin?.location?.hash === "#general" && !doc.getElementById("category-general");
      if (
        (nav.currentView === "paneSync" && (!pwin?.location?.hash || pwin.location.hash === "#sync")) ||
        isLegacyGeneral
      ) {
        const homeBtn = doc.getElementById("category-home");
        if (homeBtn) {
          pwin.setTimeout(() => {
            try {
              if (nav.currentView === "paneSync" || (pwin.location.hash === "#general" && !doc.getElementById("category-general"))) {
                homeBtn.click();
              }
            } catch {}
          }, 30);
        }
      }

      // 1. Добавляем нативный пункт «Очистка памяти» с иконкой веника в боковое меню настроек
      let navBtn = doc.getElementById("category-lc-memory");
      if (!navBtn) {
        navBtn = doc.createElementNS(htmlNs, "moz-page-nav-button");
        navBtn.id = "category-lc-memory";
        navBtn.setAttribute("view", "paneLcMemory");
        navBtn.setAttribute("iconsrc", BROOM_ICON_SVG);
        try { navBtn.iconSrc = BROOM_ICON_SVG; } catch {}
        navBtn.textContent = "Очистка памяти";

        const homeBtn = doc.getElementById("category-home");
        if (homeBtn && homeBtn.nextSibling) {
          nav.insertBefore(navBtn, homeBtn.nextSibling);
        } else {
          nav.appendChild(navBtn);
        }
      } else {
        navBtn.setAttribute("iconsrc", BROOM_ICON_SVG);
        try { navBtn.iconSrc = BROOM_ICON_SVG; } catch {}
      }

      // 2. Создаём саму страницу настроек автоочистки памяти в #mainPrefPane
      const box = doc.createElementNS(htmlNs, "section");
      box.id = "lc-autoclean-group";
      box.setAttribute("data-category", "paneLcMemory");
      box.hidden = true;

      const pageHeader = doc.createElementNS(htmlNs, "h1");
      pageHeader.className = "lc-pref-page-heading";
      pageHeader.textContent = "🧹 Очистка памяти LittleChrome";

      const card = doc.createElementNS(htmlNs, "div");
      card.className = "lc-pref-card";

      const title = doc.createElementNS(htmlNs, "h2");
      title.className = "lc-pref-title";
      title.textContent = "Автоматическая очистка оперативной памяти";

      const desc = doc.createElementNS(htmlNs, "p");
      desc.className = "lc-pref-desc";
      desc.textContent =
        "Периодически запускает ту же полную очистку, что и кнопка в меню «трёх точек»: усыпляет фоновые вкладки без звука, сбрасывает кэши Gecko и сжимает память процессов через нативный Rust-движок.";

      const toggleRow = doc.createElementNS(htmlNs, "label");
      toggleRow.className = "lc-pref-check-row";
      const checkbox = doc.createElementNS(htmlNs, "input");
      checkbox.id = "lc-autoclean-enabled";
      checkbox.type = "checkbox";
      const checkLabel = doc.createElementNS(htmlNs, "span");
      checkLabel.textContent = "Включить автоматическую очистку памяти";
      toggleRow.append(checkbox, checkLabel);

      const intervalRow = doc.createElementNS(htmlNs, "div");
      intervalRow.className = "lc-pref-interval-row";

      const intervalLabel = doc.createElementNS(htmlNs, "label");
      intervalLabel.htmlFor = "lc-autoclean-preset";
      intervalLabel.textContent = "Интервал очистки:";

      const presetSelect = doc.createElementNS(htmlNs, "select");
      presetSelect.id = "lc-autoclean-preset";
      const presets = [
        [15, "Каждые 15 секунд"],
        [30, "Каждые 30 секунд"],
        [60, "Каждую 1 минуту"],
        [120, "Каждые 2 минуты"],
        [300, "Каждые 5 минут"],
        [600, "Каждые 10 минут"],
        [900, "Каждые 15 минут"],
        [1800, "Каждые 30 минут"],
        [3600, "Каждый 1 час"],
        [7200, "Каждые 2 часа"],
        [14400, "Каждые 4 часа"],
        [0, "Свой интервал…"],
      ];
      for (const [val, label] of presets) {
        const opt = doc.createElementNS(htmlNs, "option");
        opt.value = String(val);
        opt.textContent = label;
        presetSelect.appendChild(opt);
      }

      const customWrap = doc.createElementNS(htmlNs, "span");
      customWrap.className = "lc-pref-custom-wrap";
      const customLbl = doc.createElementNS(htmlNs, "span");
      customLbl.textContent = "Свой:";
      customLbl.style.opacity = "0.8";
      const customInput = doc.createElementNS(htmlNs, "input");
      customInput.id = "lc-autoclean-custom-val";
      customInput.type = "number";
      customInput.min = "1";
      customInput.max = "86400";
      customInput.step = "1";
      customInput.placeholder = "10";
      const unitSelect = doc.createElementNS(htmlNs, "select");
      unitSelect.id = "lc-autoclean-custom-unit";
      for (const [uVal, uLabel] of [
        ["sec", "Секунды"],
        ["min", "Минуты"],
        ["hour", "Часы"],
      ]) {
        const uOpt = doc.createElementNS(htmlNs, "option");
        uOpt.value = uVal;
        uOpt.textContent = uLabel;
        unitSelect.appendChild(uOpt);
      }
      const applyCustomBtn = doc.createElementNS(htmlNs, "button");
      applyCustomBtn.id = "lc-autoclean-custom-apply";
      applyCustomBtn.type = "button";
      applyCustomBtn.textContent = "Применить";
      applyCustomBtn.style.cssText =
        "padding:5px 11px;border-radius:6px;border:1px solid var(--in-content-box-border-color,rgba(128,128,128,.35));background:var(--in-content-button-background,rgba(128,128,128,.14));color:var(--in-content-text-color,inherit);cursor:pointer;";
      customWrap.append(customLbl, customInput, unitSelect, applyCustomBtn);

      intervalRow.append(intervalLabel, presetSelect, customWrap);

      const engineLine = doc.createElementNS(htmlNs, "div");
      engineLine.id = "lc-rust-engine-stats";
      engineLine.className = "lc-pref-engine-line";
      engineLine.textContent = "Rust-движок памяти Gecko: измерение…";

      const footerRow = doc.createElementNS(htmlNs, "div");
      footerRow.className = "lc-pref-footer";

      const cleanNowBtn = doc.createElementNS(htmlNs, "button");
      cleanNowBtn.id = "lc-autoclean-now-btn";
      cleanNowBtn.type = "button";
      cleanNowBtn.textContent = "🧹 Очистить память сейчас";

      const statusEl = doc.createElementNS(htmlNs, "span");
      statusEl.id = "lc-autoclean-status";
      statusEl.className = "lc-pref-status";

      footerRow.append(cleanNowBtn, statusEl);
      card.append(title, desc, toggleRow, intervalRow, engineLine, footerRow);

      // --- Карточка 2: DNS-сервер (Cloudflare / Google / OpenDNS / Системный) ---
      const dnsCard = doc.createElementNS(htmlNs, "div");
      dnsCard.className = "lc-pref-card";
      dnsCard.style.marginTop = "16px";
      const dnsTitle = doc.createElementNS(htmlNs, "h2");
      dnsTitle.className = "lc-pref-title";
      dnsTitle.textContent = "DNS-сервер (DNS-over-HTTPS)";
      const dnsRow = doc.createElementNS(htmlNs, "div");
      dnsRow.className = "lc-pref-interval-row";
      const dnsLabel = doc.createElementNS(htmlNs, "label");
      dnsLabel.textContent = "Сервер DNS:";
      const dnsSelect = doc.createElementNS(htmlNs, "select");
      for (const [id, info] of Object.entries(DNS_PROVIDERS)) {
        const opt = doc.createElementNS(htmlNs, "option");
        opt.value = id;
        opt.textContent = info.label;
        dnsSelect.appendChild(opt);
      }
      dnsSelect.value = getActiveDnsProvider();
      const dnsStatus = doc.createElementNS(htmlNs, "span");
      dnsStatus.className = "lc-pref-status";
      dnsSelect.addEventListener("change", () => {
        const applied = applyDnsProvider(dnsSelect.value);
        dnsStatus.textContent = `Применено: ${DNS_PROVIDERS[applied].label}`;
      });
      dnsRow.append(dnsLabel, dnsSelect, dnsStatus);
      dnsCard.append(dnsTitle, dnsRow);

      // --- Карточка 3: Поисковые системы (обычный и инкогнито) ---
      const searchCard = doc.createElementNS(htmlNs, "div");
      searchCard.className = "lc-pref-card";
      searchCard.style.marginTop = "16px";
      const searchTitle = doc.createElementNS(htmlNs, "h2");
      searchTitle.className = "lc-pref-title";
      searchTitle.textContent = "Поиск (обычный и инкогнито)";
      const searchDesc = doc.createElementNS(htmlNs, "p");
      searchDesc.className = "lc-pref-desc";
      searchDesc.textContent = "В режиме инкогнито доступны только DuckDuckGo и Tor.";
      const privSearchRow = doc.createElementNS(htmlNs, "div");
      privSearchRow.className = "lc-pref-interval-row";
      const privSearchLabel = doc.createElementNS(htmlNs, "label");
      privSearchLabel.textContent = "Поиск в инкогнито:";
      const privSearchSel = doc.createElementNS(htmlNs, "select");
      for (const [val, lbl] of [["duckduckgo", "DuckDuckGo"], ["tor", "Tor"]]) {
        const opt = doc.createElementNS(htmlNs, "option");
        opt.value = val;
        opt.textContent = lbl;
        privSearchSel.appendChild(opt);
      }
      const privSearchStatus = doc.createElementNS(htmlNs, "span");
      privSearchStatus.className = "lc-pref-status";
      (async () => {
        try {
          const ss = getSearchService();
          if (ss) {
            if (typeof ss.init === "function") await ss.init();
            const curPriv = await ss.getDefaultPrivate();
            privSearchSel.value = String(curPriv?.name || "").toLowerCase() === "tor" ? "tor" : "duckduckgo";
          }
        } catch {}
      })();
      privSearchSel.addEventListener("change", async () => {
        try {
          await configureLittleChromeSearchEngines(true);
          const ss = getSearchService();
          if (!ss) return;
          const all = await ss.getEngines();
          const target = privSearchSel.value === "tor"
            ? all.find((e) => String(e.name || "").toLowerCase() === "tor")
            : all.find((e) => String(e.name || "").toLowerCase().includes("duckduckgo"));
          if (target) {
            const reason = ss.CHANGE_REASON?.USER ?? Ci.nsISearchService?.CHANGE_REASON_USER ?? 0;
            await ss.setDefaultPrivate(target, reason);
            privSearchStatus.textContent = `В инкогнито: ${target.name}`;
          }
        } catch {}
      });
      privSearchRow.append(privSearchLabel, privSearchSel, privSearchStatus);

      // Статус сети Tor (.onion) + кнопки запуска/отключения по требованию (0 МБ ОЗУ в простое)
      const torRow = doc.createElementNS(htmlNs, "div");
      torRow.className = "lc-pref-interval-row";
      const torBtn = doc.createElementNS(htmlNs, "button");
      torBtn.id = "lc-tor-connect-btn";
      torBtn.type = "button";
      torBtn.textContent = "🧅 Подключить Tor (.onion)";
      torBtn.style.cssText =
        "padding:6px 12px;border-radius:6px;border:1px solid rgba(158,98,189,.55);background:rgba(125,70,152,.22);color:var(--in-content-text-color,inherit);cursor:pointer;";
      const torStopBtn = doc.createElementNS(htmlNs, "button");
      torStopBtn.id = "lc-tor-stop-btn";
      torStopBtn.type = "button";
      torStopBtn.textContent = "⏹ Отключить Tor";
      torStopBtn.hidden = true;
      torStopBtn.style.cssText =
        "padding:6px 12px;border-radius:6px;border:1px solid var(--in-content-box-border-color,rgba(128,128,128,.35));background:transparent;color:var(--in-content-text-color,inherit);cursor:pointer;";
      const torStatusEl = doc.createElementNS(htmlNs, "span");
      torStatusEl.id = "lc-tor-status-text";
      torStatusEl.className = "lc-pref-status";
      torStatusEl.textContent = "Проверка Tor SOCKS5…";
      const refreshTorStatus = async () => {
        try {
          const r = await fetch("http://127.0.0.1:8765/api/system/tor/status", { cache: "no-store" });
          if (r.ok) {
            const st = await r.json();
            torStatusEl.textContent = st.message || (st.ready ? `Tor подключён (127.0.0.1:${st.port})` : "Tor не запущен");
            torStopBtn.hidden = !st.running || Boolean(st.external);
          }
        } catch {
          torStatusEl.textContent = "Встроенный Tor готов после запуска vault-server";
          torStopBtn.hidden = true;
        }
      };
      torBtn.addEventListener("click", async () => {
        torBtn.disabled = true;
        torStatusEl.textContent = "Запуск встроенного Tor SOCKS5…";
        try {
          const r = await fetch("http://127.0.0.1:8765/api/system/tor/ensure", { method: "POST" });
          if (r.ok) {
            const st = await r.json();
            torStatusEl.textContent = st.message || "Подключение к сети Tor…";
            torStopBtn.hidden = !st.running || Boolean(st.external);
          }
          pwin?.setTimeout(refreshTorStatus, 2500);
          pwin?.setTimeout(refreshTorStatus, 6500);
        } finally {
          torBtn.disabled = false;
        }
      });
      torStopBtn.addEventListener("click", async () => {
        torStopBtn.disabled = true;
        try {
          const r = await fetch("http://127.0.0.1:8765/api/system/tor/stop", { method: "POST" });
          if (r.ok) {
            const st = await r.json();
            torStatusEl.textContent = st.message || "Tor остановлен (0 МБ ОЗУ)";
            torStopBtn.hidden = true;
          }
        } finally {
          torStopBtn.disabled = false;
        }
      });
      torRow.append(torBtn, torStopBtn, torStatusEl);
      refreshTorStatus();

      searchCard.append(searchTitle, searchDesc, privSearchRow, torRow);

      // --- Карточка 4: Тема всего браузера ---
      const themeCard = doc.createElementNS(htmlNs, "div");
      themeCard.className = "lc-pref-card";
      themeCard.style.marginTop = "16px";
      const themeTitle = doc.createElementNS(htmlNs, "h2");
      themeTitle.className = "lc-pref-title";
      themeTitle.textContent = "Тема всего браузера";
      const themeRow = doc.createElementNS(htmlNs, "div");
      themeRow.className = "lc-pref-interval-row";
      const themeLabel = doc.createElementNS(htmlNs, "label");
      themeLabel.textContent = "Оформление:";
      const themeSelect = doc.createElementNS(htmlNs, "select");
      for (const [val, lbl] of [
        ["system", "Системная"],
        ["dark", "Тёмная (Chrome)"],
        ["light", "Светлая"],
        ["amoled", "AMOLED Чёрная"],
        ["midnight", "Полночь (Синяя)"],
        ["emerald", "Изумрудная"],
      ]) {
        const opt = doc.createElementNS(htmlNs, "option");
        opt.value = val;
        opt.textContent = lbl;
        themeSelect.appendChild(opt);
      }
      themeSelect.value = getActiveBrowserTheme();
      themeSelect.addEventListener("change", async () => {
        const mode = themeSelect.value || "system";
        applyBrowserThemePrefs(mode);
        applyUrlbarThemeEverywhere({ ...currentTheme, browser_theme: mode });
        applyBrowserThemeToDoc(doc, mode);
        try {
          await fetch("http://127.0.0.1:8765/api/system/theme", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ browser_theme: mode }),
          });
        } catch {}
      });
      themeRow.append(themeLabel, themeSelect);
      themeCard.append(themeTitle, themeRow);

      // --- Карточка 5: Приватность инкогнито и Удаление всех данных ---
      const clearCard = doc.createElementNS(htmlNs, "div");
      clearCard.className = "lc-pref-card";
      clearCard.style.marginTop = "16px";
      const clearTitle = doc.createElementNS(htmlNs, "h2");
      clearTitle.className = "lc-pref-title";
      clearTitle.textContent = "Приватность инкогнито и удаление всех данных";
      const clearDesc = doc.createElementNS(htmlNs, "p");
      clearDesc.className = "lc-pref-desc";
      clearDesc.textContent = "В режиме инкогнито отключены сохранение файлов куки и все разрешения вкладок. Кнопка ниже полностью очищает историю, куки, кэш, хранилища сайтов, разрешения и открытые вкладки.";
      const clearBtn = doc.createElementNS(htmlNs, "button");
      clearBtn.type = "button";
      clearBtn.textContent = "🗑️ Удалить все данные браузера";
      clearBtn.style.cssText = "background:#b3261e;color:#fff;border:none;border-radius:18px;padding:8px 16px;font-weight:600;cursor:pointer;";
      const clearStatus = doc.createElementNS(htmlNs, "span");
      clearStatus.className = "lc-pref-status";
      clearStatus.style.marginLeft = "12px";
      clearBtn.addEventListener("click", async () => {
        const ok = Services.prompt.confirm(
          pwin,
          "Удалить все данные LittleChrome?",
          "Будут полностью удалены история, куки, кэш, данные сайтов, разрешения и закрыты все вкладки. Продолжить?"
        );
        if (!ok) return;
        clearBtn.disabled = true;
        clearBtn.textContent = "⏳ Удаление…";
        await clearAllBrowserDataDesktop();
        clearBtn.disabled = false;
        clearBtn.textContent = "🗑️ Удалить все данные браузера";
        clearStatus.textContent = "Все данные удалены ✓";
      });
      clearCard.append(clearTitle, clearDesc, clearBtn, clearStatus);

      // --- Карточка 1.5: «Всегда активные вкладки и сайты» ---
      const alwaysCard = doc.createElementNS(htmlNs, "div");
      alwaysCard.className = "lc-pref-card";
      alwaysCard.style.marginTop = "16px";
      const alwaysTitle = doc.createElementNS(htmlNs, "h2");
      alwaysTitle.className = "lc-pref-title";
      alwaysTitle.textContent = "⚡ Всегда активные вкладки и сайты";
      const alwaysDesc = doc.createElementNS(htmlNs, "p");
      alwaysDesc.className = "lc-pref-desc";
      alwaysDesc.textContent =
        "Указанные сайты (а также вкладки, отмеченные через правый клик → «Всегда активная вкладка») никогда не засыпают по таймеру и не выгружаются при автоочистке памяти.";
      const alwaysAddRow = doc.createElementNS(htmlNs, "div");
      alwaysAddRow.className = "lc-pref-interval-row";
      const alwaysInput = doc.createElementNS(htmlNs, "input");
      alwaysInput.id = "lc-always-active-input";
      alwaysInput.type = "text";
      alwaysInput.placeholder = "Например: open.spotify.com или github.com";
      alwaysInput.style.cssText =
        "flex:1;min-width:220px;padding:6px 10px;border-radius:6px;border:1px solid var(--in-content-box-border-color,rgba(128,128,128,.4));background:var(--in-content-page-background,transparent);color:var(--in-content-text-color,inherit);";
      const alwaysAddBtn = doc.createElementNS(htmlNs, "button");
      alwaysAddBtn.id = "lc-always-active-add";
      alwaysAddBtn.type = "button";
      alwaysAddBtn.textContent = "Добавить сайт";
      alwaysAddBtn.style.cssText =
        "padding:6px 14px;border-radius:6px;border:1px solid var(--in-content-box-border-color,rgba(128,128,128,.35));background:var(--in-content-button-background,rgba(128,128,128,.14));color:var(--in-content-text-color,inherit);cursor:pointer;";
      const alwaysChips = doc.createElementNS(htmlNs, "div");
      alwaysChips.id = "lc-always-active-list";
      alwaysChips.className = "lc-chip-list";

      const renderAlwaysActiveList = () => {
        if (!alwaysChips.isConnected) {
          alwaysActiveSyncers.delete(renderAlwaysActiveList);
          return;
        }
        alwaysChips.textContent = "";
        const sites = getAlwaysActiveSites();
        if (sites.length === 0) {
          const empty = doc.createElementNS(htmlNs, "span");
          empty.className = "lc-pref-status";
          empty.textContent = "Пока нет добавленных сайтов. Вы также можете нажать ПКМ по любой вкладке → «Всегда активная вкладка».";
          alwaysChips.appendChild(empty);
          return;
        }
        for (const host of sites) {
          const chip = doc.createElementNS(htmlNs, "span");
          chip.className = "lc-site-chip";
          const lbl = doc.createElementNS(htmlNs, "span");
          lbl.textContent = `⚡ ${host}`;
          const rm = doc.createElementNS(htmlNs, "button");
          rm.type = "button";
          rm.textContent = "×";
          rm.title = `Убрать ${host}`;
          rm.addEventListener("click", () => {
            saveAlwaysActiveSites(getAlwaysActiveSites().filter((x) => x !== host));
          });
          chip.append(lbl, rm);
          alwaysChips.appendChild(chip);
        }
      };

      const addAlwaysSiteFromInput = () => {
        const h = normalizeSiteHost(alwaysInput.value);
        if (!h) return;
        const cur = getAlwaysActiveSites();
        if (!cur.includes(h)) saveAlwaysActiveSites([...cur, h]);
        alwaysInput.value = "";
      };
      alwaysAddBtn.addEventListener("click", addAlwaysSiteFromInput);
      alwaysInput.addEventListener("keydown", (ev) => {
        if (ev.key === "Enter") {
          ev.preventDefault();
          addAlwaysSiteFromInput();
        }
      });
      alwaysAddRow.append(alwaysInput, alwaysAddBtn);
      alwaysCard.append(alwaysTitle, alwaysDesc, alwaysAddRow, alwaysChips);
      alwaysActiveSyncers.add(renderAlwaysActiveList);
      renderAlwaysActiveList();

      box.append(pageHeader, card, alwaysCard, dnsCard, searchCard, themeCard, clearCard);
      mainPane.appendChild(box);

      const refreshEngineLine = async () => {
        if (!box.isConnected || box.hidden) return;
        const rustMem = await fetchRustEngineMemory();
        if (rustMem && rustMem.ok) {
          const ramBytes =
            rustMem.private_ws_bytes > 0 ? rustMem.private_ws_bytes : rustMem.working_set_bytes;
          engineLine.textContent =
            `Rust-движок памяти Gecko (${rustMem.engine || "littlechrome-rust-engine"}): ОЗУ ${formatRam(ramBytes)}` +
            ` · Процессов Gecko: ${rustMem.process_count}`;
        } else {
          engineLine.textContent = "Rust-движок памяти Gecko: активен после запуска vault-server";
        }
      };

      const showLcMemoryPane = () => {
        for (const ch of Array.from(mainPane.children)) {
          if (ch !== box) ch.hidden = true;
        }
        box.hidden = false;
        try {
          nav.currentView = "paneLcMemory";
        } catch {}
        refreshEngineLine();
      };

      const hideLcMemoryPane = () => {
        box.hidden = true;
      };

      navBtn.addEventListener("click", (ev) => {
        ev.preventDefault();
        ev.stopPropagation();
        showLcMemoryPane();
        try {
          pwin.history.replaceState(null, "", "#memory");
        } catch {}
      });

      nav.addEventListener("change-view", () => {
        if (nav.currentView === "paneLcMemory") {
          showLcMemoryPane();
        } else {
          hideLcMemoryPane();
        }
      });

      nav.addEventListener("click", (ev) => {
        const clicked = ev.target && ev.target.closest ? ev.target.closest("moz-page-nav-button") : null;
        if (clicked && clicked !== navBtn) {
          hideLcMemoryPane();
        }
      });

      if (pwin?.location?.hash === "#memory") {
        pwin.setTimeout(showLcMemoryPane, 40);
        pwin.setTimeout(showLcMemoryPane, 320);
      }

      const presetValues = new Set([15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 14400]);

      const updateStatusCountdown = () => {
        if (!box.isConnected) {
          autoCleanCountdownTickers.delete(updateStatusCountdown);
          ensureAutoCleanCountdownTicker();
          return;
        }
        const cfg = getAutoCleanConfig();
        if (!cfg.enabled) {
          statusEl.textContent = autoCleanLastSummary
            ? `Автоочистка выключена · Последняя: ${autoCleanLastSummary}`
            : "Автоочистка выключена";
        } else {
          const remainSec = autoCleanNextAt
            ? Math.max(1, Math.ceil((autoCleanNextAt - Date.now()) / 1000))
            : cfg.intervalSeconds;
          const tail = autoCleanLastSummary ? ` · Последняя: ${autoCleanLastSummary}` : "";
          statusEl.textContent = `Активна (каждые ${formatIntervalRu(cfg.intervalSeconds)} · следующая через ${formatIntervalRu(remainSec)})${tail}`;
        }
      };

      const syncUIFromPrefs = () => {
        if (!box.isConnected) {
          autoCleanPrefsSyncers.delete(syncUIFromPrefs);
          autoCleanCountdownTickers.delete(updateStatusCountdown);
          ensureAutoCleanCountdownTicker();
          return;
        }
        const cfg = getAutoCleanConfig();
        checkbox.checked = cfg.enabled;
        presetSelect.disabled = !cfg.enabled;
        customInput.disabled = !cfg.enabled;
        unitSelect.disabled = !cfg.enabled;
        applyCustomBtn.disabled = !cfg.enabled;
        intervalRow.toggleAttribute("data-disabled", !cfg.enabled);

        if (presetValues.has(cfg.intervalSeconds)) {
          presetSelect.value = String(cfg.intervalSeconds);
        } else {
          presetSelect.value = "0";
        }
        const split = splitSecondsToUnit(cfg.intervalSeconds);
        customInput.value = String(split.value);
        unitSelect.value = split.unit;

        updateStatusCountdown();
      };

      const saveIntervalSeconds = (secs) => {
        const clamped = Math.max(5, Math.min(86400, Math.round(Number(secs) || 600)));
        Services.prefs.setIntPref(PREF_AUTOCLEAN_INTERVAL_SECS, clamped);
        rescheduleAutoClean();
      };

      const saveFromCustomInputs = () => {
        const raw = Number(customInput.value);
        const mult = unitSelect.value === "hour" ? 3600 : unitSelect.value === "min" ? 60 : 1;
        saveIntervalSeconds((Number.isFinite(raw) && raw > 0 ? raw : 1) * mult);
      };

      checkbox.addEventListener("change", () => {
        Services.prefs.setBoolPref(PREF_AUTOCLEAN_ENABLED, Boolean(checkbox.checked));
        rescheduleAutoClean();
      });

      presetSelect.addEventListener("change", () => {
        const val = parseInt(presetSelect.value, 10);
        if (val > 0) {
          saveIntervalSeconds(val);
        } else {
          customInput.focus();
          customInput.select();
        }
      });

      customInput.addEventListener("change", saveFromCustomInputs);
      customInput.addEventListener("keydown", (ev) => {
        if (ev.key === "Enter") {
          ev.preventDefault();
          saveFromCustomInputs();
        }
      });
      unitSelect.addEventListener("change", saveFromCustomInputs);
      applyCustomBtn.addEventListener("click", saveFromCustomInputs);

      cleanNowBtn.addEventListener("click", async () => {
        cleanNowBtn.disabled = true;
        cleanNowBtn.textContent = "⏳ Очистка…";
        try {
          const bwin = Services.wm.getMostRecentWindow("navigator:browser");
          if (bwin && typeof bwin.__lcTriggerMemoryClean === "function") {
            await bwin.__lcTriggerMemoryClean("manual-prefs");
          } else {
            await minimizeMemoryNow(true);
          }
        } finally {
          cleanNowBtn.disabled = false;
          cleanNowBtn.textContent = "🧹 Очистить память сейчас";
          syncUIFromPrefs();
          refreshEngineLine();
        }
      });

      autoCleanCountdownTickers.add(updateStatusCountdown);
      if (pwin) {
        pwin.addEventListener(
          "unload",
          () => {
            autoCleanCountdownTickers.delete(updateStatusCountdown);
            autoCleanPrefsSyncers.delete(syncUIFromPrefs);
            ensureAutoCleanCountdownTicker();
          },
          { once: true }
        );
      }

      autoCleanPrefsSyncers.add(syncUIFromPrefs);
      ensureAutoCleanCountdownTicker();
      syncUIFromPrefs();
    } catch {}
  }

  async function minimizeMemoryNow(discardAllBackground = true) {
    // Фиксируем честный снимок Private WS ДО triggerHeapMinimize() и выгрузки вкладок,
    // чтобы бейдж «✓ −X МБ» показывал реальное чистое освобождение после стабилизации (без завышения).
    const beforeRust = await fetchRustEngineMemory(true);
    const beforeInfo = await getCachedProcInfo(true);
    const beforeProcBytes = getTotalBrowserBytes(beforeInfo);
    const beforePriv =
      beforeRust && beforeRust.private_ws_bytes > 0
        ? beforeRust.private_ws_bytes
        : beforeRust && beforeRust.working_set_bytes > 0
          ? beforeRust.working_set_bytes
          : beforeProcBytes;
    let discardedCount = 0;

    if (discardAllBackground) {
      for (const win of Services.wm.getEnumerator("navigator:browser")) {
        if (!win.gBrowser) continue;
        for (const tab of Array.from(win.gBrowser.tabs)) {
          if (isTabDiscardEligible(tab)) {
            if (await softFreezeTab(win, tab, beforeInfo)) {
              discardedCount++;
            }
          }
        }
      }
    }

    triggerHeapMinimize();
    // Даём дочерним процессам tab и gpu 850 мс завершить асинхронный compacting GC/CC
    // ДО вызова K32EmptyWorkingSet, чтобы избежать обратного re-fault ~60 МБ сразу после trim!
    await sleepMs(850);

    const midInfo = await getCachedProcInfo(true);
    await requestOsWorkingSetTrim(midInfo, "all");

    await sleepMs(350);

    const afterRust = await fetchRustEngineMemory(true);
    const afterInfo = await getCachedProcInfo(true);
    const afterProcBytes = getTotalBrowserBytes(afterInfo);
    const afterPriv =
      afterRust && afterRust.private_ws_bytes > 0
        ? afterRust.private_ws_bytes
        : afterRust && afterRust.working_set_bytes > 0
          ? afterRust.working_set_bytes
          : afterProcBytes;
    const freedBytes = Math.max(0, beforePriv - afterPriv);
    return { discardedCount, beforeBytes: beforePriv, afterBytes: afterPriv, freedBytes };
  }

  // Экспортируем для диагностики/бенчмарка через RDP
  globalThis.__littleChromeMinimizeMemory = minimizeMemoryNow;

  async function computeTabMemory(win, tab) {
    if (!tab) return null;
    const alwaysPrefix = isTabAlwaysActive(tab) ? "⚡ Всегда активная · " : "";
    if (tab.hasAttribute("lc-soft-frozen")) {
      if (tab.__lcSavedRamBytes && tab.__lcSavedRamBytes > 0) {
        return {
          text: `Заморожена без перезагрузки · Освобождено: ~${formatRam(tab.__lcSavedRamBytes)}`,
          level: "low",
        };
      }
      return { text: "Заморожена без перезагрузки (данные сохранены)", level: "low" };
    }
    if (isTabSleeping(tab)) {
      if (tab.__lcSavedRamBytes && tab.__lcSavedRamBytes > 0) {
        return {
          text: `Спящий режим (0 МБ) · Освобождено: ${formatRam(tab.__lcSavedRamBytes)}`,
          level: "low",
        };
      }
      return { text: "Спящий режим · Использование памяти: 0 МБ", level: "low" };
    }

    const pid = getTabPid(tab);
    const parentPid = getParentOsPid();

    // Основной путь: точный Private Working Set (Windows Task Manager) из Rust-движка
    const rustMem = await fetchRustEngineMemory(false);
    if (rustMem && Array.isArray(rustMem.processes) && rustMem.processes.length > 0) {
      if (!pid || (parentPid && pid === parentPid)) {
        const parentProc = rustMem.processes.find(
          (p) => p && (p.is_parent || p.role === "parent" || (parentPid && p.pid === parentPid))
        );
        if (parentProc) {
          const bytes =
            parentProc.private_ws_bytes > 0
              ? parentProc.private_ws_bytes
              : parentProc.ws_bytes || 0;
          const mb = bytes / (1024 * 1024);
          return {
            text: `${alwaysPrefix}Использование памяти: ${formatRam(bytes)} (системная)`,
            level: mb >= 250 ? "high" : mb >= 100 ? "mid" : "low",
          };
        }
      } else {
        const proc = rustMem.processes.find((p) => p && p.pid === pid);
        if (proc) {
          let sharedCount = 0;
          try {
            for (const t of win.gBrowser.tabs) {
              if (!isTabSleeping(t) && getTabPid(t) === pid) sharedCount++;
            }
          } catch {}
          const totalBytes =
            proc.private_ws_bytes > 0 ? proc.private_ws_bytes : proc.ws_bytes || 0;
          const perTabBytes = sharedCount > 1 ? Math.round(totalBytes / sharedCount) : totalBytes;
          const mb = perTabBytes / (1024 * 1024);
          const level = mb >= 250 ? "high" : mb >= 100 ? "mid" : "low";
          if (sharedCount > 1) {
            return {
              text: `${alwaysPrefix}Использование памяти: ~${formatRam(perTabBytes)} (${formatRam(totalBytes)} на ${sharedCount} вкл.)`,
              level,
            };
          }
          return {
            text: `${alwaysPrefix}Использование памяти: ${formatRam(totalBytes)}`,
            level,
          };
        }
      }
    }

    // Фоллбэк: ChromeUtils.requestProcInfo(), только если Rust-движок недоступен
    const procInfo = await getCachedProcInfo();
    if (!procInfo) {
      return { text: "Использование памяти: недоступно", level: "low" };
    }

    if (!pid || pid === procInfo.pid) {
      const bytes = procInfo.memory || 0;
      const mb = bytes / (1024 * 1024);
      return {
        text: `Использование памяти: ${formatRam(bytes)} (системная)`,
        level: mb >= 250 ? "high" : mb >= 100 ? "mid" : "low",
      };
    }

    const child = (procInfo.children || []).find((c) => c.pid === pid);
    if (!child || typeof child.memory !== "number") {
      return { text: "Использование памяти: измерение…", level: "low" };
    }

    let sharedCount = 0;
    try {
      for (const t of win.gBrowser.tabs) {
        if (!isTabSleeping(t) && getTabPid(t) === pid) sharedCount++;
      }
    } catch {}

    const totalBytes = child.memory;
    const perTabBytes = sharedCount > 1 ? Math.round(totalBytes / sharedCount) : totalBytes;
    const mb = perTabBytes / (1024 * 1024);
    const level = mb >= 250 ? "high" : mb >= 100 ? "mid" : "low";

    if (sharedCount > 1) {
      return {
        text: `Использование памяти: ~${formatRam(perTabBytes)} (${formatRam(totalBytes)} на ${sharedCount} вкл.)`,
        level,
      };
    }
    return {
      text: `Использование памяти: ${formatRam(totalBytes)}`,
      level,
    };
  }

  // ==================== 4. ПОДКЛЮЧЕНИЕ К ОКНАМ БРАУЗЕРА ====================
  function attachBrowserWindow(win) {
    if (!win || win.__lcWindowAttached) return;
    win.__lcWindowAttached = true;

    attachRebranderToDoc(win.document);

    const setupFeatures = () => {
      const doc = win.document;
      if (!win.gBrowser || !win.gBrowser.tabContainer) return;

      const now = Date.now();
      for (const t of win.gBrowser.tabs) {
        t.__lcLastActive = now;
        syncTabAlwaysActiveAttr(t);
        enforceMinimalTabIcon(t);
      }

      // --- 4.0 Chrome-style 165 Гц перетаскивание вкладок через pointer capture по всему окну браузера ---
      // После захвата вкладки можно увести мышь куда угодно по браузеру (на панель, страницу, вниз окна)
      // и плавно двигать вкладку влево/вправо на чистом GPU translate3d без OLE DoDragDrop рывков!
      const tc = win.gBrowser.tabContainer;
      if (!tc.__lcChromeDragAttached) {
        tc.__lcChromeDragAttached = true;

        const resolveTabFromTarget = (target) => {
          if (tc.verticalMode || !target) return null;
          const el = target.nodeType === 1 ? target : target.parentElement;
          if (!el || !el.closest) return null;
          const tab = el.closest(".tabbrowser-tab");
          if (!tab || tab.pinned || tab.group || tab.multiselected || tab.closing) {
            return null;
          }
          return tab;
        };

        const isEligibleTab = (target) => {
          const el = target && target.nodeType === 1 ? target : target?.parentElement;
          if (!el || !el.closest) return null;
          if (
            el.closest(
              ".tab-close-button, .tab-audio-button, .tab-icon-overlay, #tabs-newtab-button, #new-tab-button, .tab-group-label"
            )
          ) {
            return null;
          }
          return resolveTabFromTarget(el);
        };

        // 100% блокируем встроенный Firefox tabDragAndDrop (OLE DoDragDrop) для горизонтальных вкладок,
        // включая текстовые узлы, иконки звука (.tab-audio-button) и системную группу событий,
        // чтобы два механизма перетаскивания никогда не конфликтовали и не создавали пустые провалы!
        if (tc.tabDragAndDrop && !tc.tabDragAndDrop.__lcWrapped) {
          tc.tabDragAndDrop.__lcWrapped = true;
          const origHandleDragStart = tc.tabDragAndDrop.handle_dragstart.bind(tc.tabDragAndDrop);
          tc.tabDragAndDrop.handle_dragstart = function (ev) {
            if (resolveTabFromTarget(ev.target) || isTabDragActive(win)) {
              ev.preventDefault();
              ev.stopPropagation();
              return;
            }
            return origHandleDragStart(ev);
          };
        }

        const blockNativeTabDragStart = (ev) => {
          if (resolveTabFromTarget(ev.target) || isTabDragActive(win)) {
            ev.preventDefault();
            ev.stopPropagation();
            ev.stopImmediatePropagation();
          }
        };
        win.addEventListener("dragstart", blockNativeTabDragStart, true);
        tc.addEventListener("dragstart", blockNativeTabDragStart, true);

        // Двухслойное 165 Гц отслеживание курсора при перетаскивании вкладки:
        //  1) внутри окна — прозрачный полнооконный щит #lc-drag-shield с pointer capture:
        //     pointermove приходит в chrome-документ с 0 мс задержки, даже поверх веб-страницы (<browser>);
        //  2) за пределами окна (рабочий стол, панель задач, выше заголовка, 2-й монитор)
        //     или при любом срыве DOM-событий — прямой опрос аппаратного курсора Win32 GetCursorPos
        //     и физической ЛКМ GetAsyncKeyState через vault-server (~2.8 мс RTT, быстрее кадра 165 Гц).
        // Вкладка идёт строго 1-в-1 за курсором по X без дрейфа и не залипает при отпускании за окном.
        const HW_CURSOR_URL = "http://127.0.0.1:8765/api/system/cursor";
        const DOM_STALE_MS = 12;
        const HW_IDLE_POLL_MS = 10;

        tc.addEventListener(
          "pointerdown",
          (ev) => {
            if (ev.button !== 0 || ev.ctrlKey || ev.shiftKey || ev.altKey || ev.metaKey) return;
            if (ev.pointerType && ev.pointerType !== "mouse" && ev.pointerType !== "pen") return;
            const dragTab = isEligibleTab(ev.target);
            if (!dragTab) return;
            if (win.__lcTabDragSession) {
              try {
                win.__lcTabDragSession(true);
              } catch {}
            }

            const movableSnapshot = Array.from(win.gBrowser.tabs).filter(
              (t) => !t.pinned && !t.hidden && !t.closing && !t.group
            );
            if (movableSnapshot.length <= 1) return;

            const fetchFn = win.fetch ? win.fetch.bind(win) : fetch;
            const pointerId = ev.pointerId;
            const startScreenX = ev.screenX;
            const startScreenY = ev.screenY;
            let latestScreenX = ev.screenX;
            let latestScreenY = ev.screenY;
            let lastDomMoveAt = win.performance.now();
            let lastFrameAt = lastDomMoveAt;
            let active = false;
            let finished = false;
            let loopId = 0;
            let watchdogId = 0;
            let shield = null;

            // Аппаратный курсор Win32: на основном мониторе data.x / dpr точно совпадает с ev.screenX
            // (проверено до 0.001 px). Калибровку включаем только на доп. мониторе со смещённым началом.
            const isSecondaryScreen = Boolean(
              win.screen && ((win.screen.left || 0) !== 0 || (win.screen.top || 0) !== 0)
            );
            let hwInFlight = false;
            let hwCalibrated = !isSecondaryScreen;
            let hwOffsetX = 0;
            let hwOffsetY = 0;
            let lastHwX = NaN;
            let lastHwY = NaN;
            let hwMoving = true;
            let lastHwPollAt = 0;
            let hwFailures = 0;

            // До порога 5px держим capture на самой вкладке, чтобы обычный клик работал нативно
            try {
              dragTab.setPointerCapture(pointerId);
            } catch {}

            let items = [];
            let rects = [];
            let origIndex = -1;
            let targetIndex = -1;
            let tabW = 0;
            let stepW = 0;
            let minDx = 0;
            let maxDx = 0;
            let lastDx = NaN;

            const swallow = (e) => {
              e.preventDefault();
              e.stopPropagation();
            };

            const mountShield = () => {
              if (shield) return;
              try {
                shield = doc.createElementNS("http://www.w3.org/1999/xhtml", "div");
                shield.id = "lc-drag-shield";
                shield.style.cssText =
                  "position:fixed!important;inset:0!important;margin:0!important;padding:0!important;" +
                  "z-index:2147483647!important;background:rgba(0,0,0,0.004)!important;" +
                  "pointer-events:auto!important;cursor:default!important;-moz-window-dragging:no-drag!important;";
                shield.addEventListener("pointermove", onMove, true);
                shield.addEventListener("pointerup", onUp, true);
                shield.addEventListener("mousemove", onMouseMove, true);
                shield.addEventListener("mouseup", onMouseUp, true);
                shield.addEventListener("lostpointercapture", onLostCapture);
                shield.addEventListener("contextmenu", swallow, true);
                shield.addEventListener("click", swallow, true);
                (doc.body || doc.documentElement).appendChild(shield);
                // Переносим capture напрямую на щит без промежуточного releasePointerCapture
                try {
                  shield.setPointerCapture(pointerId);
                } catch {}
              } catch {
                shield = null;
              }
            };

            const unmountShield = () => {
              if (!shield) return;
              const s = shield;
              shield = null;
              try {
                if (s.hasPointerCapture && s.hasPointerCapture(pointerId)) {
                  s.releasePointerCapture(pointerId);
                }
              } catch {}
              s.removeEventListener("pointermove", onMove, true);
              s.removeEventListener("pointerup", onUp, true);
              s.removeEventListener("mousemove", onMouseMove, true);
              s.removeEventListener("mouseup", onMouseUp, true);
              s.removeEventListener("lostpointercapture", onLostCapture);
              s.removeEventListener("contextmenu", swallow, true);
              s.removeEventListener("click", swallow, true);
              s.remove();
            };

            const renderDrag = () => {
              const dx = Math.max(minDx, Math.min(maxDx, latestScreenX - startScreenX));
              if (dx === lastDx) return;
              lastDx = dx;
              dragTab.style.transform = `translate3d(${dx}px, 0, 0)`;

              const dragCenter = rects[origIndex].left + tabW / 2 + dx;
              let nextIdx = origIndex;
              if (dx > 0) {
                for (let i = origIndex + 1; i < items.length; i++) {
                  if (dragCenter >= rects[i].left) nextIdx = i;
                }
              } else if (dx < 0) {
                for (let i = origIndex - 1; i >= 0; i--) {
                  if (dragCenter <= rects[i].right) nextIdx = i;
                }
              }

              if (nextIdx !== targetIndex) {
                targetIndex = nextIdx;
                for (let i = 0; i < items.length; i++) {
                  if (i === origIndex) continue;
                  let shift = 0;
                  if (origIndex < targetIndex && i > origIndex && i <= targetIndex) {
                    shift = -stepW;
                  } else if (origIndex > targetIndex && i >= targetIndex && i < origIndex) {
                    shift = stepW;
                  }
                  items[i].style.transform = shift ? `translate3d(${shift}px, 0, 0)` : "";
                }
              }
            };

            const beginDrag = () => {
              items = Array.from(win.gBrowser.tabs).filter(
                (t) => !t.pinned && !t.hidden && !t.closing && !t.group
              );
              origIndex = items.indexOf(dragTab);
              if (origIndex < 0 || items.length <= 1) return false;

              try {
                tc.tabDragAndDrop?.finishAnimateTabMove?.();
              } catch {}
              tc.removeAttribute("movingtab");
              for (const t of items) {
                t.removeAttribute("dragtarget");
                t.style.transition = "none";
                t.style.transform = "";
              }
              rects = items.map((t) => t.getBoundingClientRect());
              for (const t of items) {
                t.style.transition = "";
              }
              tabW = rects[origIndex].width;
              stepW =
                items.length > 1
                  ? Math.abs(rects[items.length - 1].left - rects[0].left) / (items.length - 1) ||
                    tabW
                  : tabW;
              minDx = rects[0].left - rects[origIndex].left;
              maxDx = rects[items.length - 1].right - rects[origIndex].right;
              targetIndex = origIndex;
              lastDx = NaN;
              active = true;

              mountShield();
              try {
                doc.getElementById("tab-preview-panel")?.hidePopup();
              } catch {}

              doc.documentElement.setAttribute("lc-tab-dragging", "true");
              tc.setAttribute("lc-movingtab", "true");
              dragTab.setAttribute("lc-dragtarget", "true");
              pushEngineContext(win, { dragging: true, force: true });
              if (!dragTab.selected) {
                win.gBrowser.selectedTab = dragTab;
              }
              return true;
            };

            const maybeStartAndRender = () => {
              if (!active) {
                if (Math.hypot(latestScreenX - startScreenX, latestScreenY - startScreenY) < 5) {
                  return;
                }
                if (!beginDrag()) {
                  cleanupAndFinish(true);
                  return;
                }
              }
              renderDrag();
            };

            // Прямой опрос аппаратного курсора Win32 (без дрейфующих якорей)
            const pollHardwareCursor = (isCalibrationOnly) => {
              if (hwInFlight || finished || hwFailures > 5) return;
              hwInFlight = true;
              lastHwPollAt = win.performance.now();
              fetchFn(HW_CURSOR_URL, { cache: "no-store" })
                .then((r) => (r.ok ? r.json() : null))
                .then((data) => {
                  hwInFlight = false;
                  if (finished) return;
                  if (!data || !data.ok) {
                    hwFailures++;
                    return;
                  }
                  hwFailures = 0;
                  const dpr = win.devicePixelRatio || 1;
                  const hx = data.x / dpr;
                  const hy = data.y / dpr;

                  if (!hwCalibrated) {
                    hwCalibrated = true;
                    // Поправка нужна только на доп. мониторе с другим DPI и пока мышь ещё не сорвалась в рывок
                    if (isCalibrationOnly && !active && win.performance.now() - lastDomMoveAt < 10) {
                      if (Math.abs(latestScreenX - hx) > 40) hwOffsetX = latestScreenX - hx;
                      if (Math.abs(latestScreenY - hy) > 40) hwOffsetY = latestScreenY - hy;
                    }
                  }
                  if (isCalibrationOnly) return;

                  if (!data.lmb) {
                    // ЛКМ отпущена где угодно (в т.ч. на рабочем столе / в другом окне) — завершаем перенос
                    cleanupAndFinish(false);
                    return;
                  }
                  // Если за время запроса пришло свежее DOM-событие — приоритет у него (0 мс)
                  if (win.performance.now() - lastDomMoveAt <= DOM_STALE_MS) return;

                  hwMoving = hx !== lastHwX || hy !== lastHwY;
                  lastHwX = hx;
                  lastHwY = hy;
                  latestScreenX = hx + hwOffsetX;
                  latestScreenY = hy + hwOffsetY;
                  maybeStartAndRender();
                })
                .catch(() => {
                  hwInFlight = false;
                  hwFailures++;
                });
            };

            // Непрерывный VSync-цикл 165 Гц на время удержания ЛКМ
            const frameLoop = () => {
              loopId = 0;
              if (finished) return;
              const now = win.performance.now();
              lastFrameAt = now;

              if (now - lastDomMoveAt > DOM_STALE_MS) {
                if (hwMoving || now - lastHwPollAt >= HW_IDLE_POLL_MS) {
                  pollHardwareCursor(false);
                }
              }

              maybeStartAndRender();
              if (!finished) {
                loopId = win.requestAnimationFrame(frameLoop);
              }
            };

            const cleanupAndFinish = (cancelled) => {
              if (finished) return;
              finished = true;
              if (win.__lcTabDragSession === cleanupAndFinish) {
                win.__lcTabDragSession = null;
              }
              if (loopId) {
                win.cancelAnimationFrame(loopId);
                loopId = 0;
              }
              if (watchdogId) {
                win.clearInterval(watchdogId);
                watchdogId = 0;
              }
              win.removeEventListener("pointermove", onMove, true);
              win.removeEventListener("pointerup", onUp, true);
              win.removeEventListener("mousemove", onMouseMove, true);
              win.removeEventListener("mouseup", onMouseUp, true);
              win.removeEventListener("pointercancel", onCancel, true);
              win.removeEventListener("keydown", onKeyDown, true);
              dragTab.removeEventListener("lostpointercapture", onLostCapture);

              try {
                if (dragTab.hasPointerCapture && dragTab.hasPointerCapture(pointerId)) {
                  dragTab.releasePointerCapture(pointerId);
                }
              } catch {}
              unmountShield();

              if (!active) return;
              active = false;

              // После реального перетаскивания гасим возможный случайный click по элементу под курсором
              const swallowAfterDrop = (ce) => {
                ce.preventDefault();
                ce.stopPropagation();
                win.removeEventListener("click", swallowAfterDrop, true);
              };
              win.addEventListener("click", swallowAfterDrop, true);
              win.setTimeout(() => win.removeEventListener("click", swallowAfterDrop, true), 80);

              const movedItems = items;
              const finalIdx = targetIndex;
              const startIdx = origIndex;

              const allToReset = Array.from(win.gBrowser.tabs);
              for (const t of allToReset) {
                t.style.transition = "none";
                t.style.transform = "";
                t.removeAttribute("lc-dragtarget");
                t.removeAttribute("dragtarget");
              }
              tc.removeAttribute("lc-movingtab");
              tc.removeAttribute("movingtab");
              doc.documentElement.removeAttribute("lc-tab-dragging");
              pushEngineContext(win, { dragging: false, force: true });

              if (!cancelled && finalIdx !== startIdx && finalIdx >= 0 && finalIdx < movedItems.length) {
                const destTab = movedItems[finalIdx];
                const allTabs = Array.from(win.gBrowser.tabs);
                const destPos = allTabs.indexOf(destTab);
                if (destPos >= 0) {
                  try {
                    win.gBrowser.moveTabTo(dragTab, { tabIndex: destPos, forceUngrouped: true });
                  } catch {
                    try {
                      win.gBrowser.moveTabTo(dragTab, destPos);
                    } catch {}
                  }
                }
              }

              win.requestAnimationFrame(() => {
                for (const t of allToReset) {
                  t.style.transition = "";
                }
              });
            };

            const trackPoint = (sx, sy) => {
              latestScreenX = sx;
              latestScreenY = sy;
              lastDomMoveAt = win.performance.now();
            };

            const onMove = (mev) => {
              if (finished || mev.pointerId !== pointerId) return;
              if ((mev.buttons & 1) === 0) {
                cleanupAndFinish(false);
                return;
              }
              trackPoint(mev.screenX, mev.screenY);
              maybeStartAndRender();
              if (active) mev.preventDefault();
            };

            const onMouseMove = (mev) => {
              if (finished) return;
              if ((mev.buttons & 1) === 0) return;
              trackPoint(mev.screenX, mev.screenY);
              maybeStartAndRender();
            };

            const onUp = (uev) => {
              if (uev.pointerId !== pointerId) return;
              if (active) swallow(uev);
              cleanupAndFinish(false);
            };

            const onMouseUp = (uev) => {
              if (uev.button !== 0) return;
              cleanupAndFinish(false);
            };

            const onLostCapture = () => {
              if (finished) return;
              // Не прерываем перенос при потере capture (выход за окно / на <browser>) —
              // мгновенно переключаемся на аппаратный курсор без задержки!
              lastDomMoveAt = 0;
              pollHardwareCursor(false);
            };

            const onCancel = (cev) => {
              if (cev.pointerId !== pointerId) return;
              lastDomMoveAt = 0;
              pollHardwareCursor(false);
            };

            const onKeyDown = (kev) => {
              if (kev.key === "Escape") {
                kev.preventDefault();
                cleanupAndFinish(true);
              }
            };

            win.__lcTabDragSession = cleanupAndFinish;
            win.addEventListener("pointermove", onMove, true);
            win.addEventListener("pointerup", onUp, true);
            win.addEventListener("mousemove", onMouseMove, true);
            win.addEventListener("mouseup", onMouseUp, true);
            win.addEventListener("pointercancel", onCancel, true);
            win.addEventListener("keydown", onKeyDown, true);
            dragTab.addEventListener("lostpointercapture", onLostCapture);

            // Тихая калибровка только на дополнительном мониторе
            if (isSecondaryScreen) {
              pollHardwareCursor(true);
            }

            // Страховочный таймер: при обычном 165 Гц rAF ничего не делает, но если окно
            // потеряло фокус/перекрылось во время переноса и rAF затормозился, продолжает вести
            // вкладку по аппаратному курсору (~83 Гц) и мгновенно ловит отпускание ЛКМ.
            watchdogId = win.setInterval(() => {
              if (finished) return;
              const now = win.performance.now();
              if (now - lastFrameAt > 18 && now - lastDomMoveAt > DOM_STALE_MS) {
                pollHardwareCursor(false);
              }
            }, 12);

            loopId = win.requestAnimationFrame(frameLoop);
          },
          true
        );
      }

      // Отслеживаем активность вкладок, мгновенно пробуждаем мягко-замороженные без перезагрузки и обновляем контекст
      win.gBrowser.tabContainer.addEventListener("TabSelect", (ev) => {
        const tab = ev.target;
        if (tab) {
          tab.__lcLastActive = Date.now();
          wakeSoftFrozenTab(tab);
          syncTabAlwaysActiveAttr(tab);
          enforceMinimalTabIcon(tab);
        }
        pushEngineContext(win, { force: true });
      });

      win.gBrowser.tabContainer.addEventListener("TabOpen", (ev) => {
        if (ev.target) {
          ev.target.__lcLastActive = Date.now();
          enforceMinimalTabIcon(ev.target);
          win.setTimeout(() => enforceMinimalTabIcon(ev.target), 60);
        }
      });

      win.gBrowser.tabContainer.addEventListener("TabAttrModified", (ev) => {
        const changed = ev.detail && ev.detail.changed;
        if (Array.isArray(changed)) {
          if (changed.includes("soundplaying")) {
            pushEngineContext(win);
          }
          if (changed.includes("image") || changed.includes("label")) {
            enforceMinimalTabIcon(ev.target);
            syncTabAlwaysActiveAttr(ev.target);
          }
        }
      });

      // --- Защита от всплеска ОЗУ 500 МБ при сворачивании/разворачивании из трея (особенно на Spotify с музыкой) ---
      let wasMinimized = win.windowState === win.STATE_MINIMIZED;
      let trayMaintainTimer = null;
      let trayRestoreTimer1 = null;
      let trayRestoreTimer2 = null;
      let trayRestoreTimer3 = null;
      let trayMinTimer = null;
      let trayMinLateTimer = null;
      let focusTrimTimer = null;
      let lastBlurAt = 0;

      const clearTrayTimers = () => {
        if (trayMaintainTimer) {
          win.clearInterval(trayMaintainTimer);
          trayMaintainTimer = null;
        }
        if (trayRestoreTimer1) {
          win.clearTimeout(trayRestoreTimer1);
          trayRestoreTimer1 = null;
        }
        if (trayRestoreTimer2) {
          win.clearTimeout(trayRestoreTimer2);
          trayRestoreTimer2 = null;
        }
        if (trayRestoreTimer3) {
          win.clearTimeout(trayRestoreTimer3);
          trayRestoreTimer3 = null;
        }
        if (trayMinTimer) {
          win.clearTimeout(trayMinTimer);
          trayMinTimer = null;
        }
        if (trayMinLateTimer) {
          win.clearTimeout(trayMinLateTimer);
          trayMinLateTimer = null;
        }
        if (focusTrimTimer) {
          win.clearTimeout(focusTrimTimer);
          focusTrimTimer = null;
        }
      };

      const runTrayPurge = async (mode) => {
        try {
          await fetch("http://127.0.0.1:8765/api/engine/purge", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ mode, exclude_pids: [] }),
          });
        } catch {}
      };

      const handleWindowStateChange = (fromFocus = false) => {
        const isMin = win.windowState === win.STATE_MINIMIZED;
        if (isMin && !wasMinimized) {
          wasMinimized = true;
          lastBlurAt = Date.now();
          clearTrayTimers();
          pushEngineContext(win, { focused: false, minimized: true, force: true });
          // Сразу (+80мс) делаем чистый zero-CPU OS trim БЕЗ синхронного heap-minimize (убирает +58 МБ / 22% CPU отскок!)
          trayMinTimer = win.setTimeout(async () => {
            trayMinTimer = null;
            if (win.windowState !== win.STATE_MINIMIZED) return;
            await runTrayPurge("tray_minimize");
          }, 80);
          // Через 5с в трее: запускаем heap-minimize ТОЛЬКО если память всё ещё > 85 МБ (убирает лишнее пробуждение Parent!)
          trayMinLateTimer = win.setTimeout(async () => {
            trayMinLateTimer = null;
            if (win.windowState !== win.STATE_MINIMIZED) return;
            const snap = await fetchRustEngineMemorySummary(true);
            const curPriv = snap && snap.private_ws_bytes > 0 ? snap.private_ws_bytes : snap?.working_set_bytes || 0;
            if (curPriv > 85 * 1024 * 1024) {
              triggerAsyncCacheShed(false);
              await sleepMs(350);
              if (win.windowState === win.STATE_MINIMIZED) {
                await runTrayPurge("tray_minimize");
              }
            } else if (curPriv > 55 * 1024 * 1024) {
              await runTrayPurge("tray_minimize");
            }
          }, 5000);
          // Пока окно в трее, каждые 35с сбрасываем накопившийся Commit (БЕЗ очистки декодированных картинок,
          // чтобы разворачивание было мгновенным!) только если память реально выросла > 75 МБ
          trayMaintainTimer = win.setInterval(async () => {
            if (win.windowState !== win.STATE_MINIMIZED) {
              if (trayMaintainTimer) {
                win.clearInterval(trayMaintainTimer);
                trayMaintainTimer = null;
              }
              return;
            }
            const snap = await fetchRustEngineMemorySummary(true);
            const curPriv = snap && snap.private_ws_bytes > 0 ? snap.private_ws_bytes : snap?.working_set_bytes || 0;
            if (curPriv > 75 * 1024 * 1024) {
              triggerAsyncCacheShed(false);
              await sleepMs(350);
              if (win.windowState === win.STATE_MINIMIZED) {
                await runTrayPurge("tray_minimize");
              }
            }
          }, 35000);
        } else if (!isMin && wasMinimized) {
          wasMinimized = false;
          lastBlurAt = 0;
          clearTrayTimers();
          // Мгновенно (0 мс) снимаем свёрнутые MIN-квоты и возвращаем MEMORY_PRIORITY_NORMAL БЕЗ EmptyWorkingSet!
          pushEngineContext(win, { focused: true, minimized: false, just_restored: true, force: true });
          // Обновляем счётчик меню без агрессивного trim на 40/400мс (убирает 5-секундный фриз при переключении вкладок!)
          trayRestoreTimer1 = win.setTimeout(() => {
            trayRestoreTimer1 = null;
            if (!win.closed && win.windowState !== win.STATE_MINIMIZED) {
              refreshMemoryBtn(true);
            }
          }, 450);
          // Единственная страховка на +1200мс ТОЛЬКО при реальном всплеске > 165 МБ
          trayRestoreTimer2 = win.setTimeout(async () => {
            trayRestoreTimer2 = null;
            if (isTabDragActive(win) || win.windowState === win.STATE_MINIMIZED) return;
            const snap = await fetchRustEngineMemorySummary(true);
            const curPriv = snap && snap.private_ws_bytes > 0 ? snap.private_ws_bytes : snap?.working_set_bytes || 0;
            if (curPriv > 165 * 1024 * 1024) {
              await runTrayPurge("tray_restore");
            }
            refreshMemoryBtn(true);
          }, 1200);
        } else if (fromFocus && !isMin) {
          const blurredMs = lastBlurAt > 0 ? Date.now() - lastBlurAt : 0;
          lastBlurAt = 0;
          if (blurredMs >= 1500) {
            // Возврат фокуса из другого приложения: гасим только реальный всплеск > 165 МБ без GC-шторма
            pushEngineContext(win, { focused: true, minimized: false, just_restored: true, force: true });
            if (focusTrimTimer) win.clearTimeout(focusTrimTimer);
            focusTrimTimer = win.setTimeout(async () => {
              focusTrimTimer = null;
              if (isTabDragActive(win) || win.windowState === win.STATE_MINIMIZED) return;
              const snap = await fetchRustEngineMemorySummary(true);
              const curPriv = snap && snap.private_ws_bytes > 0 ? snap.private_ws_bytes : snap?.working_set_bytes || 0;
              if (curPriv > 165 * 1024 * 1024) {
                await runTrayPurge("tray_restore");
                refreshMemoryBtn(true);
              }
            }, 350);
          } else {
            pushEngineContext(win, { focused: true, minimized: false });
          }
        }
      };

      win.addEventListener("sizemodechange", () => handleWindowStateChange(false));
      doc.addEventListener("visibilitychange", () => handleWindowStateChange(false));
      win.addEventListener("focus", () => handleWindowStateChange(true));
      win.addEventListener("blur", () => {
        lastBlurAt = Date.now();
        if (win.windowState === win.STATE_MINIMIZED) {
          handleWindowStateChange(false);
        } else {
          pushEngineContext(win, { focused: false, minimized: false });
        }
      });

      // Автоматическая НЕБЛОКИРУЮЩАЯ выгрузка ОЗУ при закрытии любой вкладки (с дебаунсом 1200мс):
      // Вызывает ТОЛЬКО zero-CPU фоновый Rust-trim (`mode: "background"`, не трогая Parent/GPU и без
      // синхронного `heap-minimize` на UI-потоке — 0 мс фриза даже при закрытии и немедленном открытии вкладок!).
      let tabCloseTrimTimer = null;
      win.gBrowser.tabContainer.addEventListener("TabClose", () => {
        pushEngineContext(win);
        if (tabCloseTrimTimer) win.clearTimeout(tabCloseTrimTimer);
        tabCloseTrimTimer = win.setTimeout(async () => {
          tabCloseTrimTimer = null;
          if (win.closed || isTabDragActive(win)) return;
          if (win.gBrowser?.selectedBrowser?.webProgress?.isLoadingDocument) return;
          pushEngineContext(win);
          await fetch("http://127.0.0.1:8765/api/engine/purge", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ mode: "background", exclude_pids: [] }),
          }).catch(() => {});
          invalidateRustMemCache();
          refreshMemoryBtn(true);
        }, 1200);
      });

      // Начальная отправка контекста в Rust-губернатор (и повтор через 2с после спавна WebExtension-процесса)
      pushEngineContext(win, { force: true });
      const extPidTimer = win.setTimeout(() => {
        getCachedProcInfo(true)
          .then(() => pushEngineContext(win))
          .catch(() => {});
      }, 2000);
      win.addEventListener("unload", () => win.clearTimeout(extPidTimer), { once: true });

      applyUrlbarThemeToWindow(win, currentTheme);
      hookUrlbarSearchSwitcherForWindow(win);
      enforceIncognitoWindowHardening(win);

      // Кнопка авто-прокрутки (СКМ `#autoscroller`): плавно следует за курсором мыши на 165 Гц,
      // не нарушая расчёт скорости и направления прокрутки от исходной точки клика в APZ!
      {
        let activeAutoScrollPopup = null;
        let autoScrollRaf = 0;
        let autoScrollTargetX = 0;
        let autoScrollTargetY = 0;
        let autoScrollHasPos = false;
        let autoScrollOffsetX = 0;
        let autoScrollOffsetY = 0;

        const flushAutoScrollPos = () => {
          autoScrollRaf = 0;
          if (!activeAutoScrollPopup || !autoScrollHasPos) return;
          try {
            if (activeAutoScrollPopup.state === "open") {
              activeAutoScrollPopup.moveTo(
                Math.round(autoScrollTargetX - autoScrollOffsetX),
                Math.round(autoScrollTargetY - autoScrollOffsetY)
              );
            }
          } catch {}
        };

        const onAutoScrollMouseMove = (ev) => {
          if (!activeAutoScrollPopup || activeAutoScrollPopup.state !== "open") return;
          autoScrollTargetX = ev.screenX;
          autoScrollTargetY = ev.screenY;
          autoScrollHasPos = true;
          if (!autoScrollRaf) {
            autoScrollRaf = win.requestAnimationFrame(flushAutoScrollPos);
          }
        };

        const detachAutoScrollFollower = () => {
          win.removeEventListener("mousemove", onAutoScrollMouseMove, true);
          win.removeEventListener("pointermove", onAutoScrollMouseMove, true);
          if (autoScrollRaf) {
            win.cancelAnimationFrame(autoScrollRaf);
            autoScrollRaf = 0;
          }
          activeAutoScrollPopup = null;
          autoScrollHasPos = false;
        };

        doc.addEventListener(
          "popupshown",
          (ev) => {
            const p = ev.target;
            if (!p || p.id !== "autoscroller") return;
            detachAutoScrollFollower();
            activeAutoScrollPopup = p;
            try {
              // Определяем точное смещение, чтобы центр кружка совпадал с кончиком курсора
              const rect = typeof p.getOuterScreenRect === "function" ? p.getOuterScreenRect() : null;
              autoScrollOffsetX = rect && rect.width > 0 ? Math.round(rect.width / 2) : 20;
              autoScrollOffsetY = rect && rect.height > 0 ? Math.round(rect.height / 2) : 20;
            } catch {
              autoScrollOffsetX = 20;
              autoScrollOffsetY = 20;
            }
            win.addEventListener("mousemove", onAutoScrollMouseMove, true);
            win.addEventListener("pointermove", onAutoScrollMouseMove, true);
          },
          true
        );

        doc.addEventListener(
          "popuphidden",
          (ev) => {
            if (ev.target && ev.target.id === "autoscroller") {
              detachAutoScrollFollower();
            }
          },
          true
        );

        win.addEventListener("unload", detachAutoScrollFollower, { once: true });
      }

      let lastMemSnap = null;
      let memCleanBusy = false;
      let memFlashUntil = 0;

      // Скрываем пункт «Закладки» из меню трёх точек и добавляем кнопки «🧹 Очистить память» и «🌐 Перевести страницу»
      const syncAppMenuCustomItems = () => {
        for (const id of ["appMenu-bookmarks-button", "appMenu-library-bookmarks-button"]) {
          const el = doc.getElementById(id);
          if (el) {
            el.hidden = true;
            el.style.setProperty("display", "none", "important");
          }
        }
        const mainView = doc.getElementById("appMenu-mainView");
        const body = mainView?.querySelector(".panel-subview-body") || mainView;
        if (!body) return;

        const anchor =
          doc.getElementById("appMenu-find-button2") ||
          doc.getElementById("appMenu-find-button") ||
          doc.getElementById("appMenu-print-button2") ||
          doc.getElementById("appMenu-settings-button");

        let mBtn = doc.getElementById("appMenu-lc-memory-button");
        if (!mBtn) {
          mBtn = doc.createXULElement("toolbarbutton");
          mBtn.id = "appMenu-lc-memory-button";
          mBtn.className = "subviewbutton subviewbutton-iconic";
          mBtn.setAttribute("image", BROOM_ICON_SVG);
          mBtn.setAttribute("closemenu", "none");
          mBtn.setAttribute("label", "Очистить память");
          mBtn.setAttribute(
            "tooltiptext",
            "LittleChrome Memory Saver — очистить ОЗУ и усыпить фоновые вкладки"
          );
          mBtn.addEventListener("command", () => {
            if (typeof win.__lcTriggerMemoryClean === "function") {
              win.__lcTriggerMemoryClean("menu");
            }
          });
          if (anchor && anchor.parentNode) {
            anchor.parentNode.insertBefore(mBtn, anchor);
          } else {
            body.appendChild(mBtn);
          }
        }
        refreshMemoryBtn(true);

        if (!doc.getElementById("appMenu-lc-translate-button")) {
          const tBtn = doc.createXULElement("toolbarbutton");
          tBtn.id = "appMenu-lc-translate-button";
          tBtn.className = "subviewbutton";
          tBtn.setAttribute("label", "🌐 Перевести страницу");
          tBtn.setAttribute("tooltiptext", "Перевести текущую страницу целиком на выбранный язык");
          tBtn.addEventListener("command", () => {
            try { win.PanelUI?.hide?.(); } catch {}
            fetch("http://127.0.0.1:8765/api/system/command", {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ action: "translate_active_tab", arg: "" }),
            }).catch(() => {});
          });
          if (anchor && anchor.parentNode) {
            anchor.parentNode.insertBefore(tBtn, anchor);
          } else {
            body.appendChild(tBtn);
          }
        }
      };
      syncAppMenuCustomItems();
      const menuBtn = doc.getElementById("PanelUI-menu-button");
      if (menuBtn && !menuBtn.__lcHideBmAttached) {
        menuBtn.__lcHideBmAttached = true;
        menuBtn.addEventListener("mousedown", () => win.setTimeout(syncAppMenuCustomItems, 0));
        menuBtn.addEventListener("command", () => win.setTimeout(syncAppMenuCustomItems, 0));
      }
      const appMenuPopup = win.PanelUI?.panel || doc.getElementById("appMenu-popup");
      let appMenuLiveTimer = null;
      const stopAppMenuLiveTimer = () => {
        if (appMenuLiveTimer) {
          win.clearInterval(appMenuLiveTimer);
          appMenuLiveTimer = null;
        }
      };
      const startAppMenuLiveTimer = () => {
        refreshMemoryBtn(true);
        if (appMenuLiveTimer) return;
        appMenuLiveTimer = win.setInterval(() => {
          if (win.closed || !appMenuPopup || appMenuPopup.state === "closed") {
            stopAppMenuLiveTimer();
            return;
          }
          refreshMemoryBtn(true);
        }, 1000);
      };
      if (appMenuPopup && !appMenuPopup.__lcHideBmAttached) {
        appMenuPopup.__lcHideBmAttached = true;
        appMenuPopup.addEventListener("popupshowing", syncAppMenuCustomItems);
        appMenuPopup.addEventListener("ViewShowing", syncAppMenuCustomItems);
        appMenuPopup.addEventListener("popupshown", startAppMenuLiveTimer);
        appMenuPopup.addEventListener("popuphiding", stopAppMenuLiveTimer);
        appMenuPopup.addEventListener("popuphidden", stopAppMenuLiveTimer);
      }

      // --- 4.1 Карточка ОЗУ при наведении на вкладку ---
      let lastHoveredTab = null;

      function ensureMemoryRow() {
        const panel = doc.getElementById("tab-preview-panel");
        if (!panel) return null;
        const container = panel.querySelector(".tab-preview-text-container");
        if (!container) return null;

        let row = container.querySelector(".lc-tab-memory");
        if (!row) {
          row = doc.createElementNS("http://www.w3.org/1999/xhtml", "div");
          row.className = "lc-tab-memory";
          const dot = doc.createElementNS("http://www.w3.org/1999/xhtml", "span");
          dot.className = "lc-ram-dot";
          const label = doc.createElementNS("http://www.w3.org/1999/xhtml", "span");
          label.className = "lc-ram-text";
          row.append(dot, label);
          container.appendChild(row);
        }
        return row;
      }

      async function updateForTab(tab) {
        if (!tab) return;
        const row = ensureMemoryRow();
        if (!row) return;
        const label = row.querySelector(".lc-ram-text");
        if (label && !label.textContent) {
          label.textContent = "Использование памяти: …";
        }
        const info = await computeTabMemory(win, tab);
        if (!info || lastHoveredTab !== tab) return;
        row.setAttribute("data-level", info.level);
        if (label) label.textContent = info.text;
      }

      win.gBrowser.tabContainer.addEventListener("TabHoverStart", (ev) => {
        if (isTabDragActive(win)) return;
        const tab = ev.target && ev.target.closest ? ev.target.closest(".tabbrowser-tab") : null;
        if (!tab) return;
        lastHoveredTab = tab;
        updateForTab(tab);
      });

      win.gBrowser.tabContainer.addEventListener("mouseover", (ev) => {
        if (isTabDragActive(win)) return;
        const tab = ev.target && ev.target.closest ? ev.target.closest(".tabbrowser-tab") : null;
        if (!tab || tab === lastHoveredTab) return;
        lastHoveredTab = tab;
        updateForTab(tab);
      });

      const panel = doc.getElementById("tab-preview-panel");
      if (panel) {
        panel.addEventListener("popupshowing", () => {
          if (lastHoveredTab) updateForTab(lastHoveredTab);
        });
      }

      // --- 4.2 Контекстное меню вкладки: «Всегда активная вкладка» + мягкая заморозка (без перезагрузки) ---
      const tabMenu = doc.getElementById("tabContextMenu");
      if (tabMenu && !doc.getElementById("lc-context-unload-tab")) {
        const sep = doc.createXULElement("menuseparator");
        sep.id = "lc-context-unload-sep";

        const alwaysTabItem = doc.createXULElement("menuitem");
        alwaysTabItem.id = "lc-context-always-active-tab";
        alwaysTabItem.setAttribute("type", "checkbox");
        alwaysTabItem.setAttribute("label", "⚡ Всегда активная вкладка (не усыплять)");
        alwaysTabItem.addEventListener("command", () => {
          const targetTab = win.TabContextMenu?.contextTab;
          if (!targetTab) return;
          if (targetTab.hasAttribute("lc-always-active-manual")) {
            targetTab.removeAttribute("lc-always-active-manual");
          } else {
            targetTab.setAttribute("lc-always-active-manual", "true");
          }
          syncTabAlwaysActiveAttr(targetTab);
        });

        const alwaysSiteItem = doc.createXULElement("menuitem");
        alwaysSiteItem.id = "lc-context-always-active-site";
        alwaysSiteItem.setAttribute("type", "checkbox");
        alwaysSiteItem.setAttribute("label", "⚡ Всегда активный сайт");
        alwaysSiteItem.addEventListener("command", () => {
          const targetTab = win.TabContextMenu?.contextTab;
          const host = getTabHost(targetTab);
          if (host) toggleAlwaysActiveSite(host);
        });

        const item = doc.createXULElement("menuitem");
        item.id = "lc-context-unload-tab";
        item.setAttribute("label", "Усыпить вкладку (без перезагрузки)");
        item.addEventListener("command", async () => {
          const targetTab = win.TabContextMenu?.contextTab;
          if (targetTab) {
            await softFreezeTab(win, targetTab);
            triggerAsyncCacheShed(false);
            await requestOsWorkingSetTrim(null, "no-gpu");
            refreshMemoryBtn(true);
          }
        });

        const hardItem = doc.createXULElement("menuitem");
        hardItem.id = "lc-context-hard-unload-tab";
        hardItem.setAttribute("label", "Выгрузить вкладку полностью (0 МБ)");
        hardItem.addEventListener("command", async () => {
          const targetTab = win.TabContextMenu?.contextTab;
          if (targetTab) {
            await discardTabWithStats(win, targetTab);
            triggerHeapMinimize();
            refreshMemoryBtn(true);
          }
        });

        tabMenu.appendChild(sep);
        tabMenu.appendChild(alwaysTabItem);
        tabMenu.appendChild(alwaysSiteItem);
        tabMenu.appendChild(item);
        tabMenu.appendChild(hardItem);

        tabMenu.addEventListener("popupshowing", () => {
          const targetTab = win.TabContextMenu?.contextTab;
          const host = getTabHost(targetTab);
          alwaysTabItem.hidden = !targetTab;
          alwaysTabItem.setAttribute(
            "checked",
            targetTab && targetTab.hasAttribute("lc-always-active-manual") ? "true" : "false"
          );
          if (host) {
            alwaysSiteItem.hidden = false;
            alwaysSiteItem.setAttribute("label", `⚡ Всегда активный сайт (${host})`);
            alwaysSiteItem.setAttribute("checked", isSiteAlwaysActive(host) ? "true" : "false");
          } else {
            alwaysSiteItem.hidden = true;
          }
          const canUnload = Boolean(
            targetTab && !isTabSleeping(targetTab) && !isTabAlwaysActive(targetTab) && win.gBrowser.tabs.length > 1
          );
          item.hidden = !canUnload;
          hardItem.hidden = !canUnload;
          sep.hidden = !targetTab;
        });
      }

      // --- 4.3 Очистка памяти перенесена в меню «трёх точек» (#appMenu-lc-memory-button) ---
      // Удаляем старую кнопку из панели инструментов, если осталась от предыдущей сессии.
      const legacyToolbarMemBtn = doc.getElementById("lc-memory-saver-btn");
      if (legacyToolbarMemBtn) legacyToolbarMemBtn.remove();

      function getMenuMemBtn() {
        return doc.getElementById("appMenu-lc-memory-button");
      }

      function setMenuMemVisual(labelText, stateAttr = "") {
        const btn = getMenuMemBtn();
        if (!btn) return;
        if (btn.getAttribute("label") !== labelText) {
          btn.setAttribute("label", labelText);
        }
        if (stateAttr === "busy") {
          btn.setAttribute("data-busy", "true");
          btn.removeAttribute("data-flash");
        } else if (stateAttr === "flash") {
          btn.removeAttribute("data-busy");
          btn.setAttribute("data-flash", "true");
        } else {
          btn.removeAttribute("data-busy");
          btn.removeAttribute("data-flash");
        }
      }

      const runMemoryClean = async () => {
        if (memCleanBusy) return null;
        memCleanBusy = true;
        const startedAt = Date.now();
        setMenuMemVisual("⏳ Очистка памяти…", "busy");

        await sleepMs(60);

        let res = null;
        try {
          res = await minimizeMemoryNow(true);
          const elapsed = Date.now() - startedAt;
          if (elapsed < 750) {
            await sleepMs(750 - elapsed);
          }
          const freedMb = Math.round((res.freedBytes || 0) / (1024 * 1024));
          let summaryText = "Очищено";
          if (freedMb >= 5) {
            summaryText =
              res.discardedCount > 0
                ? `−${freedMb} МБ (${res.discardedCount} вкл.)`
                : `−${freedMb} МБ`;
          } else if (res.discardedCount > 0) {
            summaryText = `Усыплено: ${res.discardedCount}`;
          }
          autoCleanLastSummary = summaryText;
          memFlashUntil = Date.now() + 2400;
          setMenuMemVisual(`✓ Очищено: ${summaryText}`, "flash");
          notifyAutoCleanUI();
          invalidateRustMemCache();
          win.setTimeout(() => {
            if (Date.now() >= memFlashUntil - 50) {
              setMenuMemVisual(
                lastMemSnap ? `Очистить память · ${formatRam(lastMemSnap.displayBytes)}` : "Очистить память",
                ""
              );
              refreshMemoryBtn(true);
            }
          }, 2400);
        } finally {
          memCleanBusy = false;
        }
        return res;
      };

      win.__lcTriggerMemoryClean = runMemoryClean;

      let refreshMemSeq = 0;
      function applyMemSnapToBtn(btn, displayBytes, wsBytes, commitBytes) {
        if (!btn || displayBytes <= 0) return;
        lastMemSnap = {
          displayBytes,
          wsBytes: wsBytes || displayBytes,
          commitBytes: commitBytes || wsBytes || displayBytes,
        };
        if (!memCleanBusy && Date.now() >= memFlashUntil) {
          setMenuMemVisual(`Очистить память · ${formatRam(displayBytes)}`, "");
          btn.setAttribute(
            "tooltiptext",
            `LittleChrome Memory Saver (Rust Engine)\n` +
              `ОЗУ (Private WS / Диспетчер задач): ${formatRam(displayBytes)}\n` +
              `Общий Working Set: ${formatRam(lastMemSnap.wsBytes)}\n` +
              `Выделено (Private Commit): ${formatRam(lastMemSnap.commitBytes)}`
          );
        }
      }

      async function refreshMemoryBtn(force = false) {
        const btn = getMenuMemBtn();
        if (!btn) return;
        if (isTabDragActive(win)) return;
        if (!force && win.windowState === win.STATE_MINIMIZED) return;
        if (memCleanBusy || Date.now() < memFlashUntil) return;
        const seq = ++refreshMemSeq;
        const rustMem = await fetchRustEngineMemorySummary(force);
        if (seq !== refreshMemSeq) return;
        let displayBytes = 0;
        let wsBytes = 0;
        let commitBytes = 0;
        if (rustMem && (rustMem.private_ws_bytes > 0 || rustMem.working_set_bytes > 0)) {
          displayBytes =
            rustMem.private_ws_bytes > 0 ? rustMem.private_ws_bytes : rustMem.working_set_bytes;
          wsBytes = rustMem.working_set_bytes || displayBytes;
          commitBytes = rustMem.commit_bytes || wsBytes;
        } else {
          const info = await getCachedProcInfo(force);
          if (!info || seq !== refreshMemSeq) return;
          commitBytes = getTotalBrowserBytes(info);
          const osWs = await fetchOsWorkingSet(info);
          if (seq !== refreshMemSeq) return;
          displayBytes = osWs && osWs > 0 ? osWs : commitBytes;
          wsBytes = displayBytes;
        }
        applyMemSnapToBtn(btn, displayBytes, wsBytes, commitBytes);
      }

      // Стабилизатор ОЗУ против плавного дрейфа памяти на любой вкладке (about:home, Spotify и др.):
      // раз в 45с проверяет прирост Private WS; НЕ вызывает foreground heap-minimize (чтобы не провоцировать
      // скачки +190 МБ и 14% CPU в Spotify!), а применяет чистый zero-CPU OS Working Set trim через Rust-движок.
      let lastSteadyPrivBytes = 0;
      const steadyRamTimer = win.setInterval(async () => {
        try {
          if (isTabDragActive(win) || win.windowState === win.STATE_MINIMIZED) return;
          const snap = await fetchRustEngineMemorySummary(true);
          if (!snap || !snap.ok) return;
          const curPriv = snap.private_ws_bytes > 0 ? snap.private_ws_bytes : snap.working_set_bytes || 0;
          if (curPriv <= 0) return;
          applyMemSnapToBtn(
            getMenuMemBtn(),
            curPriv,
            snap.working_set_bytes || curPriv,
            snap.commit_bytes || curPriv
          );
          if (lastSteadyPrivBytes === 0) {
            lastSteadyPrivBytes = curPriv;
            return;
          }
          const grewBy = curPriv - lastSteadyPrivBytes;
          const activeSpec = win.gBrowser?.selectedTab?.linkedBrowser?.currentURI?.spec || "";
          const isHome = activeSpec === "about:home" || activeSpec === "about:newtab" || activeSpec === "about:blank";
          // Ядерные LRU-квоты Windows (`SetProcessWorkingSetSizeEx`) уже держат открытые процессы
          // в пределах ~135–145 МБ без пилы 60→150 МБ; steadyRamTimer страхует только реальный > 175 МБ рост.
          const ceilingBytes = isHome ? 155 * 1024 * 1024 : 175 * 1024 * 1024;
          if ((curPriv > ceilingBytes && grewBy >= 25 * 1024 * 1024) || curPriv > ceilingBytes + 30 * 1024 * 1024) {
            if (!isTabDragActive(win)) {
              await fetch("http://127.0.0.1:8765/api/engine/purge", {
                method: "POST",
                headers: { "Content-Type": "application/json" },
                body: JSON.stringify({ mode: "tray_restore", exclude_pids: [] }),
              }).catch(() => {});
              invalidateRustMemCache();
              const after = await fetchRustEngineMemorySummary(true);
              if (after && after.private_ws_bytes > 0) {
                lastSteadyPrivBytes = after.private_ws_bytes;
                applyMemSnapToBtn(
                  getMenuMemBtn(),
                  after.private_ws_bytes,
                  after.working_set_bytes,
                  after.commit_bytes
                );
              }
            }
          } else if (curPriv < lastSteadyPrivBytes) {
            lastSteadyPrivBytes = curPriv;
          }
        } catch {}
      }, 45000);

      // Гидрационно-адаптивный неблокирующий пост-нагрузочный сброс кэшей (Home & SPA / Spotify):
      // координируется с Rust-губернатором через `mode: "post_load"` (`curPriv >= 88 МБ` после мягкого `heap-minimize`),
      // а после 1-го сброса делает лёгкую проверку на +5.5с (и до +8.5с при продолжающемся росте),
      // срабатывая повторно ТОЛЬКО при реальном пост-гидрационном росте >= 150 МБ и +55 МБ через >= 7с.
      const MB = 1024 * 1024;
      let postLoadSettleTimer = null;
      let postLoadSettleSeq = 0;
      let lastPostLoadShedAt = 0;
      let lastPostShedPrivBytes = 0;
      let lastPostLoadUri = "";

      const schedulePostLoadSettle = () => {
        if (postLoadSettleTimer) win.clearTimeout(postLoadSettleTimer);
        const seq = ++postLoadSettleSeq;
        const startedAt = Date.now();
        let prevPriv = null;
        let checkIdx = 0;
        let shedCount = 0;
        let observerStage = 0;
        const MAX_CHECKS = 6;

        const executePostLoadShed = async (settleWaitMs, fallbackPriv) => {
          // Мягкий асинхронный `heap-minimize` (БЕЗ сброса imgCache/cache2, чтобы картинки не перегружались!):
          // даём Gecko декоммитить отработанную кучу старта/гидрации до однократного `post_load` purge.
          await sleepMs(Math.min(settleWaitMs, 450));
          if (
            seq !== postLoadSettleSeq ||
            isTabDragActive(win) ||
            win.gBrowser?.selectedBrowser?.webProgress?.isLoadingDocument
          ) {
            return null;
          }

          const anyAudible = Array.from(win.gBrowser?.tabs || []).some(
            (t) => t && (t.soundPlaying || t.hasAttribute("soundplaying"))
          );
          if (!anyAudible) {
            triggerAsyncCacheShed(false);
            await sleepMs(550);
          }
          if (
            seq !== postLoadSettleSeq ||
            isTabDragActive(win) ||
            win.gBrowser?.selectedBrowser?.webProgress?.isLoadingDocument
          ) {
            return null;
          }

          let postPriv = fallbackPriv;
          try {
            const pResp = await fetch("http://127.0.0.1:8765/api/engine/purge", {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ mode: "post_load", exclude_pids: [] }),
            });
            if (pResp.ok) {
              const pData = await pResp.json();
              if (
                pData &&
                Number.isFinite(pData.after_priv_ws_bytes) &&
                pData.after_priv_ws_bytes > 0
              ) {
                postPriv = pData.after_priv_ws_bytes;
              }
            }
          } catch {}

          invalidateRustMemCache();
          await sleepMs(250);
          const afterSnap = await fetchRustEngineMemorySummary(true);
          if (afterSnap && afterSnap.private_ws_bytes > 0) {
            postPriv = afterSnap.private_ws_bytes;
            applyMemSnapToBtn(
              getMenuMemBtn(),
              afterSnap.private_ws_bytes,
              afterSnap.working_set_bytes,
              afterSnap.commit_bytes
            );
          }
          lastPostShedPrivBytes = postPriv;
          lastPostLoadShedAt = Date.now();
          lastPostLoadUri = win.gBrowser?.selectedTab?.linkedBrowser?.currentURI?.spec || "";
          shedCount++;
          refreshMemoryBtn(true);
          return postPriv;
        };

        const runPostShedObserver = async () => {
          postLoadSettleTimer = null;
          if (seq !== postLoadSettleSeq) return;
          if (isTabDragActive(win)) {
            if (observerStage === 1) {
              observerStage = 2;
              postLoadSettleTimer = win.setTimeout(runPostShedObserver, 3000);
            }
            return;
          }
          try {
            const snap = await fetchRustEngineMemorySummary(true);
            if (seq !== postLoadSettleSeq || !snap || !snap.ok) return;
            const curPriv =
              snap.private_ws_bytes > 0 ? snap.private_ws_bytes : snap.working_set_bytes || 0;
            const sinceLastShed = Date.now() - lastPostLoadShedAt;
            const needsSecondShed =
              curPriv >= 150 * MB &&
              curPriv > lastPostShedPrivBytes + 55 * MB &&
              sinceLastShed >= 7000;
            if (needsSecondShed) {
              await executePostLoadShed(950, curPriv);
              return;
            }
            // Если на +5.5с память продолжает расти (многоэтапная гидрация SPA), делаем один финальный замер на +8.5с
            const stillClimbing =
              prevPriv !== null &&
              curPriv > prevPriv + 12 * MB &&
              curPriv > lastPostShedPrivBytes + 25 * MB;
            prevPriv = curPriv;
            if (observerStage === 1 && stillClimbing) {
              observerStage = 2;
              postLoadSettleTimer = win.setTimeout(runPostShedObserver, 3000);
            }
          } catch {}
        };

        const runSettleCheck = async () => {
          postLoadSettleTimer = null;
          if (seq !== postLoadSettleSeq) return;
          if (isTabDragActive(win)) {
            if (checkIdx < MAX_CHECKS) {
              postLoadSettleTimer = win.setTimeout(runSettleCheck, 1800);
            }
            return;
          }

          try {
            const rustMem = await fetchRustEngineMemory(true);
            if (seq !== postLoadSettleSeq) return;
            if (!rustMem || !rustMem.ok) {
              if (checkIdx < MAX_CHECKS) {
                postLoadSettleTimer = win.setTimeout(runSettleCheck, 1800);
              }
              return;
            }

            checkIdx++;
            const curPriv =
              rustMem.private_ws_bytes > 0
                ? rustMem.private_ws_bytes
                : rustMem.working_set_bytes || 0;
            const gpuCommit = Array.isArray(rustMem.processes)
              ? rustMem.processes.reduce(
                  (mx, p) => (p && p.role === "gpu" && p.commit_bytes > mx ? p.commit_bytes : mx),
                  0
                )
              : 0;

            const now = Date.now();
            const curUri = win.gBrowser?.selectedTab?.linkedBrowser?.currentURI?.spec || "";
            const uriChanged = Boolean(curUri && lastPostLoadUri && curUri !== lastPostLoadUri);
            const minShedCooldownMs = uriChanged ? 15000 : 30000;
            const sinceLastShed = now - lastPostLoadShedAt;
            const spikeRearmAllowed =
              lastPostLoadShedAt > 0 &&
              sinceLastShed >= 18000 &&
              curPriv > lastPostShedPrivBytes + 140 * MB;

            if (lastPostLoadShedAt > 0 && sinceLastShed < minShedCooldownMs && !spikeRearmAllowed) {
              prevPriv = curPriv;
              if (checkIdx < MAX_CHECKS) {
                postLoadSettleTimer = win.setTimeout(runSettleCheck, 1800);
              }
              return;
            }

            const elapsed = now - startedAt;
            const stabilizedAndHeavy =
              prevPriv !== null &&
              Math.abs(curPriv - prevPriv) < 22 * MB &&
              (curPriv >= 88 * MB || gpuCommit > 160 * MB);
            const overdueAndHeavy = elapsed >= 7500 && curPriv > 120 * MB;
            prevPriv = curPriv;

            if (stabilizedAndHeavy || overdueAndHeavy) {
              if (isTabDragActive(win)) return;
              const postPriv = await executePostLoadShed(1300, curPriv);
              if (postPriv !== null && shedCount === 1 && seq === postLoadSettleSeq) {
                prevPriv = postPriv;
                observerStage = 1;
                postLoadSettleTimer = win.setTimeout(runPostShedObserver, 5500);
              }
              return;
            }

            if (checkIdx < MAX_CHECKS) {
              postLoadSettleTimer = win.setTimeout(runSettleCheck, 1800);
            }
          } catch {}
        };

        postLoadSettleTimer = win.setTimeout(runSettleCheck, 2000);
      };

      const postLoadProgressListener = {
        onStateChange(browser, webProgress, request, stateFlags) {
          const START = Ci.nsIWebProgressListener.STATE_START;
          const STOP = Ci.nsIWebProgressListener.STATE_STOP;
          const DOC = Ci.nsIWebProgressListener.STATE_IS_DOCUMENT;
          if ((stateFlags & START) && (stateFlags & DOC) && webProgress?.isTopLevel) {
            // Сразу регистрируем active_tab_pid до начала загрузки HTML/картинок, чтобы контент-процесс не попал в EcoQoS!
            pushEngineContext(win);
            win.setTimeout(() => pushEngineContext(win), 150);
          } else if ((stateFlags & STOP) && (stateFlags & DOC) && webProgress?.isTopLevel) {
            pushEngineContext(win);
            schedulePostLoadSettle();
          }
        },
      };
      try {
        win.gBrowser.addTabsProgressListener(postLoadProgressListener);
      } catch {}
      try {
        win.gBrowser.tabContainer.addEventListener("TabRemotenessChange", () => {
          pushEngineContext(win);
        });
      } catch {}
      // Однократное планирование на случай, если стартовая вкладка успела завершить STATE_STOP до подключения bootstrap
      schedulePostLoadSettle();

      // Если из прошлой сессии восстановилась устаревшая вкладка moz-extension://.../newtab.html —
      // аккуратно возвращаем её на чистую домашнюю страницу LittleChrome (about:home).
      win.setTimeout(() => {
        try {
          for (const tab of Array.from(win.gBrowser.tabs)) {
            const spec = tab.linkedBrowser?.currentURI?.spec || "";
            if (spec.startsWith("moz-extension://") && spec.endsWith("/newtab.html")) {
              tab.linkedBrowser.loadURI(Services.io.newURI("about:home"), {
                triggeringPrincipal: Services.scriptSecurityManager.getSystemPrincipal(),
              });
            }
          }
        } catch {}
      }, 350);

      // --- 4.4 Автоусыпление неактивных вкладок (Мягкая заморозка БЕЗ перезагрузки и потери данных) ---
      const idleTimer = win.setInterval(async () => {
        try {
          const enabled = Services.prefs.getBoolPref("littlechrome.memorySaver.enabled", true);
          if (!enabled) return;
          const idleMins = Math.max(
            1,
            Services.prefs.getIntPref("littlechrome.memorySaver.idleMinutes", 2)
          );
          const cutoff = Date.now() - idleMins * 60 * 1000;
          let sleptAny = false;
          for (const tab of Array.from(win.gBrowser.tabs)) {
            if (isTabDiscardEligible(tab) && (tab.__lcLastActive || 0) < cutoff) {
              if (await softFreezeTab(win, tab, null)) {
                sleptAny = true;
              }
            }
          }
          if (sleptAny) {
            triggerAsyncCacheShed(false);
            await sleepMs(450);
            await requestOsWorkingSetTrim(null, "no-gpu");
            refreshMemoryBtn(true);
          }
        } catch {}
      }, 60000);

      win.addEventListener(
        "unload",
        () => {
          win.clearInterval(steadyRamTimer);
          win.clearInterval(idleTimer);
          stopAppMenuLiveTimer();
          clearTrayTimers();
          postLoadSettleSeq++;
          if (postLoadSettleTimer) {
            win.clearTimeout(postLoadSettleTimer);
            postLoadSettleTimer = null;
          }
          try {
            win.gBrowser.removeTabsProgressListener(postLoadProgressListener);
          } catch {}
        },
        { once: true }
      );
    };

    if (win.document.readyState === "complete") {
      setupFeatures();
    } else {
      win.addEventListener("load", setupFeatures, { once: true });
    }
  }

  for (const win of Services.wm.getEnumerator("navigator:browser")) {
    attachBrowserWindow(win);
    try {
      for (const tab of win.gBrowser.tabs) {
        const contentDoc = tab.linkedBrowser?.contentDocument;
        if (contentDoc) attachRebranderToDoc(contentDoc);
      }
    } catch {}
  }

  const docObserver = {
    observe(subject, topic) {
      if (topic === "document-element-inserted" && subject) {
        attachRebranderToDoc(subject);
      } else if (topic === "domwindowopened" && subject) {
        subject.addEventListener(
          "load",
          () => {
            if (subject.document?.documentElement?.getAttribute("windowtype") === "navigator:browser") {
              attachBrowserWindow(subject);
            } else if (subject.document) {
              attachRebranderToDoc(subject.document);
            }
          },
          { once: true }
        );
      }
    },
  };

  Services.obs.addObserver(docObserver, "document-element-inserted");
  Services.obs.addObserver(docObserver, "domwindowopened");

  // Мост одиночного экземпляра для Windows Default Browser: открывает внешние URL в текущем окне
  async function startBrowserCommandSyncLoop() {
    let seq = 0;
    try {
      const initResp = await fetch("http://127.0.0.1:8765/api/system/command/wait", { cache: "no-store" });
      if (initResp.ok) {
        const initCmd = await initResp.json().catch(() => null);
        if (initCmd && typeof initCmd.seq === "number") seq = initCmd.seq;
      }
    } catch {}
    while (true) {
      try {
        const resp = await fetch(`http://127.0.0.1:8765/api/system/command/wait?seq=${seq}`, { cache: "no-store" });
        if (resp.ok) {
          const cmd = await resp.json().catch(() => null);
          if (cmd && typeof cmd.seq === "number" && cmd.seq > seq) {
            seq = cmd.seq;
            if (cmd.action === "soft_gc") {
              // НИКОГДА не запускаем heap-minimize на открытом/видимом окне (во избежание GC-спайков в Spotify)
              const win = Services.wm.getMostRecentWindow("navigator:browser");
              if (win && win.windowState === win.STATE_MINIMIZED && !isTabDragActive(win)) {
                triggerAsyncCacheShed(false);
              }
            } else if (cmd.action === "icon_updated") {
              refreshActiveCustomIcon();
            } else if (cmd.action === "open_url" && cmd.arg) {
              const targetUrl = String(cmd.arg).trim();
              const win = Services.wm.getMostRecentWindow("navigator:browser");
              if (win && win.gBrowser && targetUrl) {
                try {
                  const uri = Services.io.newURI(targetUrl);
                  const tab = win.gBrowser.addTab(uri.spec, {
                    triggeringPrincipal: Services.scriptSecurityManager.getSystemPrincipal(),
                  });
                  win.gBrowser.selectedTab = tab;
                  if (win.windowState === win.STATE_MINIMIZED) {
                    win.restore();
                  }
                  win.focus();
                } catch {}
              }
            }
          }
        } else {
          await sleepMs(4000);
        }
      } catch {
        await sleepMs(4000);
      }
    }
  }

  ensureNativeDohProviders();
  hookGlobalShellService();
  refreshDefaultBrowserStatus(null);
  refreshActiveCustomIcon();
  startThemeSyncLoop();
  startBrowserCommandSyncLoop();
  rescheduleAutoClean();
  // Откладываем инициализацию SearchService на 1.5с (и пропускаем после миграции v3), чтобы Tor был готов до открытия инкогнито
  {
    const w = Services.wm.getMostRecentWindow("navigator:browser");
    if (w) {
      w.setTimeout(() => configureLittleChromeSearchEngines(false), 1500);
    } else {
      try {
        const timer = Cc["@mozilla.org/timer;1"].createInstance(Ci.nsITimer);
        globalThis.__lcSearchInitTimer = timer;
        timer.initWithCallback(
          () => {
            delete globalThis.__lcSearchInitTimer;
            configureLittleChromeSearchEngines(false);
          },
          1500,
          Ci.nsITimer.TYPE_ONE_SHOT
        );
      } catch {
        configureLittleChromeSearchEngines(false);
      }
    }
  }

  // В продакшн-запуске (без явного --rdp-port) закрываем DevToolsServer детерминированно
  // через 100мс после сигнала от лаунчера (`__lcTeardownRdp`) + страховочный fallback 5с.
  if (globalThis.__lcCloseRdpAfterInit === true) {
    let rdpDestroyed = false;
    const teardownDevTools = () => {
      if (rdpDestroyed) return;
      rdpDestroyed = true;
      try {
        const mod = ChromeUtils.importESModule(
          "resource://devtools/server/devtools-server.sys.mjs"
        );
        if (mod && mod.DevToolsServer && typeof mod.DevToolsServer.destroy === "function") {
          mod.DevToolsServer.destroy();
        }
      } catch {}
    };
    const scheduleRdpTeardown = (delayMs) => {
      if (rdpDestroyed) return;
      const w = Services.wm.getMostRecentWindow("navigator:browser");
      if (w) {
        w.setTimeout(teardownDevTools, delayMs);
      } else {
        try {
          const timer = Cc["@mozilla.org/timer;1"].createInstance(Ci.nsITimer);
          globalThis.__lcRdpTeardownTimer = timer;
          timer.initWithCallback(
            () => {
              delete globalThis.__lcRdpTeardownTimer;
              teardownDevTools();
            },
            delayMs,
            Ci.nsITimer.TYPE_ONE_SHOT
          );
        } catch {}
      }
    };
    let teardownRequested = false;
    globalThis.__lcTeardownRdp = () => {
      if (teardownRequested) return "already_scheduled";
      teardownRequested = true;
      scheduleRdpTeardown(100);
      return "teardown_scheduled";
    };
    scheduleRdpTeardown(5000);
  }

  return "littlechrome_runtime_ok";
})();
