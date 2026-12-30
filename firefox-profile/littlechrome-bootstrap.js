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
  const LC_SERVER_ORIGIN =
    typeof globalThis.__lcServerOrigin === "string" && globalThis.__lcServerOrigin.trim()
      ? globalThis.__lcServerOrigin.trim().replace(/\/+$/, "")
      : "http://127.0.0.1:8765";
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
    // 1. Режим «Только HTTPS» по умолчанию без перезаписи выбора пользователя:
    // В собранном runtime его задаёт AutoConfig (defaultPref в littlechrome.cfg);
    // для системного Firefox без AutoConfig — однократная инициализация по флагу.
    for (const k of [
      "dom.security.https_only_mode",
      "dom.security.https_only_mode_pbm",
      "dom.security.https_only_mode_ever_enabled",
      "dom.security.https_only_mode_ever_enabled_pbm",
    ]) {
      try { if (Services.prefs.prefIsLocked(k)) Services.prefs.unlockPref(k); } catch {}
    }
    const autoConfigActive = defBranch.getBoolPref("dom.security.https_only_mode", false);
    if (!autoConfigActive) {
      if (!Services.prefs.getBoolPref("littlechrome.defaults.httpsOnlyAllWindowsV2", false)) {
        if (!Services.prefs.prefHasUserValue("dom.security.https_only_mode")) {
          try { Services.prefs.setBoolPref("dom.security.https_only_mode", true); } catch {}
          try { Services.prefs.setBoolPref("dom.security.https_only_mode_ever_enabled", true); } catch {}
        }
        try { Services.prefs.setBoolPref("littlechrome.defaults.httpsOnlyAllWindowsV2", true); } catch {}
      }
    }
    // Однократная миграция профилей с v1.1.5: если пользователь отключил HTTPS-Only во всех окнах,
    // но остался старый хвост dom.security.https_only_mode_pbm = true из прежнего user.js — снимаем его.
    if (!Services.prefs.getBoolPref("littlechrome.httpsOnly.v117Migrated", false)) {
      const httpsAll = Services.prefs.getBoolPref("dom.security.https_only_mode", false);
      const httpsPbm = Services.prefs.getBoolPref("dom.security.https_only_mode_pbm", false);
      if (!httpsAll && httpsPbm) {
        try { Services.prefs.setBoolPref("dom.security.https_only_mode_pbm", false); } catch {}
      }
      try { Services.prefs.setBoolPref("littlechrome.httpsOnly.v117Migrated", true); } catch {}
    }
    // 2. Полное отключение телеметрии, Glean/Usage Ping, DAP, PPA, Crash Reports, Targeting Snapshot и Studies
    const zeroTelemetryBools = [
      ["datareporting.usage.uploadEnabled", false],
      ["datareporting.healthreport.uploadEnabled", false],
      ["datareporting.healthreport.service.enabled", false],
      ["datareporting.policy.dataSubmissionEnabled", false],
      ["datareporting.policy.dataSubmissionPolicyBypassNotification", true],
      ["telemetry.fog.init_on_shutdown", false],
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
      ["toolkit.telemetry.pioneer-new-studies-available", false],
      ["toolkit.telemetry.geckoview.streaming", false],
      ["toolkit.telemetry.rejected", true],
      ["toolkit.telemetry.reportingpolicy.firstRun", false],
      ["toolkit.telemetry.ecosystemtelemetry.enabled", false],
      ["toolkit.telemetry.hybridContent.enabled", false],
      ["toolkit.telemetry.dap_enabled", false],
      ["toolkit.telemetry.coverage.opt-out", true],
      ["toolkit.coverage.opt-out", true],
      ["dom.private-attribution.submission.enabled", false],
      ["network.trr.confirmation_telemetry_enabled", false],
      ["browser.ping-centre.telemetry", false],
      ["browser.newtabpage.activity-stream.telemetry", false],
      ["browser.newtabpage.activity-stream.feeds.telemetry", false],
      ["browser.newtabpage.activity-stream.telemetry.privatePing.enabled", false],
      ["browser.newtabpage.activity-stream.telemetry.structuredIngestion", false],
      ["browser.newtabpage.activity-stream.telemetry.ut.events", false],
      ["browser.newtabpage.ping.enabled", false],
      ["browser.newtabpage.activity-stream.asrouter.devtoolsEnabled", false],
      ["browser.newtabpage.activity-stream.asrouter.useRemoteL10n", false],
      ["browser.newtabpage.activity-stream.asrouter.userprefs.cfr.addons", false],
      ["browser.newtabpage.activity-stream.asrouter.userprefs.cfr.features", false],
      ["browser.newtabpage.activity-stream.feeds.asrouterfeed", false],
      ["browser.newtabpage.activity-stream.discoverystream.enabled", false],
      ["browser.newtabpage.activity-stream.feeds.discoverystreamfeed", false],
      ["browser.newtabpage.activity-stream.feeds.snippets", false],
      ["browser.newtabpage.activity-stream.feeds.systemtick", false],
      ["browser.newtabpage.activity-stream.showSponsored", false],
      ["browser.newtabpage.activity-stream.showSponsoredTopSites", false],
      ["browser.newtabpage.activity-stream.showSponsoredCheckboxes", false],
      ["browser.topsites.contile.enabled", false],
      ["browser.topsites.useRemoteSetting", false],
      ["browser.search.serpEventTelemetry.enabled", false],
      ["browser.search.serpEventTelemetryCategorization.enabled", false],
      ["browser.urlbar.eventTelemetry.enabled", false],
      ["browser.urlbar.quicksuggest.enabled", false],
      ["browser.urlbar.quicksuggest.remoteSettings.enabled", false],
      ["browser.urlbar.suggest.quicksuggest.all", false],
      ["browser.urlbar.suggest.quicksuggest.sponsored", false],
      ["browser.urlbar.suggest.quicksuggest.nonsponsored", false],
      ["browser.urlbar.merino.enabled", false],
      ["browser.urlbar.suggest.trending", false],
      ["browser.urlbar.trending.featureGate", false],
      ["browser.urlbar.sponsoredTopSites", false],
      ["browser.preferences.moreFromMozilla", false],
      ["browser.vpn_promo.enabled", false],
      ["browser.promo.focus.enabled", false],
      ["browser.promo.pin.enabled", false],
      ["browser.messaging-system.whatsNewPanel.enabled", false],
      ["browser.messaging-system.fxatoolbar.enabled", false],
      ["messaging-system.rsexperimentloader.enabled", false],
      ["app.shield.optoutstudies.enabled", false],
      ["app.normandy.enabled", false],
      ["app.normandy.first_run", false],
      ["nimbus.rollouts.enabled", false],
      ["nimbus.debug", false],
      ["nimbus.validation.enabled", false],
      ["nimbus.telemetry.targetingContextEnabled", false],
      ["identity.fxaccounts.telemetry.clientAssociationPing.enabled", false],
      ["identity.fxaccounts.telemetry.clientInfoPing.enabled", false],
      ["browser.discovery.enabled", false],
      ["browser.crashReports.unsubmittedCheck.enabled", false],
      ["browser.crashReports.unsubmittedCheck.autoSubmit2", false],
      ["browser.tabs.crashReporting.sendReport", false],
      ["dom.ipc.plugins.reportCrashURL", false],
      ["security.certerrors.recordEventTelemetry", false],
      ["security.protectionspopup.recordEventTelemetry", false],
      ["security.app_menu.recordEventTelemetry", false],
      ["security.identitypopup.recordEventTelemetry", false],
      ["extensions.webcompat-reporter.enabled", false],
      ["extensions.pocket.enabled", false],
      ["browser.send_pings", false],
      ["beacon.enabled", false],
      ["network.captive-portal-service.enabled", false],
      ["network.connectivity-service.enabled", false],
      ["browser.region.update.enabled", false],
      ["browser.uitour.enabled", false],
      ["default-browser-agent.enabled", false],
      ["app.update.auto", false],
      ["app.update.checkInstallTime", false],
      ["app.update.background.enabled", false],
      ["app.update.background.scheduling.enabled", false],
      ["app.update.bits.enabled", false],
      ["app.update.service.enabled", false],
      ["app.update.staging.enabled", true],
    ];
    for (const [k, v] of zeroTelemetryBools) {
      try {
        if (!Services.prefs.prefIsLocked(k)) {
          try { defBranch.setBoolPref(k, v); } catch {}
          try { Services.prefs.setBoolPref(k, v); } catch {}
        }
      } catch {}
    }
    const zeroTelemetryInts = [
      ["app.update.background.messaging.targeting.snapshot.intervalSec", 2147483],
      ["toolkit.telemetry.prompted", 2],
      ["toolkit.telemetry.initDelay", 86400],
      ["services.settings.poll_interval", 86400],
      ["app.update.timerFirstInterval", 600000],
      ["app.update.timerMinimumDelay", 300],
    ];
    for (const [k, v] of zeroTelemetryInts) {
      try {
        if (!Services.prefs.prefIsLocked(k)) {
          try { defBranch.setIntPref(k, v); } catch {}
          try { Services.prefs.setIntPref(k, v); } catch {}
        }
      } catch {}
    }
    const zeroTelemetryStrings = [
      ["datareporting.healthreport.infoURL", ""],
      ["datareporting.policy.firstRunURL", ""],
      ["toolkit.telemetry.server", "data:,"],
      ["toolkit.telemetry.infoURL", ""],
      ["toolkit.telemetry.server_owner", ""],
      ["toolkit.telemetry.dap.leader.url", ""],
      ["toolkit.telemetry.dap.helper.url", ""],
      ["toolkit.coverage.endpoint.base", ""],
      ["dom.private-attribution.submission.url", ""],
      ["browser.newtabpage.activity-stream.telemetry.surfaceId", ""],
      ["browser.newtabpage.activity-stream.telemetry.structuredIngestion.endpoint", ""],
      ["browser.newtabpage.activity-stream.asrouter.providers.cfr", "{}"],
      ["browser.newtabpage.activity-stream.asrouter.providers.onboarding", "{}"],
      ["browser.newtabpage.activity-stream.asrouter.providers.message-groups", "{}"],
      ["browser.newtabpage.activity-stream.asrouter.providers.snippets", "{}"],
      ["browser.newtabpage.activity-stream.asrouter.providers.whats-new-panel", "{}"],
      ["browser.newtabpage.activity-stream.asrouter.providers.messaging-experiments", "{}"],
      ["app.normandy.api_url", ""],
      ["app.normandy.shieldLearnMoreUrl", ""],
      ["app.update.url", ""],
      ["app.update.url.manual", ""],
      ["app.update.url.details", ""],
      ["browser.urlbar.merino.endpointURL", ""],
      ["breakpad.reportURL", ""],
      ["app.feedback.baseURL", ""],
      ["captivedetect.canonicalURL", ""],
      ["network.connectivity-service.IPv4.url", ""],
      ["network.connectivity-service.IPv6.url", ""],
      ["browser.region.network.url", ""],
      ["browser.search.geoip.url", ""],
      ["services.settings.server", ""],
    ];
    for (const [k, v] of zeroTelemetryStrings) {
      try {
        if (!Services.prefs.prefIsLocked(k)) {
          try { defBranch.setStringPref(k, v); } catch {}
          try { Services.prefs.setStringPref(k, v); } catch {}
        }
      } catch {}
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
    // Регистрируем in-memory Fluent-источник во всех существующих и будущих content-процессах
    // (about:neterror, about:certerror, about:httpsonlyerror, about:blocked, about:home, about:newtab),
    // а также кнопку встроенного обновления «Доступно обновление» на домашней/новой вкладке.
    const inlineBrandFtl =
      `-brand-shorter-name = LittleChrome\n` +
      `-brand-short-name = LittleChrome\n` +
      `-brand-shortcut-name = LittleChrome\n` +
      `-brand-full-name = LittleChrome\n` +
      `-brand-product-name = LittleChrome\n` +
      `-vendor-short-name = LittleChrome\n` +
      `trademarkInfo = { " " }\n`;
    const inlineBrandingsFtl =
      `-profiler-brand-name = LittleChrome\n` +
      `-firefoxlabs-brand-name = LittleChrome\n` +
      `-firefox-brand-name = LittleChrome\n` +
      `-firefox-home-brand-name = LittleChrome\n` +
      `-firefox-enterprise-brand-name = LittleChrome\n` +
      `-firefoxview-brand-name = LittleChrome\n` +
      `-smart-window-brand-name = LittleChrome\n` +
      `-fxaccount-brand-name = LittleChrome\n` +
      `-mozilla-brand-name = LittleChrome\n` +
      `-mozilla-vpn-brand-name = LittleChrome\n` +
      `-lockwise-brand-name = LittleChrome\n` +
      `-monitor-brand-name = LittleChrome\n` +
      `-relay-brand-name = LittleChrome\n` +
      `-relay-brand-short-name = LittleChrome\n` +
      `-mdn-brand-name = MDN\n` +
      `-thunderbird-brand-name = Thunderbird\n` +
      `-thunderbird-brand-short-name = Thunderbird\n` +
      `-vpn-product-name = LittleChrome\n`;
    const contentL10nScript =
      `(() => {\n` +
      `  if (globalThis.__lcContentL10nRegistered) return;\n` +
      `  globalThis.__lcContentL10nRegistered = true;\n` +
      `  const BRAND_FTL = ${JSON.stringify(inlineBrandFtl)};\n` +
      `  const BRANDINGS_FTL = ${JSON.stringify(inlineBrandingsFtl)};\n` +
      `  let lcBrandL10nDone = false;\n` +
      `  const ensureAboutBrandL10n = () => {\n` +
      `    if (lcBrandL10nDone) return;\n` +
      `    lcBrandL10nDone = true;\n` +
      `    try {\n` +
      `      if (typeof L10nFileSource !== "undefined" && typeof L10nRegistry !== "undefined") {\n` +
      `        const reg = L10nRegistry.getInstance();\n` +
      `        let s = null;\n` +
      `        if (typeof L10nFileSource.createMock === "function") {\n` +
      `          const files = [];\n` +
      `          for (const loc of ["ru", "en-US"]) {\n` +
      `            files.push({ path: "resource://lc-brand/" + loc + "/branding/brand.ftl", source: BRAND_FTL });\n` +
      `            files.push({ path: "resource://lc-brand/" + loc + "/browser/branding/brandings.ftl", source: BRANDINGS_FTL });\n` +
      `            files.push({ path: "resource://lc-brand/" + loc + "/toolkit/branding/brandings.ftl", source: BRANDINGS_FTL });\n` +
      `          }\n` +
      `          s = L10nFileSource.createMock("littlechrome-brand-override", "app", ["ru", "en-US"], "resource://lc-brand/{locale}/", files);\n` +
      `        }\n` +
      `        if (s) {\n` +
      `          if (typeof reg.hasSource === "function" && reg.hasSource("littlechrome-brand-override")) {\n` +
      `            if (typeof reg.updateSources === "function") reg.updateSources([s]);\n` +
      `          } else {\n` +
      `            reg.registerSources([s]);\n` +
      `          }\n` +
      `        }\n` +
      `      }\n` +
      `    } catch {}\n` +
      `  };\n` +
      `  try {\n` +
      `    const re = /\\b(?:Mozilla\\s+Firefox(?:\\s+Developer\\s+Edition|\\s+Nightly|\\s+Developer|\\s+Aurora)?|Firefox\\s+Developer\\s+Edition|Firefox\\s+Nightly|Firefox\\s+Develope(?:r)?|Firefox\\s+Aurora|Firefox\\s+Labs|Developer\\s+Edition|DevEdition|Firefox)\\b/gi;\n` +
      `    const scrub = (doc) => {\n` +
      `      try {\n` +
      `        if (!doc || !doc.documentElement) return;\n` +
      `        if (doc.title && re.test(doc.title)) { re.lastIndex = 0; doc.title = doc.title.replace(re, "LittleChrome"); }\n` +
      `        const walk = (root) => {\n` +
      `          const tw = doc.createTreeWalker(root, 4);\n` +
      `          let n;\n` +
      `          while ((n = tw.nextNode())) {\n` +
      `            const v = n.nodeValue;\n` +
      `            if (v && re.test(v)) { re.lastIndex = 0; n.nodeValue = v.replace(re, "LittleChrome"); }\n` +
      `          }\n` +
      `          for (const el of root.querySelectorAll ? root.querySelectorAll("*") : []) {\n` +
      `            if (el.shadowRoot) walk(el.shadowRoot);\n` +
      `          }\n` +
      `        };\n` +
      `        walk(doc.documentElement);\n` +
      `      } catch {}\n` +
      `    };\n` +
      `    const cpmm = typeof Services !== "undefined" && Services.cpmm ? Services.cpmm : null;\n` +
      `    const sendParent = (name, data) => {\n` +
      `      try {\n` +
      `        if (typeof sendAsyncMessage === "function") { sendAsyncMessage(name, data); return; }\n` +
      `        if (cpmm && typeof cpmm.sendAsyncMessage === "function") cpmm.sendAsyncMessage(name, data);\n` +
      `      } catch {}\n` +
      `    };\n` +
      `    const listenParent = (name, fn) => {\n` +
      `      try {\n` +
      `        if (typeof addMessageListener === "function") { addMessageListener(name, fn); return; }\n` +
      `        if (cpmm && typeof cpmm.addMessageListener === "function") cpmm.addMessageListener(name, fn);\n` +
      `      } catch {}\n` +
      `    };\n` +
      `    const _Cc = typeof Cc !== "undefined" ? Cc : Components.classes;\n` +
      `    const _Ci = typeof Ci !== "undefined" ? Ci : Components.interfaces;\n` +
      `    const AUTOSCROLL_AGENT_CSS = ":root[lc-autoscrolling=\\"true\\"], :root[lc-autoscrolling=\\"true\\"] *, :root[lc-autoscrolling=\\"true\\"] *::before, :root[lc-autoscrolling=\\"true\\"] *::after { cursor: none !important; }";\n` +
      `    let lcAutoscrollSheetRegistered = false;\n` +
      `    let lcAutoscrollSheetUri = null;\n` +
      `    const ensureContentAutoscrollAgentSheet = () => {\n` +
      `      if (lcAutoscrollSheetRegistered) return;\n` +
      `      try {\n` +
      `        if (!lcAutoscrollSheetUri) {\n` +
      `          lcAutoscrollSheetUri = Services.io.newURI("data:text/css;charset=utf-8," + encodeURIComponent(AUTOSCROLL_AGENT_CSS));\n` +
      `        }\n` +
      `        const sss = _Cc["@mozilla.org/content/style-sheet-service;1"].getService(_Ci.nsIStyleSheetService);\n` +
      `        if (!sss.sheetRegistered(lcAutoscrollSheetUri, sss.AGENT_SHEET)) {\n` +
      `          sss.loadAndRegisterSheet(lcAutoscrollSheetUri, sss.AGENT_SHEET);\n` +
      `        }\n` +
      `        lcAutoscrollSheetRegistered = true;\n` +
      `      } catch {}\n` +
      `    };\n` +
      `    let lcAutoscrollActive = Boolean(cpmm?.initialProcessData?.lcAutoscrollActive || Services?.ppmm?.initialProcessData?.lcAutoscrollActive);\n` +
      `    const trackedContentDocs = new Set();\n` +
      `    const syncDocAutoscrollAttr = (doc) => {\n` +
      `      try {\n` +
      `        if (!doc || !doc.documentElement) return;\n` +
      `        if (doc.defaultView && doc.defaultView.closed) {\n` +
      `          trackedContentDocs.delete(doc);\n` +
      `          return;\n` +
      `        }\n` +
      `        if (lcAutoscrollActive) {\n` +
      `          if (doc.documentElement.getAttribute("lc-autoscrolling") !== "true") {\n` +
      `            doc.documentElement.setAttribute("lc-autoscrolling", "true");\n` +
      `          }\n` +
      `        } else if (doc.documentElement.hasAttribute("lc-autoscrolling")) {\n` +
      `          doc.documentElement.removeAttribute("lc-autoscrolling");\n` +
      `        }\n` +
      `      } catch {}\n` +
      `    };\n` +
      `    const registerTrackedDoc = (doc) => {\n` +
      `      if (!doc || trackedContentDocs.has(doc)) return;\n` +
      `      trackedContentDocs.add(doc);\n` +
      `      try {\n` +
      `        const w = doc.defaultView;\n` +
      `        if (w) w.addEventListener("unload", () => trackedContentDocs.delete(doc), { once: true });\n` +
      `      } catch {}\n` +
      `    };\n` +
      `    const collectChildWinDocs = (w, seenWins, outDocs) => {\n` +
      `      if (!w || seenWins.has(w)) return;\n` +
      `      seenWins.add(w);\n` +
      `      try {\n` +
      `        if (w.closed) return;\n` +
      `        if (w.document) outDocs.add(w.document);\n` +
      `        const frames = w.frames;\n` +
      `        if (frames && typeof frames.length === "number") {\n` +
      `          for (let i = 0; i < frames.length; i++) {\n` +
      `            try { collectChildWinDocs(frames[i], seenWins, outDocs); } catch {}\n` +
      `          }\n` +
      `        }\n` +
      `        if (w.docShell) {\n` +
      `          try {\n` +
      `            const dsEnum = w.docShell.getAllDocShellsInSubtree(_Ci.nsIDocShellTreeItem.typeAll, _Ci.nsIDocShell.ENUMERATE_FORWARDS);\n` +
      `            for (const ds of dsEnum) {\n` +
      `              try {\n` +
      `                const cw = ds.domWindow;\n` +
      `                if (cw && !seenWins.has(cw)) collectChildWinDocs(cw, seenWins, outDocs);\n` +
      `              } catch {}\n` +
      `            }\n` +
      `          } catch {}\n` +
      `        }\n` +
      `      } catch {}\n` +
      `    };\n` +
      `    const setContentAutoscrollCursor = (active) => {\n` +
      `      ensureContentAutoscrollAgentSheet();\n` +
      `      lcAutoscrollActive = Boolean(active);\n` +
      `      const seenWins = new Set();\n` +
      `      const outDocs = new Set();\n` +
      `      for (const d of Array.from(trackedContentDocs)) {\n` +
      `        if (!d || (d.defaultView && d.defaultView.closed)) {\n` +
      `          trackedContentDocs.delete(d);\n` +
      `        } else {\n` +
      `          outDocs.add(d);\n` +
      `        }\n` +
      `      }\n` +
      `      try {\n` +
      `        const winEnum = Services.ww.getWindowEnumerator();\n` +
      `        while (winEnum.hasMoreElements()) {\n` +
      `          collectChildWinDocs(winEnum.getNext(), seenWins, outDocs);\n` +
      `        }\n` +
      `      } catch {}\n` +
      `      for (const d of outDocs) {\n` +
      `        registerTrackedDoc(d);\n` +
      `        syncDocAutoscrollAttr(d);\n` +
      `      }\n` +
      `    };\n` +
      `    ensureContentAutoscrollAgentSheet();\n` +
      `    if (lcAutoscrollActive) {\n` +
      `      setContentAutoscrollCursor(true);\n` +
      `    }\n` +
      `    listenParent("LittleChrome:Autoscroll", (msg) => {\n` +
      `      setContentAutoscrollCursor(Boolean(msg?.data?.active));\n` +
      `    });\n` +
      `    let lcExternalThemeOverride = null;\n` +
      `    const syncHomeExternalTheme = (doc) => {\n` +
      `      try {\n` +
      `        const root = doc?.documentElement;\n` +
      `        if (!root) return;\n` +
      `        let isExt = false;\n` +
      `        if (typeof lcExternalThemeOverride === "boolean") {\n` +
      `          isExt = lcExternalThemeOverride;\n` +
      `        } else if (cpmm?.initialProcessData && typeof cpmm.initialProcessData.lcExternalThemeActive === "boolean") {\n` +
      `          isExt = cpmm.initialProcessData.lcExternalThemeActive;\n` +
      `        }\n` +
      `        if (!isExt) {\n` +
      `          const aid = Services.prefs.getStringPref("extensions.activeThemeID", "default-theme@mozilla.org");\n` +
      `          if (aid && aid !== "default-theme@mozilla.org") isExt = true;\n` +
      `          else if (root.hasAttribute("lwtheme") && (root.getAttribute("theme-effective-id") || "default-theme@mozilla.org") !== "default-theme@mozilla.org") isExt = true;\n` +
      `        }\n` +
      `        if (isExt) root.setAttribute("data-lc-external-theme", "true");\n` +
      `        else root.removeAttribute("data-lc-external-theme");\n` +
      `      } catch {}\n` +
      `    };\n` +
      `    let latestUpdateState = null;\n` +
      `    const homeDocs = new Set();\n` +
      `    const renderHomeUpdateButton = (doc) => {\n` +
      `      try {\n` +
      `        if (!doc || !doc.defaultView || doc.defaultView.closed) {\n` +
      `          homeDocs.delete(doc);\n` +
      `          return;\n` +
      `        }\n` +
      `        const st = latestUpdateState;\n` +
      `        const existingWrap = doc.getElementById("lc-home-update-wrap");\n` +
      `        if (!st || st.update_available !== true) {\n` +
      `          if (existingWrap) existingWrap.remove();\n` +
      `          return;\n` +
      `        }\n` +
      `        const searchWrapper = doc.querySelector(".search-wrapper");\n` +
      `        const targetParent = (searchWrapper && searchWrapper.parentNode) || doc.body;\n` +
      `        if (!targetParent) return;\n` +
      `        let wrap = existingWrap;\n` +
      `        let btn = doc.getElementById("lc-home-update-btn");\n` +
      `        if (!wrap) {\n` +
      `          wrap = doc.createElement("div");\n` +
      `          wrap.id = "lc-home-update-wrap";\n` +
      `          wrap.style.setProperty("display", "flex");\n` +
      `          wrap.style.setProperty("justify-content", "center");\n` +
      `          wrap.style.setProperty("margin-top", "18px");\n` +
      `        }\n` +
      `        if (!btn) {\n` +
      `          btn = doc.createElement("button");\n` +
      `          btn.id = "lc-home-update-btn";\n` +
      `          btn.type = "button";\n` +
      `          btn.style.setProperty("display", "inline-flex");\n` +
      `          btn.style.setProperty("align-items", "center");\n` +
      `          btn.style.setProperty("gap", "8px");\n` +
      `          btn.style.setProperty("padding", "9px 20px");\n` +
      `          btn.style.setProperty("border-radius", "9999px");\n` +
      `          btn.style.setProperty("border", "1px solid rgba(26,115,232,0.35)");\n` +
      `          btn.style.setProperty("background", "#1a73e8");\n` +
      `          btn.style.setProperty("color", "#ffffff");\n` +
      `          btn.style.setProperty("font-size", "13.5px");\n` +
      `          btn.style.setProperty("font-weight", "600");\n` +
      `          btn.style.setProperty("cursor", "pointer");\n` +
      `          btn.addEventListener("click", () => {\n` +
      `            if (btn.disabled) return;\n` +
      `            btn.disabled = true;\n` +
      `            btn.setAttribute("data-state", "downloading");\n` +
      `            btn.textContent = "⬇ Загрузка обновления… 0%";\n` +
      `            sendParent("LittleChrome:StartUpdate", {});\n` +
      `          });\n` +
      `          wrap.appendChild(btn);\n` +
      `        }\n` +
      `        if (searchWrapper && searchWrapper.parentNode) {\n` +
      `          if (wrap.parentNode !== searchWrapper.parentNode || wrap.previousElementSibling !== searchWrapper) {\n` +
      `            searchWrapper.parentNode.insertBefore(wrap, searchWrapper.nextSibling);\n` +
      `          }\n` +
      `        } else if (!wrap.isConnected && doc.body) {\n` +
      `          doc.body.appendChild(wrap);\n` +
      `        }\n` +
      `        const phase = String(st.status || st.state || "").toLowerCase();\n` +
      `        const verRaw = String(st.latest_version || st.version || "").trim();\n` +
      `        const verTag = verRaw ? ("v" + verRaw.replace(/^v/i, "")) : "";\n` +
      `        if (phase === "downloading") {\n` +
      `          const pct = Math.max(0, Math.min(100, Math.round(Number(st.progress_pct ?? st.progress ?? 0))));\n` +
      `          btn.disabled = true;\n` +
      `          btn.setAttribute("data-state", "downloading");\n` +
      `          btn.textContent = "⬇ Загрузка обновления… " + pct + "%";\n` +
      `          btn.removeAttribute("title");\n` +
      `        } else if (phase === "installing" || phase === "verifying" || phase === "restarting") {\n` +
      `          btn.disabled = true;\n` +
      `          btn.setAttribute("data-state", "installing");\n` +
      `          btn.textContent = "⚙ Установка обновления…";\n` +
      `          btn.removeAttribute("title");\n` +
      `        } else if (phase === "error") {\n` +
      `          btn.disabled = false;\n` +
      `          btn.setAttribute("data-state", "error");\n` +
      `          btn.textContent = "⚠ Ошибка обновления — повторить";\n` +
      `          if (st.error || st.message) btn.title = String(st.error || st.message);\n` +
      `        } else {\n` +
      `          btn.disabled = false;\n` +
      `          btn.setAttribute("data-state", "available");\n` +
      `          btn.textContent = verTag ? ("⬆ Доступно обновление · " + verTag) : "⬆ Доступно обновление";\n` +
      `          btn.removeAttribute("title");\n` +
      `        }\n` +
      `      } catch {}\n` +
      `    };\n` +
      `    const renderAllHomeDocs = () => {\n` +
      `      for (const d of Array.from(homeDocs)) renderHomeUpdateButton(d);\n` +
      `    };\n` +
      `    listenParent("LittleChrome:UpdateState", (msg) => {\n` +
      `      latestUpdateState = msg && msg.data ? msg.data : null;\n` +
      `      renderAllHomeDocs();\n` +
      `    });\n` +
      `    listenParent("LittleChrome:ExternalTheme", (msg) => {\n` +
      `      lcExternalThemeOverride = Boolean(msg?.data?.active);\n` +
      `      for (const d of Array.from(homeDocs)) syncHomeExternalTheme(d);\n` +
      `    });\n` +
      `    const attachHomeDoc = (doc) => {\n` +
      `      if (!doc || homeDocs.has(doc)) return;\n` +
      `      homeDocs.add(doc);\n` +
      `      syncHomeExternalTheme(doc);\n` +
      `      const win = doc.defaultView;\n` +
      `      if (win) {\n` +
      `        win.addEventListener("unload", () => homeDocs.delete(doc), { once: true });\n` +
      `      }\n` +
      `      const mount = () => {\n` +
      `        syncHomeExternalTheme(doc);\n` +
      `        if (latestUpdateState && latestUpdateState.update_available === true) {\n` +
      `          renderHomeUpdateButton(doc);\n` +
      `          win?.setTimeout(() => renderHomeUpdateButton(doc), 250);\n` +
      `        }\n` +
      `      };\n` +
      `      if (doc.readyState === "loading") doc.addEventListener("DOMContentLoaded", mount, { once: true });\n` +
      `      else mount();\n` +
      `      sendParent("LittleChrome:GetUpdateState", {});\n` +
      `    };\n` +
      `    let videoStateByBc = null;\n` +
      `    let videoTrackedDocs = null;\n` +
      `    let docToBcKey = null;\n` +
      `    let docVideoObserverMap = null;\n` +
      `    const ensureVideoMaps = () => {\n` +
      `      if (!videoStateByBc) {\n` +
      `        videoStateByBc = new Map();\n` +
      `        videoTrackedDocs = new WeakSet();\n` +
      `        docToBcKey = new WeakMap();\n` +
      `        docVideoObserverMap = new WeakMap();\n` +
      `      }\n` +
      `    };\n` +
      `    const getDocBcKey = (doc) => {\n` +
      `      try {\n` +
      `        const w = doc?.defaultView;\n` +
      `        const id = w?.browsingContext?.top?.id ?? doc?.browsingContext?.top?.id;\n` +
      `        if (typeof id === "number" && id > 0) return id;\n` +
      `      } catch {}\n` +
      `      return "process";\n` +
      `    };\n` +
      `    const stopDocVideoObserver = (doc) => {\n` +
      `      if (!doc || !docVideoObserverMap) return;\n` +
      `      const obs = docVideoObserverMap.get(doc);\n` +
      `      if (obs) {\n` +
      `        try { obs.disconnect(); } catch {}\n` +
      `        docVideoObserverMap.delete(doc);\n` +
      `      }\n` +
      `    };\n` +
      `    const emitVideoStateIfFlipped = (bcKey, nextPlaying) => {\n` +
      `      if (!videoStateByBc) return;\n` +
      `      let entry = videoStateByBc.get(bcKey);\n` +
      `      if (!entry) {\n` +
      `        if (!nextPlaying) return;\n` +
      `        entry = { videos: new Set(), docs: new Set(), playing: false };\n` +
      `        videoStateByBc.set(bcKey, entry);\n` +
      `      }\n` +
      `      if (entry.playing === nextPlaying) {\n` +
      `        if (!nextPlaying && entry.videos.size === 0) {\n` +
      `          for (const d of Array.from(entry.docs)) stopDocVideoObserver(d);\n` +
      `          entry.docs.clear();\n` +
      `          videoStateByBc.delete(bcKey);\n` +
      `        }\n` +
      `        return;\n` +
      `      }\n` +
      `      entry.playing = nextPlaying;\n` +
      `      if (!nextPlaying && entry.videos.size === 0) {\n` +
      `        for (const d of Array.from(entry.docs)) stopDocVideoObserver(d);\n` +
      `        entry.docs.clear();\n` +
      `        videoStateByBc.delete(bcKey);\n` +
      `      }\n` +
      `      sendParent("LittleChrome:VideoState", {\n` +
      `        bcId: typeof bcKey === "number" ? bcKey : null,\n` +
      `        playing: nextPlaying,\n` +
      `      });\n` +
      `    };\n` +
      `    const pruneAndCheckPlaying = (bcKey) => {\n` +
      `      if (!videoStateByBc) return false;\n` +
      `      const entry = videoStateByBc.get(bcKey);\n` +
      `      if (!entry) return false;\n` +
      `      const activeDocs = new Set();\n` +
      `      for (const v of Array.from(entry.videos)) {\n` +
      `        try {\n` +
      `          if (!v || !v.isConnected || v.paused || v.ended || (v.muted && v.loop && !v.controls)) {\n` +
      `            entry.videos.delete(v);\n` +
      `          } else if (v.ownerDocument) {\n` +
      `            activeDocs.add(v.ownerDocument);\n` +
      `          }\n` +
      `        } catch {\n` +
      `          entry.videos.delete(v);\n` +
      `        }\n` +
      `      }\n` +
      `      for (const d of Array.from(entry.docs)) {\n` +
      `        if (!activeDocs.has(d)) {\n` +
      `          stopDocVideoObserver(d);\n` +
      `          entry.docs.delete(d);\n` +
      `        }\n` +
      `      }\n` +
      `      return entry.videos.size > 0;\n` +
      `    };\n` +
      `    const ensureDocVideoObserver = (doc, bcKey) => {\n` +
      `      if (!doc || !docVideoObserverMap || docVideoObserverMap.has(doc)) return;\n` +
      `      const root = doc.documentElement || doc;\n` +
      `      if (!root) return;\n` +
      `      const w = doc.defaultView;\n` +
      `      const MO = (w && w.MutationObserver) || (typeof MutationObserver !== "undefined" ? MutationObserver : null);\n` +
      `      if (!MO) return;\n` +
      `      try {\n` +
      `        const obs = new MO((mutations) => {\n` +
      `          let anyRemoved = false;\n` +
      `          for (let i = 0; i < mutations.length; i++) {\n` +
      `            if (mutations[i].removedNodes && mutations[i].removedNodes.length > 0) {\n` +
      `              anyRemoved = true;\n` +
      `              break;\n` +
      `            }\n` +
      `          }\n` +
      `          if (!anyRemoved) return;\n` +
      `          const curKey = docToBcKey.get(doc) ?? bcKey;\n` +
      `          const stillPlaying = pruneAndCheckPlaying(curKey);\n` +
      `          emitVideoStateIfFlipped(curKey, stillPlaying);\n` +
      `        });\n` +
      `        obs.observe(root, { childList: true, subtree: true });\n` +
      `        docVideoObserverMap.set(doc, obs);\n` +
      `      } catch {}\n` +
      `    };\n` +
      `    const onVideoStopEvent = (ev) => {\n` +
      `      const t = ev && ev.target;\n` +
      `      if (!t || t.nodeType !== 1) return;\n` +
      `      const tag = t.localName || (t.tagName && t.tagName.toLowerCase());\n` +
      `      if (tag !== "video") return;\n` +
      `      const doc = ev.currentTarget || t.ownerDocument;\n` +
      `      if (!doc || !videoStateByBc) return;\n` +
      `      const key = docToBcKey.get(doc) ?? getDocBcKey(doc);\n` +
      `      const entry = videoStateByBc.get(key);\n` +
      `      if (!entry) return;\n` +
      `      entry.videos.delete(t);\n` +
      `      const stillPlaying = pruneAndCheckPlaying(key);\n` +
      `      emitVideoStateIfFlipped(key, stillPlaying);\n` +
      `    };\n` +
      `    const activateVideoTrackingForDoc = (doc) => {\n` +
      `      ensureVideoMaps();\n` +
      `      if (!doc || videoTrackedDocs.has(doc)) return;\n` +
      `      videoTrackedDocs.add(doc);\n` +
      `      const bcKey = getDocBcKey(doc);\n` +
      `      docToBcKey.set(doc, bcKey);\n` +
      `      doc.addEventListener("pause", onVideoStopEvent, true);\n` +
      `      doc.addEventListener("ended", onVideoStopEvent, true);\n` +
      `      doc.addEventListener("emptied", onVideoStopEvent, true);\n` +
      `      const w = doc.defaultView;\n` +
      `      if (w) {\n` +
      `        const cleanupDocVideos = () => {\n` +
      `          stopDocVideoObserver(doc);\n` +
      `          if (!videoStateByBc) return;\n` +
      `          const key = docToBcKey.get(doc) ?? bcKey;\n` +
      `          const entry = videoStateByBc.get(key);\n` +
      `          if (!entry) return;\n` +
      `          entry.docs.delete(doc);\n` +
      `          for (const v of Array.from(entry.videos)) {\n` +
      `            try {\n` +
      `              if (!v || !v.isConnected || v.ownerDocument === doc || v.paused || v.ended) {\n` +
      `                entry.videos.delete(v);\n` +
      `              }\n` +
      `            } catch {\n` +
      `              entry.videos.delete(v);\n` +
      `            }\n` +
      `          }\n` +
      `          const stillPlaying = pruneAndCheckPlaying(key);\n` +
      `          emitVideoStateIfFlipped(key, stillPlaying);\n` +
      `        };\n` +
      `        w.addEventListener("pagehide", cleanupDocVideos, { once: true });\n` +
      `        w.addEventListener("unload", cleanupDocVideos, { once: true });\n` +
      `      }\n` +
      `    };\n` +
      `    const onLazyVideoPlay = (ev) => {\n` +
      `      const t = ev && ev.target;\n` +
      `      if (!t || t.nodeType !== 1) return;\n` +
      `      const tag = t.localName || (t.tagName && t.tagName.toLowerCase());\n` +
      `      if (tag !== "video" || t.paused || t.ended) return;\n` +
      `      if (t.muted && t.loop && !t.controls) return;\n` +
      `      const doc = ev.currentTarget || t.ownerDocument;\n` +
      `      if (!doc) return;\n` +
      `      activateVideoTrackingForDoc(doc);\n` +
      `      const key = docToBcKey.get(doc) ?? getDocBcKey(doc);\n` +
      `      let entry = videoStateByBc.get(key);\n` +
      `      if (!entry) {\n` +
      `        entry = { videos: new Set(), docs: new Set(), playing: false };\n` +
      `        videoStateByBc.set(key, entry);\n` +
      `      }\n` +
      `      entry.videos.add(t);\n` +
      `      entry.docs.add(doc);\n` +
      `      ensureDocVideoObserver(doc, key);\n` +
      `      emitVideoStateIfFlipped(key, true);\n` +
      `    };\n` +
      `    const attachVideoTracking = (doc) => {\n` +
      `      if (!doc) return;\n` +
      `      const uri = String(doc.documentURI || "");\n` +
      `      if (!uri.startsWith("http://") && !uri.startsWith("https://")) return;\n` +
      `      doc.addEventListener("play", onLazyVideoPlay, true);\n` +
      `    };\n` +
      `    Services.obs.addObserver((subject) => {\n` +
      `      if (lcAutoscrollActive) {\n` +
      `        registerTrackedDoc(subject);\n` +
      `        syncDocAutoscrollAttr(subject);\n` +
      `      }\n` +
      `      attachVideoTracking(subject);\n` +
      `      const uri = String(subject?.documentURI || "");\n` +
      `      if (uri.startsWith("about:")) {\n` +
      `        ensureAboutBrandL10n();\n` +
      `      }\n` +
      `      if (/^about:(?:home|newtab)(?:$|[?#])/i.test(uri)) {\n` +
      `        attachHomeDoc(subject);\n` +
      `        return;\n` +
      `      }\n` +
      `      if (!/^about:(?:neterror|certerror|httpsonlyerror|blocked|tabcrashed|restartrequired)/i.test(uri)) return;\n` +
      `      const run = () => {\n` +
      `        scrub(subject);\n` +
      `        subject.l10n?.ready?.then(() => scrub(subject)).catch(() => {});\n` +
      `        subject.defaultView?.setTimeout(() => scrub(subject), 120);\n` +
      `      };\n` +
      `      if (subject.readyState === "loading") subject.addEventListener("DOMContentLoaded", run, { once: true });\n` +
      `      else run();\n` +
      `    }, "document-element-inserted");\n` +
      `    try {\n` +
      `      const seenInitWins = new Set();\n` +
      `      const initDocs = new Set();\n` +
      `      const winEnum = Services.ww.getWindowEnumerator();\n` +
      `      while (winEnum.hasMoreElements()) {\n` +
      `        collectChildWinDocs(winEnum.getNext(), seenInitWins, initDocs);\n` +
      `      }\n` +
      `      for (const d of initDocs) {\n` +
      `        if (lcAutoscrollActive) {\n` +
      `          registerTrackedDoc(d);\n` +
      `          syncDocAutoscrollAttr(d);\n` +
      `        }\n` +
      `        attachVideoTracking(d);\n` +
      `        const u = String(d?.documentURI || "");\n` +
      `        if (u.startsWith("about:")) ensureAboutBrandL10n();\n` +
      `        if (/^about:(?:home|newtab)(?:$|[?#])/i.test(u)) attachHomeDoc(d);\n` +
      `      }\n` +
      `    } catch {}\n` +
      `  } catch {}\n` +
      `})();`;
    const dataUri =
      "data:application/javascript;charset=utf-8," + encodeURIComponent(contentL10nScript);
    if (Services.ppmm && typeof Services.ppmm.loadProcessScript === "function") {
      Services.ppmm.loadProcessScript(dataUri, true);
    }
  } catch {}

  // ==================== 1.5 ВСТРОЕННЫЙ ПРОВЕРЩИК И УСТАНОВЩИК ОБНОВЛЕНИЙ (ABOUT:HOME) ====================
  let cachedUpdateInfo = null;
  let updateCheckInFlight = false;
  let startupUpdateCheckDone = false;
  let updateInstallPolling = false;

  function broadcastUpdateState(info) {
    let normalized = info;
    if (info && typeof info === "object") {
      normalized = { ...info };
      if (!normalized.status && normalized.state) {
        normalized.status = normalized.state;
      }
      delete normalized.state;
    }
    cachedUpdateInfo = normalized;
    try {
      if (Services.ppmm && typeof Services.ppmm.broadcastAsyncMessage === "function") {
        Services.ppmm.broadcastAsyncMessage("LittleChrome:UpdateState", normalized);
      }
    } catch {}
  }

  async function checkForAppUpdate() {
    if (updateCheckInFlight) return cachedUpdateInfo;
    if (areAllBrowserWindowsMinimized()) return cachedUpdateInfo;
    updateCheckInFlight = true;
    try {
      const resp = await fetch(`${LC_SERVER_ORIGIN}/api/system/update/check`, {
        cache: "no-store",
      });
      if (resp.ok) {
        const data = await resp.json().catch(() => null);
        if (data && typeof data === "object") {
          broadcastUpdateState(data);
        }
      }
    } catch {}
    finally {
      updateCheckInFlight = false;
      startupUpdateCheckDone = true;
    }
    return cachedUpdateInfo;
  }

  async function startAppUpdateInstall() {
    if (updateInstallPolling) return;
    updateInstallPolling = true;
    broadcastUpdateState({
      ...(cachedUpdateInfo || {}),
      update_available: true,
      status: "downloading",
      progress_pct: 0,
    });
    try {
      const resp = await fetch(`${LC_SERVER_ORIGIN}/api/system/update/install`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: "{}",
      });
      if (!resp.ok) {
        const errData = await resp.json().catch(() => ({}));
        broadcastUpdateState({
          ...(cachedUpdateInfo || {}),
          update_available: true,
          status: "error",
          progress_pct: 0,
          error: errData.error || errData.message || `HTTP ${resp.status}`,
        });
        return;
      }
      const initData = await resp.json().catch(() => null);
      if (initData && typeof initData === "object") {
        broadcastUpdateState({
          ...(cachedUpdateInfo || {}),
          ...initData,
          update_available: true,
        });
      }
      const initPhase = String(
        cachedUpdateInfo?.status || cachedUpdateInfo?.state || "downloading"
      ).toLowerCase();
      if (
        initPhase === "error" ||
        initPhase === "idle" ||
        initPhase === "done" ||
        initPhase === "installed"
      ) {
        return;
      }
      let seenInstalling =
        initPhase === "installing" ||
        initPhase === "verifying" ||
        initPhase === "restarting";
      let consecutiveFetchFailures = 0;
      let finishedCleanly = false;
      for (let i = 0; i < 600; i++) {
        await sleepMs(500);
        try {
          const stResp = await fetch(`${LC_SERVER_ORIGIN}/api/system/update/status`, {
            cache: "no-store",
          });
          if (!stResp.ok) {
            consecutiveFetchFailures++;
          } else {
            const st = await stResp.json().catch(() => null);
            if (!st || typeof st !== "object") {
              consecutiveFetchFailures++;
            } else {
              consecutiveFetchFailures = 0;
              broadcastUpdateState({
                ...(cachedUpdateInfo || {}),
                ...st,
                update_available: true,
              });
              const phase = String(st.status || st.state || "").toLowerCase();
              if (
                phase === "installing" ||
                phase === "verifying" ||
                phase === "restarting"
              ) {
                seenInstalling = true;
              }
              if (
                phase === "error" ||
                phase === "idle" ||
                phase === "done" ||
                phase === "installed"
              ) {
                finishedCleanly = true;
                break;
              }
              continue;
            }
          }
        } catch {
          consecutiveFetchFailures++;
        }

        if (seenInstalling) {
          if (consecutiveFetchFailures >= 30) {
            broadcastUpdateState({
              ...(cachedUpdateInfo || {}),
              update_available: true,
              status: "error",
              progress_pct: 0,
              error: "Установщик не завершил обновление вовремя — попробуйте снова",
            });
            finishedCleanly = true;
            break;
          }
        } else if (consecutiveFetchFailures >= 3) {
          broadcastUpdateState({
            ...(cachedUpdateInfo || {}),
            update_available: true,
            status: "error",
            progress_pct: 0,
            error: "Потеряна связь со службой обновлений",
          });
          finishedCleanly = true;
          break;
        }
      }
      if (!finishedCleanly) {
        broadcastUpdateState({
          ...(cachedUpdateInfo || {}),
          update_available: true,
          status: "error",
          progress_pct: 0,
          error: "Превышено время ожидания обновления",
        });
      }
    } catch (e) {
      broadcastUpdateState({
        ...(cachedUpdateInfo || {}),
        update_available: true,
        status: "error",
        progress_pct: 0,
        error: String(e?.message || e || "Не удалось запустить обновление"),
      });
    } finally {
      updateInstallPolling = false;
    }
  }

  try {
    if (Services.ppmm && typeof Services.ppmm.addMessageListener === "function") {
      Services.ppmm.addMessageListener("LittleChrome:GetUpdateState", (msg) => {
        if (cachedUpdateInfo) {
          try {
            if (msg?.target && typeof msg.target.sendAsyncMessage === "function") {
              msg.target.sendAsyncMessage("LittleChrome:UpdateState", cachedUpdateInfo);
            } else {
              Services.ppmm.broadcastAsyncMessage("LittleChrome:UpdateState", cachedUpdateInfo);
            }
          } catch {}
        } else if (startupUpdateCheckDone && !updateCheckInFlight) {
          checkForAppUpdate();
        }
      });
      Services.ppmm.addMessageListener("LittleChrome:StartUpdate", () => {
        startAppUpdateInstall();
      });
    }
  } catch {}

  try {
    const updTimer = Cc["@mozilla.org/timer;1"].createInstance(Ci.nsITimer);
    globalThis.__lcUpdateCheckTimer = updTimer;
    updTimer.initWithCallback(
      () => {
        delete globalThis.__lcUpdateCheckTimer;
        checkForAppUpdate();
      },
      90000,
      Ci.nsITimer.TYPE_ONE_SHOT
    );
  } catch {}

  // ==================== 2. РЕБРЕНДИНГ ВСЕХ НАСТРОЕК, МЕНЮ И SHADOW DOM ====================
  const BRAND_DETECT_RE = /firefox|developer\s+edition|devedition|mozilla|aurora/i;
  const BRAND_PRESERVE_RE = /https?:\/\/\S+|firefox\.exe|addons\.mozilla\.org|mozilla\.org/gi;
  const BRAND_RE =
    /\b(?:Mozilla\s+Firefox(?:\s+Developer\s+Edition|\s+Nightly|\s+Developer|\s+Aurora)?|Firefox\s+Developer\s+Edition|Firefox\s+Nightly|Firefox\s+Develope(?:r)?|Firefox\s+Aurora|Firefox\s+Labs|Developer\s+Edition|DevEdition|Firefox|Mozilla(?!\.(?:org|com|net)\b))\b/gi;

  function replaceBrandText(str) {
    if (!str || typeof str !== "string") return str;
    if (!BRAND_DETECT_RE.test(str)) return str;
    const saved = [];
    const masked = str.replace(BRAND_PRESERVE_RE, (m) => {
      const idx = saved.push(m) - 1;
      return `\u0000LCKEEP${idx}\u0000`;
    });
    let out = masked.replace(BRAND_RE, BRAND_NAME);
    if (saved.length > 0) {
      out = out.replace(/\u0000LCKEEP(\d+)\u0000/g, (_, i) => saved[Number(i)]);
    }
    return out;
  }

  let activeCustomIconId = "default";
  let activeCustomIconLabel = "По умолчанию (LittleChrome)";
  let activeCustomIconDataUrl = "";
  let registeredHomeIconSheetUri = null;

  function getActiveBrandIconUrl() {
    return activeCustomIconDataUrl || LC_ICON_SVG;
  }

  function syncHomeIconUserSheet() {
    try {
      const sss = Cc["@mozilla.org/content/style-sheet-service;1"].getService(
        Ci.nsIStyleSheetService
      );
      if (!sss) return;
      const sheetType = sss.USER_SHEET;
      if (registeredHomeIconSheetUri) {
        try {
          if (sss.sheetRegistered(registeredHomeIconSheetUri, sheetType)) {
            sss.unregisterSheet(registeredHomeIconSheetUri, sheetType);
          }
        } catch {}
        registeredHomeIconSheetUri = null;
      }
      if (activeCustomIconId && activeCustomIconId !== "default" && activeCustomIconDataUrl) {
        const safeUrl = String(activeCustomIconDataUrl).replace(/["\\\r\n]/g, "");
        if (safeUrl.startsWith("data:image/")) {
          const css =
            `@-moz-document url("about:home"), url("about:newtab") {\n` +
            `  :root {\n` +
            `    --lc-brand-icon-url: url("${safeUrl}") !important;\n` +
            `  }\n` +
            `  html body .logo-and-wordmark .logo,\n` +
            `  html body .nova-enabled .logo-and-wordmark .logo,\n` +
            `  html body .nova-enabled .content .logo-and-wordmark .logo {\n` +
            `    background-image: url("${safeUrl}") !important;\n` +
            `    filter: none !important;\n` +
            `  }\n` +
            `}\n`;
          const uri = Services.io.newURI("data:text/css;charset=utf-8," + encodeURIComponent(css));
          sss.loadAndRegisterSheet(uri, sheetType);
          registeredHomeIconSheetUri = uri;
        }
      }
    } catch {}
  }

  function syncAllBrandIconsEverywhere() {
    syncHomeIconUserSheet();
    try {
      for (const bw of Services.wm.getEnumerator("navigator:browser")) {
        if (!bw || bw.closed) continue;
        syncBrandIconCssOnDoc(bw.document);
        for (const t of bw.gBrowser?.tabs || []) {
          const cdoc = t.linkedBrowser?.contentDocument;
          if (!cdoc) continue;
          const u = String(cdoc.documentURI || "");
          if (u.startsWith("about:home") || u.startsWith("about:newtab")) {
            syncBrandIconCssOnDoc(cdoc);
          } else if (u.startsWith("about:preferences")) {
            syncBrandIconCssOnDoc(cdoc);
            syncBrowserIconPrefsUI(cdoc);
          }
        }
      }
    } catch {}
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

  const TEXT_ATTR_SET = new Set([
    "label",
    "value",
    "tooltiptext",
    "title",
    "aria-label",
    "placeholder",
    "alt",
    "heading",
    "description",
  ]);
  const IMG_ATTR_SET = new Set(["src", "image", "iconsrc", "imagesrc"]);
  const PROTECTED_ADDON_SELECTOR = "addon-card, .addon-card, .addon-name, .addon-description";
  const rebrandedElements = new WeakSet();

  function isProtectedAddonNode(node) {
    if (!node) return false;
    try {
      const doc = node.ownerDocument || (node.nodeType === 9 ? node : null);
      const uri = String(doc?.documentURI || "");
      if (!uri.startsWith("about:addons")) return false;
      const el = node.nodeType === 1 ? node : node.parentElement;
      if (el && el.closest && el.closest(PROTECTED_ADDON_SELECTOR)) {
        return true;
      }
      const root = node.getRootNode ? node.getRootNode() : null;
      if (
        root &&
        root.host &&
        root.host.closest &&
        root.host.closest(PROTECTED_ADDON_SELECTOR)
      ) {
        return true;
      }
    } catch {}
    return false;
  }

  function rebrandElement(el, forceAttr = false) {
    if (!el || el.nodeType !== 1) return;
    if (isProtectedAddonNode(el)) return;

    if (!forceAttr && rebrandedElements.has(el)) {
      if (el.shadowRoot && !rebrandedElements.has(el.shadowRoot)) {
        rebrandSubtree(el.shadowRoot);
      }
      return;
    }

    if (el.hasAttributes && el.hasAttributes()) {
      const activeIcon = getActiveBrandIconUrl();
      const docUri = String(el.ownerDocument?.documentURI || "");
      const skipDataImgForCsp =
        activeIcon.startsWith("data:") &&
        (docUri.startsWith("about:home") ||
          docUri.startsWith("about:newtab") ||
          docUri.startsWith("chrome://browser/content/spotlight.html"));
      let setImageDisplay = false;
      const attrs = el.attributes;
      for (let i = 0; i < attrs.length; i++) {
        const attr = attrs[i];
        const name = attr.name;
        if (TEXT_ATTR_SET.has(name)) {
          const cur = attr.value;
          const next = replaceBrandText(cur);
          if (next !== cur) {
            el.setAttribute(name, next);
          }
        } else if (!skipDataImgForCsp && IMG_ATTR_SET.has(name)) {
          const v = attr.value;
          if (isBrandIconUrl(v)) {
            el.setAttribute(name, activeIcon);
            if (name === "imagesrc") {
              setImageDisplay = true;
              try { el.imageSrc = activeIcon; } catch {}
            } else if (name === "iconsrc") {
              try { el.iconSrc = activeIcon; } catch {}
            }
          }
        }
      }
      if (setImageDisplay) {
        el.setAttribute("imagedisplay", "contain");
      }
    }

    if (
      el.localName?.includes("-") ||
      el.namespaceURI === "http://www.mozilla.org/keymaster/gatekeeper/there.is.only.xul"
    ) {
      for (const prop of ["label", "heading", "description"]) {
        try {
          if (typeof el[prop] === "string" && BRAND_DETECT_RE.test(el[prop])) {
            const next = replaceBrandText(el[prop]);
            if (next !== el[prop]) el[prop] = next;
          }
        } catch {}
      }
    }

    rebrandedElements.add(el);

    if (el.shadowRoot && !rebrandedElements.has(el.shadowRoot)) {
      rebrandSubtree(el.shadowRoot);
    }
  }

  function rebrandSubtree(root) {
    if (!root) return;
    try {
      if (isProtectedAddonNode(root)) return;
      if (root.nodeType === 11) {
        if (root.host && isProtectedAddonNode(root.host)) return;
        if (root.childNodes && root.childNodes.length > 0) {
          rebrandedElements.add(root);
        }
      } else if (root.nodeType === 1) {
        rebrandElement(root);
      }
      const doc = root.ownerDocument || (root.nodeType === 9 ? root : root);
      const isAddonsDoc = String(doc?.documentURI || "").startsWith("about:addons");
      const filter = isAddonsDoc
        ? {
            acceptNode(node) {
              if (node.nodeType === 1 && node.matches && node.matches(PROTECTED_ADDON_SELECTOR)) {
                return 2; // NodeFilter.FILTER_REJECT
              }
              return 1; // NodeFilter.FILTER_ACCEPT
            },
          }
        : null;
      const walker = doc.createTreeWalker(root, 0x1 | 0x4, filter);
      let node;
      while ((node = walker.nextNode())) {
        if (node.nodeType === 3) {
          if (isAddonsDoc && isProtectedAddonNode(node)) continue;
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
    const isPrefsPage = uri.startsWith("about:preferences") || uri.startsWith("about:settings");
    const isHomePage = uri.startsWith("about:home") || uri.startsWith("about:newtab");

    const runFull = () => {
      if (isBrowserChrome && isTabDragActive(win)) {
        return;
      }
      if (doc.title && BRAND_DETECT_RE.test(doc.title)) {
        doc.title = replaceBrandText(doc.title);
      }
      if (doc.documentElement) {
        rebrandSubtree(doc.documentElement);
      }
    };

    const rebrandPrefsShadowHosts = (targetDoc) => {
      try {
        for (const host of targetDoc.querySelectorAll(
          "update-state, update-information, moz-page-header, moz-box-button, #updateDeck, #updateBox"
        )) {
          rebrandSubtree(host);
        }
      } catch {}
    };

    const timerWin = () => Services.wm.getMostRecentWindow("navigator:browser") || win;
    const scheduleChrome = (fn, ms) => {
      const tw = timerWin();
      return tw ? tw.setTimeout(() => { if (!win || !win.closed) fn(); }, ms) : null;
    };

    let chromeInitialFullDone = !isBrowserChrome || !win;
    let startChromeObserver = null;
    if (isBrowserChrome) {
      // Синхронно переименовываем заголовок окна на 0 мс (мгновенный брендинг LittleChrome),
      // а тяжёлый проход rebrandSubtree и запуск MutationObserver откладываем на 150 мс ради холодного старта.
      if (doc.title && BRAND_DETECT_RE.test(doc.title)) {
        doc.title = replaceBrandText(doc.title);
      }
      if (win) {
        win.setTimeout(() => {
          runFull();
          chromeInitialFullDone = true;
          if (typeof startChromeObserver === "function") {
            startChromeObserver();
          }
        }, 220);
      }
    } else if (isHomePage) {
      const deferHomeRebrand = () => {
        if (doc.title && BRAND_DETECT_RE.test(doc.title)) {
          doc.title = replaceBrandText(doc.title);
        }
        if (win && typeof win.requestIdleCallback === "function") {
          win.requestIdleCallback(() => { if (!win.closed) runFull(); }, { timeout: 600 });
        } else {
          scheduleChrome(runFull, 350);
        }
      };
      if (doc.title && BRAND_DETECT_RE.test(doc.title)) {
        doc.title = replaceBrandText(doc.title);
      }
      if (doc.readyState === "loading") {
        doc.addEventListener("DOMContentLoaded", deferHomeRebrand, { once: true });
      } else {
        deferHomeRebrand();
      }
    } else if (isPrefsPage) {
      // Для about:preferences не блокируем DOMContentLoaded полным TreeWalker по всему DOM:
      // синхронно правим заголовок вкладки, а полный ребрендинг откладываем в requestIdleCallback.
      const deferPrefsFullRebrand = () => {
        if (doc.title && BRAND_DETECT_RE.test(doc.title)) {
          doc.title = replaceBrandText(doc.title);
        }
        if (win && typeof win.requestIdleCallback === "function") {
          win.requestIdleCallback(() => { if (!win.closed) runFull(); }, { timeout: 700 });
        } else {
          scheduleChrome(runFull, 450);
        }
      };
      if (doc.title && BRAND_DETECT_RE.test(doc.title)) {
        doc.title = replaceBrandText(doc.title);
      }
      if (doc.readyState === "loading") {
        doc.addEventListener("DOMContentLoaded", deferPrefsFullRebrand, { once: true });
      } else {
        deferPrefsFullRebrand();
      }
    } else if (doc.readyState === "loading") {
      doc.addEventListener("DOMContentLoaded", runFull, { once: true });
    } else {
      runFull();
    }

    // Инъекция нативных настроек LittleChrome в about:preferences + фильтрация поиска в инкогнито + статус браузера по умолчанию
    if (isPrefsPage) {
      hookPrefsShellService(win);
      const mountPrefs = () => {
        ensureLittleChromeSearchEnginesLazy();
        hookPrefsShellService(win);
        redirectLegacyGeneralPrefsHash(doc);
        injectAutoCleanPrefsUI(doc);
        filterPrivateSearchDropdown(doc);
        syncDefaultBrowserPrefsUI(doc);
        syncBrowserIconPrefsUI(doc);
        rebrandPrefsShadowHosts(doc);
      };
      if (doc.readyState === "loading") {
        doc.addEventListener("DOMContentLoaded", mountPrefs, { once: true });
      } else {
        mountPrefs();
      }
      if (win) {
        // Используем таймер главного chrome-окна (не подвержен 5с троттлингу фоновых вкладок addTab!)
        scheduleChrome(mountPrefs, 220);
        // Единственный лёгкий инкрементальный наблюдатель для about:preferences:
        // НИКОГДА не делает полный TreeWalker по всему DOM и не вызывает syncDefaultBrowserPrefsUI/HTTP на каждую мутацию!
        const pendingPrefsNodes = new Set();
        const pendingPrefsAttrNodes = new Set();
        let prefsSyncTimer = null;
        let prefsMutating = false;
        let prefsObs = null;
        const flushPrefsIncremental = () => {
          prefsSyncTimer = null;
          if (win.closed || prefsMutating) return;
          prefsMutating = true;
          try {
            if (doc.title && BRAND_DETECT_RE.test(doc.title)) {
              doc.title = replaceBrandText(doc.title);
            }
            let budget = 80;
            for (const n of Array.from(pendingPrefsAttrNodes)) {
              pendingPrefsAttrNodes.delete(n);
              if (--budget < 0) break;
              if (!n || !n.isConnected) continue;
              if (n.nodeType === 1) {
                rebrandElement(n, true);
              }
            }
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
            rebrandPrefsShadowHosts(doc);
            redirectLegacyGeneralPrefsHash(doc);
            applyDefaultBrowserDomState(doc);
            syncBrowserIconPrefsUI(doc);
          } finally {
            try { prefsObs?.takeRecords(); } catch {}
            prefsMutating = false;
          }
          if ((pendingPrefsNodes.size > 0 || pendingPrefsAttrNodes.size > 0) && !prefsSyncTimer) {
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
                } else if (
                  a === "label" ||
                  a === "value" ||
                  a === "title" ||
                  a === "tooltiptext" ||
                  a === "heading" ||
                  a === "description"
                ) {
                  const v = rec.target.getAttribute ? rec.target.getAttribute(a) : "";
                  if (v && BRAND_DETECT_RE.test(v)) {
                    if (pendingPrefsAttrNodes.size < 250) pendingPrefsAttrNodes.add(rec.target);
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
              attributeFilter: [
                "hidden",
                "current-view",
                "selected",
                "label",
                "value",
                "title",
                "tooltiptext",
                "heading",
                "description",
              ],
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
      }
      applyBrowserThemeToDoc(doc, getActiveBrowserTheme());
      // Для about:preferences не вешаем второй тяжёлый full-DOM MutationObserver ниже!
      return;
    }
    if (uri.startsWith("about:home") || uri.startsWith("about:newtab")) {
      applyBrowserThemeToDoc(doc, getActiveBrowserTheme());
    }

    if (win && !isBrowserChrome && !isHomePage) {
      win.setTimeout(runFull, 300);
    }

    // Для главного окна browser.xhtml НЕ вешаем постоянный subtree/attribute MutationObserver:
    // начальный runFull() выполняется на старте, а ленивые нативные меню/панели ребрендятся
    // по событиям popupshowing / ViewShowing (нулевой CPU при движении мыши, прокрутке и вводе).
    if (isBrowserChrome) {
      if (win) {
        const rebrandedStaticPopups = new WeakSet();
        const DYNAMIC_POPUP_IDS = new Set([
          "contentAreaContextMenu",
          "tabContextMenu",
          "placesContext",
          "BMB_bookmarksPopup",
          "appMenu-popup",
          "appMenu-multiView",
          "toolbar-context-menu",
        ]);
        const onChromeLazyShow = (ev) => {
          const target = ev?.target;
          if (!target || target.nodeType !== 1) return;
          const id = target.id || "";
          if (
            id === "autoscroller" ||
            id === "tab-preview-panel" ||
            id === "lc-memory-saver-btn" ||
            id === "appMenu-lc-memory-button" ||
            id === "appMenu-lc-translate-button" ||
            target.localName === "tooltip"
          ) {
            return;
          }
          const isDynamic =
            DYNAMIC_POPUP_IDS.has(id) ||
            id.startsWith("PanelUI-") ||
            id.startsWith("appMenu-") ||
            target.localName === "menupopup" ||
            target.localName === "panelview";
          if (!isDynamic) {
            if (rebrandedStaticPopups.has(target)) return;
            rebrandedStaticPopups.add(target);
          }
          queueMicrotask(() => {
            if (!win.closed && target.isConnected) {
              rebrandSubtree(target);
            }
          });
        };
        doc.addEventListener("popupshowing", onChromeLazyShow, false);
        doc.addEventListener("ViewShowing", onChromeLazyShow, false);
        win.addEventListener(
          "unload",
          () => {
            try { doc.removeEventListener("popupshowing", onChromeLazyShow, false); } catch {}
            try { doc.removeEventListener("ViewShowing", onChromeLazyShow, false); } catch {}
          },
          { once: true }
        );
      }
      return;
    }

    // Для about:home / about:newtab не держим вечный subtree MutationObserver (исключает рост ОЗУ на домашней вкладке!)
    if (uri.startsWith("about:home") || uri.startsWith("about:newtab")) {
      return;
    }

    const pendingNodes = new Set();
    const pendingAttrNodes = new Set();
    let flushTimer = null;
    let secObs = null;

    const flushSecondaryNodes = () => {
      flushTimer = null;
      if (!win || win.closed) return;
      if (doc.title && BRAND_DETECT_RE.test(doc.title)) {
        doc.title = replaceBrandText(doc.title);
      }
      let budget = 60;
      for (const n of Array.from(pendingAttrNodes)) {
        pendingAttrNodes.delete(n);
        if (--budget < 0) break;
        if (!n || !n.isConnected || isProtectedAddonNode(n)) continue;
        if (n.nodeType === 1) {
          rebrandElement(n, true);
        }
      }
      for (const n of Array.from(pendingNodes)) {
        pendingNodes.delete(n);
        if (--budget < 0) break;
        if (!n || !n.isConnected || isProtectedAddonNode(n)) continue;
        if (n.nodeType === 3) {
          const cur = n.nodeValue;
          const next = replaceBrandText(cur);
          if (next !== cur) n.nodeValue = next;
        } else if (n.nodeType === 1) {
          rebrandSubtree(n);
        }
      }
      if ((pendingNodes.size > 0 || pendingAttrNodes.size > 0) && !flushTimer && win && !win.closed) {
        flushTimer = win.setTimeout(flushSecondaryNodes, 180);
      }
    };

    const scheduleSecondaryFlush = () => {
      if (flushTimer || !win || win.closed) return;
      flushTimer = win.setTimeout(flushSecondaryFlush, 220);
    };

    try {
      secObs = new (win ? win.MutationObserver : MutationObserver)((records) => {
        if (!win || win.closed) return;
        let relevant = false;
        for (const rec of records) {
          if (rec.type === "attributes" && rec.target) {
            if (isProtectedAddonNode(rec.target)) continue;
            const attrVal =
              rec.attributeName && rec.target.getAttribute
                ? rec.target.getAttribute(rec.attributeName)
                : "";
            if (
              attrVal &&
              (BRAND_DETECT_RE.test(attrVal) ||
                ((rec.attributeName === "src" || rec.attributeName === "image") &&
                  isBrandIconUrl(attrVal)))
            ) {
              if (pendingAttrNodes.size < 250) pendingAttrNodes.add(rec.target);
              relevant = true;
            }
          } else if (rec.type === "childList") {
            for (const added of rec.addedNodes) {
              if (!added || isProtectedAddonNode(added)) continue;
              if (added.nodeType === 1 || added.nodeType === 3) {
                if (pendingNodes.size < 250) pendingNodes.add(added);
                relevant = true;
              }
            }
          }
        }
        if (relevant) scheduleSecondaryFlush();
      });
      if (doc.documentElement) {
        secObs.observe(doc.documentElement, {
          childList: true,
          subtree: true,
          attributes: true,
          attributeFilter: ["label", "value", "src", "image", "title", "tooltiptext"],
        });
      }
      if (win) {
        win.addEventListener(
          "unload",
          () => {
            if (flushTimer) {
              try { win.clearTimeout(flushTimer); } catch {}
              flushTimer = null;
            }
            try { secObs?.disconnect(); } catch {}
          },
          { once: true }
        );
      }
    } catch {}
  }

  // ==================== 3. ПРОЦЕССЫ И ОЗУ (ChromeUtils.requestProcInfo) ====================
  let cachedProcInfo = null;
  let cachedProcTime = 0;
  let pendingProcPromise = null;

  async function getCachedProcInfo(force = false) {
    const now = Date.now();
    if (!force && cachedProcInfo && now - cachedProcTime < 4000) {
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
      if (typeof pid !== "number" || !Number.isInteger(pid) || pid <= 0 || pid === getParentOsPid()) {
        return null;
      }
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

  let cachedAlwaysActiveSites = null;

  function getAlwaysActiveSites() {
    if (cachedAlwaysActiveSites !== null) {
      return cachedAlwaysActiveSites;
    }
    try {
      const raw = Services.prefs.getStringPref(PREF_ALWAYS_ACTIVE_SITES, "[]");
      const arr = JSON.parse(raw);
      if (Array.isArray(arr)) {
        cachedAlwaysActiveSites = Array.from(new Set(arr.map(normalizeSiteHost).filter(Boolean)));
        return cachedAlwaysActiveSites;
      }
    } catch {}
    cachedAlwaysActiveSites = [];
    return cachedAlwaysActiveSites;
  }

  function saveAlwaysActiveSites(list) {
    const clean = Array.from(new Set((list || []).map(normalizeSiteHost).filter(Boolean)));
    cachedAlwaysActiveSites = clean;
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
      if (!tab.hasAttribute("lc-always-active")) {
        tab.setAttribute("lc-always-active", "true");
      }
      if (tab.hasAttribute("lc-soft-frozen")) {
        wakeSoftFrozenTab(tab);
      }
    } else if (tab.hasAttribute("lc-always-active")) {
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
      if (img === LC_ICON_SVG) return;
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
      if (uri.startsWith(LC_SERVER_ORIGIN) || uri.startsWith("http://127.0.0.1:8765")) return false;
      if (uri === "about:blank" || uri === "about:newtab" || uri === "about:home") return false;
    } catch {}
    return true;
  }

  function isTabStage2DiscardEligible(tab) {
    if (!tab || tab.selected || tab.pinned || tab.closing) return false;
    if (tab.soundPlaying || tab.hasAttribute("soundplaying")) return false;
    if (tab.hasAttribute("pending") || !tab.linkedPanel) return false;
    if (isTabAlwaysActive(tab)) return false;
    try {
      const ownerWin = tab.ownerGlobal;
      if (!ownerWin || ownerWin.closed || ownerWin.windowState === ownerWin.STATE_MINIMIZED) {
        return false;
      }
      if (areAllBrowserWindowsMinimized()) return false;
      const uri = tab.linkedBrowser?.currentURI?.spec || "";
      if (!/^https?:\/\//i.test(uri)) return false;
      if (/^https?:\/\/(localhost|127\.0\.0\.1|\[::1\])(?::|\/|$)/i.test(uri)) return false;
      return true;
    } catch {
      return false;
    }
  }

  // Мягкая заморозка вкладки БЕЗ перезагрузки страницы и потери несохранённых данных:
  // переводит docShell вкладки в неактивное состояние и освобождает WebRender-слои (`preserveLayers(false)`),
  // благодаря чему сохраняются DOM, формы, лёгкое TCP/WebSocket соединение и мгновенное переключение обратно!
  async function softFreezeTab(win, tab, procInfoOverride = null, skipStats = false) {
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
        try { br.preserveLayers?.(false); } catch {}
      }
      tab.setAttribute("lc-soft-frozen", "true");
      tab.setAttribute("lc-sleeping", "true");
      if (!skipStats && win.windowState !== win.STATE_MINIMIZED) {
        getSingleTabEstimatedBytes(win, tab, procInfoOverride)
          .then((savedBytes) => {
            if (savedBytes > 0 && tab.hasAttribute("lc-soft-frozen")) {
              tab.__lcSavedRamBytes = savedBytes;
            }
          })
          .catch(() => {});
      }
      return true;
    } catch {
      return false;
    }
  }

  function wakeSoftFrozenTab(tab) {
    if (!tab) return;
    if (
      !tab.hasAttribute("lc-soft-frozen") &&
      !tab.hasAttribute("lc-sleeping") &&
      !tab.hasAttribute("lc-min-deactivated")
    ) {
      return;
    }
    try {
      const br = tab.linkedBrowser;
      if (br) {
        try { br.docShellIsActive = true; } catch {}
      }
    } catch {}
    tab.removeAttribute("lc-soft-frozen");
    tab.removeAttribute("lc-sleeping");
    tab.removeAttribute("lc-min-deactivated");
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

    // Фоллбэк: ChromeUtils.requestProcInfo(), только если Rust-движок недоступен и нет активного звука
    if (hasAnyAudibleTab()) return 0;
    const info = procInfo || (await getCachedProcInfo());
    if (!info || pid === info.pid) return 0;
    const child = (info.children || []).find((c) => c.pid === pid);
    if (!child || typeof child.memory !== "number") return 0;
    return shared > 1 ? Math.round(child.memory / shared) : child.memory;
  }

  async function discardTabWithStats(win, tab, procInfoOverride = null, skipStats = false, opts = {}) {
    if (!tab || !win?.gBrowser || typeof win.gBrowser.discardBrowser !== "function") {
      return false;
    }
    // Никогда не выгружаем вкладки при свёрнутом окне, а также активные, звуковые, закреплённые и alwaysActive
    if (
      win.windowState === win.STATE_MINIMIZED ||
      areAllBrowserWindowsMinimized() ||
      tab.pinned ||
      tab.closing ||
      tab.soundPlaying ||
      tab.hasAttribute("soundplaying") ||
      isTabAlwaysActive(tab)
    ) {
      return false;
    }
    if (tab.selected) {
      if (!opts?.allowSwitchSelected) {
        return false;
      }
      // Если пользователь вручную выгрузил активную вкладку — переключаемся на соседнюю
      const other = Array.from(win.gBrowser.tabs).find((t) => t !== tab && !t.closing);
      if (!other) return false;
      win.gBrowser.selectedTab = other;
    }
    if (!skipStats && win.windowState !== win.STATE_MINIMIZED) {
      const savedBytes = await getSingleTabEstimatedBytes(win, tab, procInfoOverride);
      if (savedBytes > 0) {
        tab.__lcSavedRamBytes = savedBytes;
      }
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
      // чтобы картинки и тайлы карт оставались в памяти; сбрасываем только кучу JS/Gecko (`heap-minimize`).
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

  const MINIMIZE_MEMORY_COOLDOWN_MS = 45000;
  let lastMinimizeMemoryUsageAt = 0;
  let minimizeMemoryUsageInFlight = false;

  function isAnyTabDragActive() {
    try {
      for (const bw of Services.wm.getEnumerator("navigator:browser")) {
        if (bw && !bw.closed && isTabDragActive(bw)) return true;
      }
    } catch {}
    return false;
  }

  async function minimizeMemoryUsageSafe(reason = "manual") {
    if (minimizeMemoryUsageInFlight) return false;
    if (
      areAllBrowserWindowsMinimized() &&
      reason !== "manual" &&
      reason !== "tray_minimize"
    ) {
      return false;
    }
    const now = Date.now();
    if (now - lastMinimizeMemoryUsageAt < MINIMIZE_MEMORY_COOLDOWN_MS) {
      return false;
    }
    if (
      hasAnyAudibleTab() ||
      isAnyActiveVideo() ||
      isAnyTabDragActive() ||
      isAnyBrowserWindowLoading()
    ) {
      return false;
    }
    let memMgr = null;
    try {
      memMgr = Cc["@mozilla.org/memory-reporter-manager;1"].getService(Ci.nsIMemoryReporterManager);
    } catch {}
    if (!memMgr || typeof memMgr.minimizeMemoryUsage !== "function") {
      return false;
    }
    minimizeMemoryUsageInFlight = true;
    lastMinimizeMemoryUsageAt = now;
    try {
      return await new Promise((resolve) => {
        let settled = false;
        let safetyTimer = null;
        const finish = (ok) => {
          if (settled) return;
          settled = true;
          if (safetyTimer) {
            try { safetyTimer.cancel(); } catch {}
            safetyTimer = null;
          }
          lastMinimizeMemoryUsageAt = Date.now();
          resolve(ok);
        };
        try {
          safetyTimer = Cc["@mozilla.org/timer;1"].createInstance(Ci.nsITimer);
          safetyTimer.initWithCallback(() => finish(true), 4000, Ci.nsITimer.TYPE_ONE_SHOT);
        } catch {}
        try {
          memMgr.minimizeMemoryUsage(() => finish(true));
        } catch {
          finish(false);
        }
      });
    } finally {
      minimizeMemoryUsageInFlight = false;
    }
  }

  // ==================== ТЕМА ВСЕГО БРАУЗЕРА + ЦВЕТ АДРЕСНОЙ СТРОКИ (LIVE PUSH) ====================
  const PREF_BROWSER_THEME = "littlechrome.theme.mode";
  const PREF_DNS_PROVIDER = "littlechrome.dns.provider";
  const PREF_DNS_INITIALIZED = "littlechrome.dns.initialized";
  const PREF_DNS_USER_SELECTED = "littlechrome.dns.userSelected";
  const PREF_DNS_SYSTEM_DEFAULT_V2 = "littlechrome.dns.systemDefaultV2";
  const DNS_PROVIDERS = {
    system: { label: "Системный DNS (как в Chrome, по умолчанию)", mode: 5, uri: "", bootstrap: "" },
    cloudflare: { label: "Cloudflare (1.1.1.1)", mode: 2, uri: "https://mozilla.cloudflare-dns.com/dns-query", bootstrap: "1.1.1.1" },
    google: { label: "Google (8.8.8.8)", mode: 2, uri: "https://dns.google/dns-query", bootstrap: "8.8.8.8" },
    opendns: { label: "OpenDNS (208.67.222.222)", mode: 2, uri: "https://doh.opendns.com/dns-query", bootstrap: "208.67.222.222" },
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
    "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIzMiIgaGVpZ2h0PSIzMiIgdmlld0JveD0iMCAwIDMyIDMyIj48Y2lyY2xlIGN4PSIxNiIgY3k9IjE2IiByPSIxNSIgZmlsbD0iIzdENDY5OCIvPjxjaXJjbGUgY3g9IjE2IiBjeT0iMTYiIHI9IjExIiBmaWxsPSJub25lIiBzdHJva2U9IiNGRkZGRkYiIHN0cm9rZS13aWR0aD0iMiIgc3Ryb2tlLWRhc2hhcnJheT0iMTcuMyAxNy4zIiB0cmFuc2Zvcm09InJvdGF0ZSgtOTAgMTYgMTYpIi8+PGNpcmNsZSBjeD0iMTYiIGN5PSIxNiIgcj0iNyIgZmlsbD0ibm9uZSIgc3Ryb2tlPSIjRkZGRkZGIiBzdHJva2Utd2lkdGg9IjIiIHN0cm9rZS1kYXNoYXJyYXk9IjExIDExIiB0cmFuc2Zvcm09InJvdGF0ZSgtOTAgMTYgMTYpIi8+PGNpcmNsZSBjeD0iMTYiIGN5PSIxNiIgcj0iMyIgZmlsbD0iI0ZGRkZGRiIvPjwvc3ZnPg==";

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
        const active = hasExplicitMode || hasExplicitProvider ? getActiveDnsProvider() : "system";
        applyDnsProvider(active, false);
        Services.prefs.setBoolPref(PREF_DNS_SYSTEM_DEFAULT_V2, true);
      } else if (!Services.prefs.getBoolPref(PREF_DNS_SYSTEM_DEFAULT_V2, false)) {
        // Однократная миграция профилей с автонавязанного Cloudflare DoH на системный DNS (как в Chrome):
        // устраняет задержки и зависания сайтов через VPN/TUN, сохраняя явный выбор пользователя в настройках.
        const userPicked = Services.prefs.getBoolPref(PREF_DNS_USER_SELECTED, false);
        const curProvider = getActiveDnsProvider();
        if (!userPicked && curProvider === "cloudflare") {
          applyDnsProvider("system", false);
        }
        Services.prefs.setBoolPref(PREF_DNS_SYSTEM_DEFAULT_V2, true);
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

  function isExternalThemeActive(doc) {
    try {
      const activeId = Services.prefs.getStringPref(
        "extensions.activeThemeID",
        "default-theme@mozilla.org"
      );
      if (activeId && activeId !== "default-theme@mozilla.org") {
        return true;
      }
      const root = doc?.documentElement;
      if (root && root.hasAttribute("lwtheme")) {
        const effId = root.getAttribute("theme-effective-id");
        if (effId && effId !== "default-theme@mozilla.org") {
          return true;
        }
      }
    } catch {}
    return false;
  }

  function applyBrowserThemeToDoc(doc, mode) {
    if (!doc || !doc.documentElement) return;
    const isExtTheme = isExternalThemeActive(doc);
    if (isExtTheme) {
      if (doc.documentElement.getAttribute("data-lc-external-theme") !== "true") {
        doc.documentElement.setAttribute("data-lc-external-theme", "true");
      }
    } else if (doc.documentElement.hasAttribute("data-lc-external-theme")) {
      doc.documentElement.removeAttribute("data-lc-external-theme");
    }
    if (!mode || mode === "system") {
      doc.documentElement.removeAttribute("data-lc-theme");
    } else {
      doc.documentElement.setAttribute("data-lc-theme", mode);
    }
    syncBrandIconCssOnDoc(doc);
  }

  function syncExternalThemeStateEverywhere() {
    try {
      const mode = getActiveBrowserTheme();
      let anyExternal = isExternalThemeActive(null);
      for (const bw of Services.wm.getEnumerator("navigator:browser")) {
        if (!bw || bw.closed || !bw.document) continue;
        if (isExternalThemeActive(bw.document)) anyExternal = true;
        applyBrowserThemeToDoc(bw.document, mode);
        try {
          for (const t of bw.gBrowser?.tabs || []) {
            const cdoc = t.linkedBrowser?.contentDocument;
            if (cdoc) applyBrowserThemeToDoc(cdoc, mode);
          }
        } catch {}
      }
      if (Services.ppmm?.initialProcessData) {
        Services.ppmm.initialProcessData.lcExternalThemeActive = anyExternal;
      }
      if (Services.ppmm && typeof Services.ppmm.broadcastAsyncMessage === "function") {
        Services.ppmm.broadcastAsyncMessage("LittleChrome:ExternalTheme", {
          active: anyExternal,
        });
      }
    } catch {}
  }

  try {
    Services.prefs.addObserver("extensions.activeThemeID", () => {
      Services.tm.dispatchToMainThread(syncExternalThemeStateEverywhere);
    });
    Services.obs.addObserver(
      {
        observe() {
          Services.tm.dispatchToMainThread(syncExternalThemeStateEverywhere);
        },
      },
      "lightweight-theme-styling-update"
    );
  } catch {}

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

  function applyDnsProvider(id, isUserAction = false) {
    const key = DNS_PROVIDERS[id] ? id : "system";
    const cfg = DNS_PROVIDERS[key];
    try {
      Services.prefs.setStringPref("doh-rollout.provider-list", DOH_PROVIDER_LIST_JSON);
      Services.prefs.setStringPref(PREF_DNS_PROVIDER, key);
      Services.prefs.setBoolPref(PREF_DNS_INITIALIZED, true);
      if (isUserAction) {
        Services.prefs.setBoolPref(PREF_DNS_USER_SELECTED, true);
      }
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
      const mode = Services.prefs.getIntPref("network.trr.mode", 5);
      if (mode === 5) return "system";
      const uri = Services.prefs.getStringPref("network.trr.uri", "").toLowerCase();
      if (uri.includes("dns.google")) return "google";
      if (uri.includes("opendns")) return "opendns";
      if (uri.includes("cloudflare")) return "cloudflare";
      if (mode === 0 && Services.prefs.prefHasUserValue("network.trr.mode")) return "system";
      const saved = Services.prefs.getStringPref(PREF_DNS_PROVIDER, "");
      if (saved && DNS_PROVIDERS[saved]) return saved;
    } catch {}
    return "system";
  }

  // ==================== ПОИСКОВЫЕ СИСТЕМЫ: TOR И ИНКОГНИТО ТОЛЬКО DDG/TOR ====================
  const PREF_SEARCH_ENGINES_VERSION = "littlechrome.searchEnginesVersion";
  const SEARCH_ENGINES_VERSION = 7;
  const TOR_SEARCH_URL = `${LC_SERVER_ORIGIN}/tor?q={searchTerms}`;
  let searchEnginesInitInFlight = null;
  let searchEnginesLazyDone = false;

  function ensureLittleChromeSearchEnginesLazy() {
    try {
      const curVer = Services.prefs.getIntPref(PREF_SEARCH_ENGINES_VERSION, 0);
      if (curVer >= SEARCH_ENGINES_VERSION) {
        searchEnginesLazyDone = true;
        return Promise.resolve(true);
      }
    } catch {}
    if (searchEnginesInitInFlight) return searchEnginesInitInFlight;
    if (searchEnginesLazyDone) return Promise.resolve(true);
    searchEnginesLazyDone = true;
    return configureLittleChromeSearchEngines(false).then((ok) => {
      if (!ok) searchEnginesLazyDone = false;
      return ok;
    });
  }

  async function configureLittleChromeSearchEngines(force = false) {
    if (!force && searchEnginesInitInFlight) {
      return searchEnginesInitInFlight;
    }
    const run = (async () => {
      try {
        // Если профиль уже мигрирован до актуальной версии (Tor добавлен, Yandex/Ahmia удалены),
        // НЕ вызываем ss.init() при каждом запуске — это полностью убирает 15-секундный всплеск Parent CPU/RAM!
        if (!force) {
          try {
            const curVer = Services.prefs.getIntPref(PREF_SEARCH_ENGINES_VERSION, 0);
            if (curVer >= SEARCH_ENGINES_VERSION) {
              return true;
            }
          } catch {}
        }

        const ss = getSearchService();
        if (!ss) return false;
        if (typeof ss.init === "function") {
          await ss.init();
        }

        Services.prefs.setBoolPref("browser.search.separatePrivateDefault", true);
        Services.prefs.setBoolPref("browser.search.separatePrivateDefault.enabled", true);
        Services.prefs.setBoolPref("browser.search.separatePrivateDefault.ui.enabled", true);
        Services.prefs.setIntPref("network.cookie.cookieBehavior.pbmode", 5);
        Services.prefs.setBoolPref("browser.privatebrowsing.forceMediaMemoryCache", true);

        const engines = await ss.getEngines();
        for (const eng of engines) {
          const name = String(eng.name || "").toLowerCase();
          const id = String(eng.identifier || eng.id || "").toLowerCase();
          if (
            name.includes("yandex") ||
            name.includes("яндекс") ||
            id.includes("yandex") ||
            name.includes("ahmia") ||
            id.includes("ahmia")
          ) {
            try { eng.hidden = true; } catch {}
            try { await ss.removeEngine(eng); } catch {}
          }
        }

        let freshEngines = await ss.getEngines();
        let torEngine = freshEngines.find((e) => String(e.name || "").toLowerCase() === "tor");
        if (torEngine) {
          // Мигрируем Tor на локальный Tor шлюз (поиск через сеть Tor)
          const oldSpec = String(torEngine.getSubmission?.("test")?.uri?.spec || "");
          if (!oldSpec.startsWith(`${LC_SERVER_ORIGIN}/tor`)) {
            try { await ss.removeEngine(torEngine); } catch {}
            torEngine = null;
          }
        }
        if (!torEngine) {
          try {
            if (typeof ss.addUserEngine === "function") {
              try {
                torEngine = await ss.addUserEngine({
                  name: "Tor",
                  url: TOR_SEARCH_URL,
                  alias: "@tor",
                  iconURL: TOR_ICON_SVG,
                });
              } catch {
                torEngine = await ss.addUserEngine({
                  name: "Tor",
                  url: TOR_SEARCH_URL,
                  alias: "@tor",
                });
              }
            } else if (typeof ss.addEngineWithDetails === "function") {
              torEngine = await ss.addEngineWithDetails("Tor", {
                template: TOR_SEARCH_URL,
                alias: "@tor",
                iconURL: TOR_ICON_SVG,
              });
            }
          } catch {}
        }
        if (torEngine) {
          try { torEngine.hidden = false; } catch {}
          try {
            if (typeof torEngine._setIcon === "function") {
              await torEngine._setIcon(TOR_ICON_SVG, { override: true });
            }
          } catch {
            try {
              if (typeof torEngine._setIcon === "function") {
                await torEngine._setIcon(TOR_ICON_SVG, true);
              }
            } catch {}
          }
          try {
            if (typeof torEngine._addIconToMap === "function") {
              torEngine._addIconToMap(TOR_ICON_SVG, 16, true);
              torEngine._addIconToMap(TOR_ICON_SVG, 32, true);
            }
          } catch {}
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
          if (!curDef || defName.includes("yandex") || defName.includes("яндекс") || defName.includes("ahmia")) {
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
    })();
    searchEnginesInitInFlight = run;
    try {
      return await run;
    } finally {
      if (searchEnginesInitInFlight === run) {
        searchEnginesInitInFlight = null;
      }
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

  const PANEL_ITEM_DEL_SHADOW_CSS = `
    :host {
      position: relative !important;
      display: block !important;
      width: 100% !important;
      box-sizing: border-box !important;
    }
    button[part="button"] {
      width: 100% !important;
      margin-inline: 0 !important;
      box-sizing: border-box !important;
      padding-inline-end: 36px !important;
      display: flex !important;
      align-items: center !important;
      justify-content: flex-start !important;
    }
    [part="label"] {
      flex: 1 1 auto !important;
      min-width: 0 !important;
      overflow: hidden !important;
      text-overflow: ellipsis !important;
    }
    .shortcut,
    [part="shortcut"] {
      position: static !important;
      flex: 0 0 auto !important;
      margin-inline-start: auto !important;
      margin-inline-end: 4px !important;
    }
    .lc-local-mode-del {
      position: absolute !important;
      right: 8px !important;
      top: 50% !important;
      transform: translateY(-50%) !important;
      width: 20px !important;
      height: 20px !important;
      border-radius: 50% !important;
      display: inline-flex !important;
      align-items: center !important;
      justify-content: center !important;
      font-size: 14px !important;
      line-height: 1 !important;
      color: currentColor !important;
      opacity: 0.65 !important;
      cursor: pointer !important;
      z-index: 5 !important;
      pointer-events: auto !important;
      user-select: none !important;
      box-sizing: border-box !important;
    }
    .lc-local-mode-del:hover {
      opacity: 1 !important;
      background: rgba(234, 67, 53, 0.22) !important;
      color: #f28b82 !important;
    }
  `;

  function mountPanelItemDeleteButton(doc, item, title, onDelete) {
    if (!doc || !item) return false;
    // Убираем возможный устаревший light-DOM крестик, который <panel-item> скрывает в <slot style="display: none;"> и склеивает с label
    try {
      for (const legacy of item.querySelectorAll(":scope > .lc-local-mode-del")) {
        legacy.remove();
      }
    } catch {
      const legacy = item.querySelector(".lc-local-mode-del");
      if (legacy && legacy.parentNode === item) legacy.remove();
    }

    const createDelBtn = () => {
      const delBtn = doc.createElementNS("http://www.w3.org/1999/xhtml", "span");
      delBtn.className = "lc-local-mode-del";
      delBtn.setAttribute("role", "button");
      delBtn.textContent = "×";
      delBtn.title = title;
      const swallow = (ev) => {
        ev.preventDefault();
        ev.stopPropagation();
        ev.stopImmediatePropagation();
      };
      delBtn.addEventListener("pointerdown", swallow, true);
      delBtn.addEventListener("mousedown", swallow, true);
      delBtn.addEventListener("pointerup", swallow, true);
      delBtn.addEventListener("mouseup", swallow, true);
      delBtn.addEventListener(
        "click",
        (ev) => {
          swallow(ev);
          onDelete();
        },
        true
      );
      return delBtn;
    };

    const sr = item.shadowRoot;
    if (sr) {
      // Ждём рендера <button part="button"> внутри shadowRoot, не загрязняя light DOM
      if (!sr.querySelector('button[part="button"]')) {
        return false;
      }
      let styleEl = sr.getElementById("lc-panel-item-del-style");
      if (!styleEl) {
        styleEl = doc.createElementNS("http://www.w3.org/1999/xhtml", "style");
        styleEl.id = "lc-panel-item-del-style";
        styleEl.textContent = PANEL_ITEM_DEL_SHADOW_CSS;
        sr.appendChild(styleEl);
      } else if (styleEl.textContent !== PANEL_ITEM_DEL_SHADOW_CSS) {
        styleEl.textContent = PANEL_ITEM_DEL_SHADOW_CSS;
      }
      if (!sr.querySelector(".lc-local-mode-del")) {
        sr.appendChild(createDelBtn());
      }
      return true;
    }

    // Если это <panel-item>, но shadowRoot ещё не инициализирован — не пишем в light DOM (иначе «×» склеится с текстом)
    if (String(item.localName || "").toLowerCase() === "panel-item") {
      return false;
    }

    // Fallback только для обычных элементов без shadowRoot
    if (!item.querySelector(".lc-local-mode-del")) {
      item.appendChild(createDelBtn());
    }
    return true;
  }

  function decorateUrlbarSearchSwitcher(win) {
    if (!win || win.__lcDecoratingUrlbarSwitcher) return;
    win.__lcDecoratingUrlbarSwitcher = true;
    let needsShadowRetry = false;
    try {
      const doc = win?.document;
      if (!doc) return;
      const list = doc.querySelector(".searchmode-switcher-panel-list");
      if (!list) return;

      // Гарантируем фиолетовую иконку Tor вместо стандартной лисы у пункта Tor в списке поисковиков
      for (const torItem of list.querySelectorAll('[data-engine-name="Tor"]')) {
        const cssIconUrl = `url("${TOR_ICON_SVG}")`;
        if (torItem.style.getPropertyValue("--icon-url") !== cssIconUrl) {
          torItem.style.setProperty("--icon-url", cssIconUrl);
        }
        if (torItem.style.getPropertyValue("--panel-item-icon") !== cssIconUrl) {
          torItem.style.setProperty("--panel-item-icon", cssIconUrl);
        }
        if (torItem.getAttribute("image") !== TOR_ICON_SVG) {
          torItem.setAttribute("image", TOR_ICON_SVG);
        }
        if (torItem.hasAttribute("iconsrc") && torItem.getAttribute("iconsrc") !== TOR_ICON_SVG) {
          torItem.setAttribute("iconsrc", TOR_ICON_SVG);
          try { torItem.iconSrc = TOR_ICON_SVG; } catch {}
        }
        const torIconEl =
          torItem.querySelector?.("img, .toolbarbutton-icon") ||
          torItem.shadowRoot?.querySelector?.("img, .toolbarbutton-icon");
        if (torIconEl && torIconEl.getAttribute("src") !== TOR_ICON_SVG) {
          torIconEl.setAttribute("src", TOR_ICON_SVG);
        }
      }

      const setElHidden = (el, hide) => {
        if (!el) return;
        if (hide) {
          if (!el.hidden) el.hidden = true;
          if (!el.classList.contains("lc-urlbar-hidden")) el.classList.add("lc-urlbar-hidden");
          if (el.style.display !== "none") el.style.setProperty("display", "none", "important");
        } else {
          if (el.hidden) el.hidden = false;
          if (el.classList.contains("lc-urlbar-hidden")) el.classList.remove("lc-urlbar-hidden");
          if (el.style.display === "none") el.style.removeProperty("display");
        }
      };

      const hiddenSet = getHiddenLocalModes();
      const localBtns = Array.from(list.querySelectorAll(".searchmode-switcher-local"));
      let visibleLocalCount = 0;

      for (const btn of localBtns) {
        const key = resolveLocalModeKeyFromBtn(btn);
        if (!key) continue;
        if (hiddenSet.has(key)) {
          setElHidden(btn, true);
          continue;
        }
        visibleLocalCount++;
        setElHidden(btn, false);

        if (!mountPanelItemDeleteButton(doc, btn, "Удалить этот виджет из адресной строки", () => setLocalModeHidden(key, true))) {
          needsShadowRetry = true;
        }
      }

      // Компактная кнопка восстановления скрытых виджетов с возможностью её удаления (×)
      const footerSep = list.querySelector(".searchmode-switcher-panel-footer-separator");
      const hideRestore = getHideRestoreWidgets();
      const showRestoreRow = hiddenSet.size > 0 && !hideRestore;
      let restoreEl = list.querySelector(".lc-local-mode-restore");

      if (showRestoreRow) {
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
          const swallowRestoreDel = (ev) => {
            ev.preventDefault();
            ev.stopPropagation();
            ev.stopImmediatePropagation();
          };
          delBtn.addEventListener("pointerdown", swallowRestoreDel, true);
          delBtn.addEventListener("mousedown", swallowRestoreDel, true);
          delBtn.addEventListener("pointerup", swallowRestoreDel, true);
          delBtn.addEventListener("mouseup", swallowRestoreDel, true);
          delBtn.addEventListener("click", (ev) => {
            swallowRestoreDel(ev);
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
        } else {
          const lblSpan = restoreEl.querySelector(".lc-local-mode-restore-label");
          if (lblSpan) {
            if (lblSpan.textContent !== wantText) lblSpan.textContent = wantText;
          } else if (restoreEl.textContent !== wantText) {
            restoreEl.textContent = wantText;
          }
        }
        // Всегда позиционируем restoreEl в самом низу группы виджетов (перед footerSep или после последнего localBtn)
        if (footerSep && footerSep.parentNode === list) {
          if (restoreEl.nextElementSibling !== footerSep) {
            list.insertBefore(restoreEl, footerSep);
          }
        } else {
          const lastLocal = localBtns[localBtns.length - 1];
          if (lastLocal && lastLocal.parentNode === list && lastLocal.nextElementSibling !== restoreEl) {
            lastLocal.after(restoreEl);
          } else if (restoreEl.parentNode !== list) {
            list.appendChild(restoreEl);
          }
        }
        setElHidden(restoreEl, false);
      } else if (restoreEl) {
        setElHidden(restoreEl, true);
        restoreEl.remove();
      }

      // Разделитель 1 (после поисковых систем): видим, если есть хотя бы один локальный виджет ИЛИ строка возврата
      let prevSep = list.querySelector(".searchmode-switcher-panel-installed-engine-separator");
      if (!prevSep && localBtns.length > 0) {
        const cand = localBtns[0]?.previousElementSibling;
        if (cand && (cand.localName === "hr" || cand.localName === "toolbarseparator" || cand.localName === "menuseparator")) {
          prevSep = cand;
        }
      }
      if (prevSep && prevSep !== footerSep) {
        const wantHideSep = visibleLocalCount === 0 && !showRestoreRow;
        setElHidden(prevSep, wantHideSep);
      }

      // Кнопка «Настройки» внизу выпадающего списка — тоже с возможностью удаления (×)
      const hideSettings = getHideSearchSettings();
      const settingsBtn = list.querySelector(".searchmode-switcher-panel-search-settings-button");
      if (settingsBtn) {
        if (hideSettings) {
          setElHidden(settingsBtn, true);
        } else {
          setElHidden(settingsBtn, false);
          if (!mountPanelItemDeleteButton(doc, settingsBtn, "Убрать пункт «Настройки» из адресной строки", () => setHideSearchSettings(true))) {
            needsShadowRetry = true;
          }
        }
      }
      if (footerSep) {
        setElHidden(footerSep, hideSettings);
      }
    } catch {} finally {
      win.__lcDecoratingUrlbarSwitcher = false;
    }
    if (needsShadowRetry && !win.__lcSwitcherShadowRetryPending) {
      win.__lcSwitcherShadowRetryPending = true;
      win.setTimeout(() => {
        win.__lcSwitcherShadowRetryPending = false;
        decorateUrlbarSearchSwitcher(win);
      }, 60);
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
      const runDecorateBurst = () => {
        decorateUrlbarSearchSwitcher(win);
        win.setTimeout(() => decorateUrlbarSearchSwitcher(win), 0);
        win.setTimeout(() => decorateUrlbarSearchSwitcher(win), 40);
        win.setTimeout(() => decorateUrlbarSearchSwitcher(win), 120);
      };
      const attach = () => {
        const panel = doc.querySelector(".searchmode-switcher-panel");
        const list = doc.querySelector(".searchmode-switcher-panel-list");
        if (panel && !panel.__lcLocalHooked) {
          panel.__lcLocalHooked = true;
          panel.addEventListener("popupshowing", runDecorateBurst);
          panel.addEventListener("popupshown", () => decorateUrlbarSearchSwitcher(win));
        }
        if (list && !list.__lcLocalHooked) {
          list.__lcLocalHooked = true;
          list.addEventListener("showing", runDecorateBurst);
          list.addEventListener("shown", () => decorateUrlbarSearchSwitcher(win));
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
          win.addEventListener(
            "unload",
            () => {
              if (listDebounce) {
                try { win.clearTimeout(listDebounce); } catch {}
                listDebounce = null;
              }
              try { obs.disconnect(); } catch {}
            },
            { once: true }
          );
        }
        decorateUrlbarSearchSwitcher(win);
      };
      // Страховочный перехват на уровне документа для лениво создаваемых панелей (включая новые окна Инкогнито)
      const onSwitcherOpenEvent = (ev) => {
        const t = ev.target;
        if (!t || !t.classList) return;
        if (
          t.classList.contains("searchmode-switcher-panel") ||
          t.classList.contains("searchmode-switcher-panel-list")
        ) {
          attach();
          runDecorateBurst();
        }
      };
      doc.addEventListener("popupshowing", onSwitcherOpenEvent, true);
      doc.addEventListener("showing", onSwitcherOpenEvent, true);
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
              if (inFilter || privTimer || !pwin || pwin.closed) return;
              privTimer = pwin.setTimeout(() => {
                privTimer = null;
                if (pwin.closed) return;
                inFilter = true;
                try {
                  filterSelectEl(privList, (lbl) => isAllowedIncognitoEngineName(lbl));
                } finally {
                  inFilter = false;
                }
              }, 80);
            });
            obs.observe(privList, { childList: true, subtree: true });
            if (pwin) {
              pwin.addEventListener(
                "unload",
                () => {
                  if (privTimer) {
                    try { pwin.clearTimeout(privTimer); } catch {}
                    privTimer = null;
                  }
                  try { obs.disconnect(); } catch {}
                },
                { once: true }
              );
            }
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
          if (inFilter || doc.__lcDecoratingLocalPrefs || paneTimer || !pwin || pwin.closed) return;
          paneTimer = pwin.setTimeout(() => {
            paneTimer = null;
            if (pwin.closed) return;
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
        if (pwin) {
          pwin.addEventListener(
            "unload",
            () => {
              if (paneTimer) {
                try { pwin.clearTimeout(paneTimer); } catch {}
                paneTimer = null;
              }
              try { paneObs.disconnect(); } catch {}
            },
            { once: true }
          );
        }
      }
    } catch {}
  }

  // ==================== ИНКОГНИТО: ЗАПРЕТ ВСЕХ РАЗРЕШЕНИЙ ВКЛАДОК + ЗАПРЕТ КУКИ + ТОЛЬКО DDG/TOR ====================
  const INCOGNITO_BLOCKED_PROMPT_IDS = new Set([
    "geolocation", "geo", "web-notifications", "desktop-notification",
    "webRTC-shareDevices", "screen", "persistent-storage", "midi",
    "xr", "canvas-permissions-prompt", "clipboard", "pointerLock",
    "speaker", "virtual-reality",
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

      try { Services.prefs.setIntPref("network.cookie.cookieBehavior.pbmode", 5); } catch {}
      // Убеждаемся, что Tor уже зарегистрирован до первого клика по переключателю поиска в инкогнито
      ensureLittleChromeSearchEnginesLazy();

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
            let incogDebounce = null;
            const obs = new win.MutationObserver(() => {
              if (incogDebounce || win.closed) return;
              incogDebounce = win.setTimeout(() => {
                incogDebounce = null;
                if (!win.closed) filterIncognitoUrlbarSearchSwitcher(win);
              }, 30);
            });
            obs.observe(list, { childList: true, subtree: false });
            win.addEventListener(
              "unload",
              () => {
                if (incogDebounce) {
                  try { win.clearTimeout(incogDebounce); } catch {}
                  incogDebounce = null;
                }
                try { obs.disconnect(); } catch {}
              },
              { once: true }
            );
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
            /geo|notif|webrtc|camera|mic|midi|xr|clip|perm/i.test(idStr);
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

  const bootstrapActiveTimers = new Set();
  function scheduleBootstrapTimeout(fn, delayMs, preferredWin = null) {
    const ms = Math.max(0, Math.round(Number(delayMs) || 0));
    try {
      const w =
        preferredWin && !preferredWin.closed && typeof preferredWin.setTimeout === "function"
          ? preferredWin
          : findReadyBrowserWindow() || Services.wm.getMostRecentWindow("navigator:browser");
      if (w && !w.closed && typeof w.setTimeout === "function") {
        w.setTimeout(fn, ms);
        return;
      }
    } catch {}
    try {
      const timer = Cc["@mozilla.org/timer;1"].createInstance(Ci.nsITimer);
      bootstrapActiveTimers.add(timer);
      timer.initWithCallback(
        () => {
          bootstrapActiveTimers.delete(timer);
          try { fn(); } catch {}
        },
        ms,
        Ci.nsITimer.TYPE_ONE_SHOT
      );
      return;
    } catch {}
    try {
      Services.tm.dispatchToMainThread(() => {
        try { fn(); } catch {}
      });
    } catch {}
  }

  function sleepMs(ms) {
    return new Promise((resolve) => {
      scheduleBootstrapTimeout(resolve, ms);
    });
  }

  async function startThemeSyncLoop() {
    try {
      const resp = await fetch(`${LC_SERVER_ORIGIN}/api/system/theme`);
      if (resp.ok) {
        applyUrlbarThemeEverywhere(await resp.json());
      }
    } catch {}

    (async function pollThemeChanges() {
      while (true) {
        try {
          const resp = await fetch(
            `${LC_SERVER_ORIGIN}/api/system/theme/wait?v=${currentTheme.version || 0}`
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
      await fetch(`${LC_SERVER_ORIGIN}/api/system/default-browser/open`, {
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
                  const r = await fetch(`${LC_SERVER_ORIGIN}/api/system/default-browser/open`, {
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
        const resp = await fetch(`${LC_SERVER_ORIGIN}/api/system/default-browser`, {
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
    if (!doc || doc.__lcRedirectingHome) return;
    try {
      const pwin = doc.defaultView;
      if (!pwin) return;
      const syncBtn = doc.getElementById("category-sync");
      if (syncBtn && !syncBtn.hidden) {
        syncBtn.hidden = true;
      }
      const hash = String(pwin.location?.hash || "").toLowerCase();
      const nav = doc.querySelector("moz-page-nav, #categories");
      const curView = String(nav?.currentView || nav?.getAttribute?.("current-view") || "");
      const isLegacyGeneral = hash === "#general";
      const isLegacySync =
        hash === "#sync" ||
        ((!hash || hash === "#sync") && curView === "paneSync");
      if (!isLegacyGeneral && !isLegacySync) return;
      if (isLegacyGeneral) {
        const genBtn = doc.getElementById("category-general");
        const genVisible = Boolean(
          genBtn &&
            !genBtn.hidden &&
            typeof genBtn.getBoundingClientRect === "function" &&
            genBtn.getBoundingClientRect().height > 0
        );
        if (genVisible) return;
      }
      doc.__lcRedirectingHome = true;
      try {
        let switched = false;
        if (typeof pwin.gotoPref === "function") {
          try {
            pwin.gotoPref("paneHome");
            switched = true;
          } catch {}
        } else if (nav) {
          try {
            if (nav.currentView !== "paneHome") nav.currentView = "paneHome";
            switched = true;
          } catch {}
        }
        if (!switched) {
          const homeBtn = doc.getElementById("category-home");
          if (homeBtn) {
            try { homeBtn.click(); } catch {}
          }
        }
        const curHash = String(pwin.location?.hash || "").toLowerCase();
        if (!curHash || curHash === "#general" || curHash === "#sync") {
          try { pwin.history.replaceState(null, "", "#home"); } catch {}
        }
      } finally {
        doc.__lcRedirectingHome = false;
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
  // Пресеты рендерятся нативно в Rust (vault-server /api/system/icon/presets и /api/system/icon/preset);
  // локальный список используется лишь как лёгкий fallback при недоступности vault-server.
  const LC_ICON_PRESETS_FALLBACK = [
    { id: "default", label: "По умолчанию", is_default: true },
    { id: "minimal-dark", label: "Тёмный минимализм" },
    { id: "minimal-light", label: "Светлый" },
    { id: "cobalt", label: "Кобальт" },
    { id: "emerald", label: "Изумруд" },
    { id: "crimson", label: "Рубин" },
  ];

  function bytesToBase64(bytes) {
    let bin = "";
    const chunk = 0x8000;
    for (let i = 0; i < bytes.length; i += chunk) {
      bin += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
    }
    return btoa(bin);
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
      const iw = imgSource.naturalWidth || imgSource.width || sz;
      const ih = imgSource.naturalHeight || imgSource.height || sz;
      const scale = Math.min(sz / iw, sz / ih);
      const dw = Math.max(1, Math.round(iw * scale));
      const dh = Math.max(1, Math.round(ih * scale));
      ctx.drawImage(imgSource, Math.floor((sz - dw) / 2), Math.floor((sz - dh) / 2), dw, dh);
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
    const iw = imgSource.naturalWidth || imgSource.width || 256;
    const ih = imgSource.naturalHeight || imgSource.height || 256;
    const scale = Math.min(256 / iw, 256 / ih);
    const dw = Math.max(1, Math.round(iw * scale));
    const dh = Math.max(1, Math.round(ih * scale));
    ctx256.drawImage(imgSource, Math.floor((256 - dw) / 2), Math.floor((256 - dh) / 2), dw, dh);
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
      const resp = await fetch(`${LC_SERVER_ORIGIN}/api/system/icon`, { cache: "no-store" });
      if (resp.ok) {
        const data = await resp.json();
        if (data && data.ok) {
          activeCustomIconId = data.icon_id || "default";
          activeCustomIconLabel = data.label || "По умолчанию (LittleChrome)";
          activeCustomIconDataUrl = data.preview_data_url || "";
          syncAllBrandIconsEverywhere();
        }
      }
    } catch {}
  }

  function patchIconImgsRecursive(root, activeUrl, allowGenericSvg = false) {
    if (!root || root.__lcIconPatchedUrl === activeUrl) return;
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
      root.__lcIconPatchedUrl = activeUrl;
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

    if (!isOnBrowserIconView) {
      if (panel) {
        if (!panel.hidden) panel.hidden = true;
        if (panel.style.display !== "none") panel.style.setProperty("display", "none", "important");
      }
      return;
    }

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

      const applyIconEndpoint = async (url, bodyObj, fallbackId) => {
        statusEl.textContent = "⏳ Обновление значка (.exe, ярлыки, панель задач, реестр)…";
        try {
          const r = await fetch(url, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify(bodyObj || {}),
          });
          const data = await r.json();
          if (data && data.ok) {
            activeCustomIconId = data.icon_id || fallbackId;
            activeCustomIconLabel = data.label || "По умолчанию (LittleChrome)";
            activeCustomIconDataUrl = data.preview_data_url || "";
            statusEl.textContent = `✓ ${data.message || "Значок обновлён!"}`;
            syncAllBrandIconsEverywhere();
            updateIconPanelState();
          } else {
            statusEl.textContent = `Ошибка: ${data?.error || "не удалось обновить значок"}`;
          }
        } catch (err) {
          statusEl.textContent = `Ошибка связи с сервером: ${err}`;
        }
      };

      const applyPayload = (payload, isReset = false) =>
        applyIconEndpoint(
          isReset
            ? `${LC_SERVER_ORIGIN}/api/system/icon/reset`
            : `${LC_SERVER_ORIGIN}/api/system/icon`,
          isReset ? {} : payload,
          isReset ? "default" : "custom"
        );

      const applyPresetById = (presetId, isDefault) => {
        if (isDefault || presetId === "default") {
          return applyPayload(null, true);
        }
        return applyIconEndpoint(
          `${LC_SERVER_ORIGIN}/api/system/icon/preset`,
          { preset_id: presetId },
          presetId
        );
      };

      let presetButtons = [];
      const renderPresetButtons = (presets) => {
        presetGrid.textContent = "";
        presetButtons = [];
        for (const preset of presets) {
          const isDef = Boolean(preset.is_default || preset.isDefault || preset.id === "default");
          const btn = doc.createElementNS(htmlNs, "button");
          btn.type = "button";
          btn.dataset.presetId = preset.id;
          btn.style.cssText =
            "display:flex;flex-direction:column;align-items:center;gap:8px;padding:12px 8px;border-radius:10px;border:1px solid var(--in-content-box-border-color,rgba(128,128,128,.3));background:var(--in-content-button-background,rgba(128,128,128,.1));color:inherit;cursor:pointer;transition:border-color 120ms,transform 120ms;";
          const thumb = doc.createElementNS(htmlNs, "img");
          thumb.className = "lc-preset-thumb";
          thumb.style.cssText = "width:40px;height:40px;border-radius:10px;object-fit:contain;";
          thumb.src = preset.preview_data_url || preset.preview || preset.data_url || LC_ICON_SVG;
          const lbl = doc.createElementNS(htmlNs, "span");
          lbl.style.cssText = "font-size:12px;font-weight:500;";
          lbl.textContent = preset.label || preset.id;
          btn.append(thumb, lbl);
          btn.addEventListener("click", () => applyPresetById(preset.id, isDef));
          presetGrid.appendChild(btn);
          presetButtons.push(btn);
        }
        updateIconPanelState();
      };

      const loadPresetsFromRust = async () => {
        if (panel.__lcPresetsLoaded || panel.__lcPresetsLoading) return;
        panel.__lcPresetsLoading = true;
        try {
          const resp = await fetch(`${LC_SERVER_ORIGIN}/api/system/icon/presets`, {
            cache: "no-store",
          });
          if (resp.ok) {
            const data = await resp.json().catch(() => null);
            const list = Array.isArray(data)
              ? data
              : Array.isArray(data?.presets)
                ? data.presets
                : null;
            if (list && list.length > 0) {
              panel.__lcPresetsLoaded = true;
              renderPresetButtons(list);
              return;
            }
          }
        } catch {} finally {
          panel.__lcPresetsLoading = false;
        }
        if (presetButtons.length === 0) {
          renderPresetButtons(LC_ICON_PRESETS_FALLBACK);
        }
      };
      panel.__lcLoadPresets = loadPresetsFromRust;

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

    if (typeof panel.__lcLoadPresets === "function") {
      panel.__lcLoadPresets();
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
  let lastActiveMonitorHz = -1;
  let lastAppliedFrameRate = null;
  const activeVideoByBcId = new Map();
  let fallbackProcessVideoPlaying = false;
  let softGcTrimTimer = null;
  let softGcTrimWin = null;
  let lastUserActivityAt = Date.now();
  function getWindowUserIdleMs() {
    try {
      const idleSvc = Cc["@mozilla.org/widget/useridleservice;1"]?.getService(
        Ci.nsIUserIdleService
      );
      if (idleSvc && typeof idleSvc.idleTime === "number" && Number.isFinite(idleSvc.idleTime)) {
        return Math.max(0, idleSvc.idleTime);
      }
    } catch {}
    return Math.max(0, Date.now() - lastUserActivityAt);
  }
  let lastRustEngineSeenAt = 0;
  let lastQuitResumeAt = 0;
  let lastQuitResumeWasSync = false;
  let softGcCheckInFlight = false;

  function computeTopUrlHash(rawUri) {
    const s = String(rawUri || "").trim();
    if (!s) return null;
    let key = "";
    try {
      const u = new URL(s);
      if (u.origin && u.origin !== "null") {
        key = `${u.origin}${u.pathname}`;
      } else {
        key = s.split("#")[0];
      }
    } catch {
      key = s.split("#")[0];
    }
    let h = 2166136261;
    for (let i = 0; i < key.length; i++) {
      h ^= key.charCodeAt(i);
      h = Math.imul(h, 16777619);
    }
    return h >>> 0;
  }

  function isWindowActiveVideoPlaying(win) {
    if (!win || win.closed) return false;
    try {
      if (win.document && win.document.fullscreenElement) return true;
      const selBcId = win.gBrowser?.selectedBrowser?.browsingContext?.id;
      if (typeof selBcId === "number" && selBcId > 0 && activeVideoByBcId.get(selBcId)) {
        return true;
      }
    } catch {}
    return fallbackProcessVideoPlaying;
  }

  function isAnyActiveVideo() {
    if (fallbackProcessVideoPlaying || activeVideoByBcId.size > 0) return true;
    try {
      for (const bw of Services.wm.getEnumerator("navigator:browser")) {
        if (bw && !bw.closed && bw.document?.fullscreenElement) return true;
      }
    } catch {}
    return false;
  }

  function isAnyBrowserWindowLoading() {
    try {
      for (const bw of Services.wm.getEnumerator("navigator:browser")) {
        if (bw && !bw.closed && bw.gBrowser?.selectedBrowser?.webProgress?.isLoadingDocument) {
          return true;
        }
      }
    } catch {}
    return false;
  }

  try {
    if (Services.ppmm && typeof Services.ppmm.addMessageListener === "function") {
      Services.ppmm.addMessageListener("LittleChrome:VideoState", (msg) => {
        const data = msg && msg.data ? msg.data : null;
        if (!data) return;
        const playing = Boolean(data.playing);
        if (typeof data.bcId === "number" && data.bcId > 0) {
          if (playing) activeVideoByBcId.set(data.bcId, true);
          else activeVideoByBcId.delete(data.bcId);
        } else {
          fallbackProcessVideoPlaying = playing;
        }
        const activeWin = getActiveVisibleBrowserWindow();
        if (activeWin && !activeWin.closed) {
          const selBcId = activeWin.gBrowser?.selectedBrowser?.browsingContext?.id;
          if (data.bcId == null || selBcId === data.bcId) {
            pushEngineContext(activeWin);
          }
        }
      });
    }
  } catch {}

  try {
    const curFps = Services.prefs.getIntPref("layout.frame_rate", -1);
    if (curFps >= 0 && curFps < 15) {
      Services.prefs.setIntPref("layout.frame_rate", -1);
    }
    const curThrottled = Services.prefs.getIntPref("layout.throttled_frame_rate", 60);
    if (curThrottled > 0 && curThrottled < 15) {
      Services.prefs.setIntPref("layout.throttled_frame_rate", 30);
    }
  } catch {}

  function applyTargetFrameRate(fps) {
    if (!Number.isInteger(fps)) return;
    // НИКОГДА не ставим layout.frame_rate = 1 (или < 15): это запирает RefreshDriver на 1000 мс
    // и вызывает 1-секундный зум при выходе из свёрнутого режима.
    // Для родной герцовки монитора (включая >60 Гц до инициализации lastActiveMonitorHz)
    // обязательно ставим `-1` (Hardware VSync)!
    const effectiveFps =
      fps === -1 ||
      (fps >= 0 && fps < 15) ||
      fps > 60 ||
      (lastActiveMonitorHz > 0 && fps >= lastActiveMonitorHz)
        ? -1
        : fps;
    if (lastAppliedFrameRate === effectiveFps) return;
    lastAppliedFrameRate = effectiveFps;
    try {
      if (Services.prefs.getIntPref("layout.frame_rate", -1) !== effectiveFps) {
        Services.prefs.setIntPref("layout.frame_rate", effectiveFps);
      }
    } catch {}
  }

  function requestEngineResumeOnQuit(allowSync = false, force = false, preferredWin = null) {
    const now = Date.now();
    if (!force && now - lastQuitResumeAt < 400 && (!allowSync || lastQuitResumeWasSync)) return;
    lastQuitResumeAt = now;
    const url = `${LC_SERVER_ORIGIN}/api/engine/resume`;
    if (allowSync) {
      try {
        const w =
          (preferredWin && !preferredWin.closed ? preferredWin : null) ||
          Services.wm.getMostRecentWindow("navigator:browser") ||
          Services.appShell?.hiddenDOMWindow;
        if (w && typeof w.XMLHttpRequest === "function") {
          const xhr = new w.XMLHttpRequest();
          xhr.open("POST", url, false);
          xhr.setRequestHeader("Content-Type", "application/json");
          xhr.send("{}");
          lastQuitResumeWasSync = xhr.status >= 200 && xhr.status < 400;
          return;
        }
      } catch {}
    }
    lastQuitResumeWasSync = false;
    try {
      const w =
        (preferredWin && !preferredWin.closed ? preferredWin : null) ||
        Services.wm.getMostRecentWindow("navigator:browser") ||
        Services.appShell?.hiddenDOMWindow;
      if (w?.navigator && typeof w.navigator.sendBeacon === "function") {
        w.navigator.sendBeacon(url, "{}");
      }
    } catch {}
    try {
      fetch(url, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: "{}",
        keepalive: true,
      }).catch(() => {});
    } catch {}
  }

  function applyMinimizedTabStates(bw) {
    if (!bw || bw.closed || !bw.gBrowser) return;
    try {
      for (const tab of Array.from(bw.gBrowser.tabs || [])) {
        if (!tab || tab.closing || tab.hasAttribute("pending") || !tab.linkedPanel) continue;
        const br = tab.linkedBrowser;
        if (!br) continue;
        const isSelected = Boolean(tab.selected);
        const isAudible = Boolean(tab.soundPlaying || tab.hasAttribute("soundplaying"));
        if (isSelected) {
          // R3: активная выбранная вкладка сохраняет docShellIsActive и WebRender-слои,
          // чтобы первый кадр при восстановлении имел точный масштаб и размер окна.
          try { br.docShellIsActive = true; } catch {}
          try { br.preserveLayers?.(true); } catch {}
          tab.removeAttribute("lc-min-deactivated");
        } else if (isAudible) {
          // Звуковые фоновые вкладки (Spotify и др.): ТОЛЬКО preserveLayers(false), НИКОГДА не ставим docShellIsActive = false!
          try { br.docShellIsActive = true; } catch {}
          try { br.preserveLayers?.(false); } catch {}
          tab.removeAttribute("lc-min-deactivated");
        } else {
          // Незвуковые фоновые вкладки: гасим docShell и сбрасываем слои без перезагрузки
          try { br.docShellIsActive = false; } catch {}
          try { br.preserveLayers?.(false); } catch {}
          tab.setAttribute("lc-min-deactivated", "true");
        }
      }
    } catch {}
  }

  function restoreWindowActiveTab(bw) {
    if (!bw || bw.closed || !bw.gBrowser) return;
    try {
      const selTab = bw.gBrowser.selectedTab;
      if (selTab && !selTab.closing && !selTab.hasAttribute("pending") && selTab.linkedPanel) {
        wakeSoftFrozenTab(selTab);
        selTab.removeAttribute("lc-min-deactivated");
        const br = selTab.linkedBrowser;
        if (br) {
          try { br.docShellIsActive = true; } catch {}
          try { br.preserveLayers?.(true); } catch {}
          try { br.focus?.(); } catch {}
        }
      }
      for (const tab of Array.from(bw.gBrowser.tabs || [])) {
        if (!tab || tab.closing || tab.hasAttribute("pending") || !tab.linkedPanel) continue;
        const isAudible = Boolean(tab.soundPlaying || tab.hasAttribute("soundplaying"));
        if (isAudible || isTabAlwaysActive(tab)) {
          wakeSoftFrozenTab(tab);
          tab.removeAttribute("lc-min-deactivated");
          const br = tab.linkedBrowser;
          if (br) {
            try { br.docShellIsActive = true; } catch {}
            try { br.preserveLayers?.(true); } catch {}
          }
        }
      }
    } catch {}
  }

  try {
    const quitResetFrameRateObserver = {
      observe(subject, topic) {
        try {
          lastAppliedFrameRate = -1;
          Services.prefs.setIntPref("layout.frame_rate", -1);
        } catch {}
        requestEngineResumeOnQuit(
          (topic === "browser-lastwindow-close-requested" ||
            topic === "quit-application-requested" ||
            topic === "quit-application-granted") &&
            areAllBrowserWindowsMinimized()
        );
      },
    };
    Services.obs.addObserver(quitResetFrameRateObserver, "browser-lastwindow-close-requested");
    Services.obs.addObserver(quitResetFrameRateObserver, "quit-application-requested");
    Services.obs.addObserver(quitResetFrameRateObserver, "quit-application-granted");
  } catch {}

  function syncInitialDisplayHz() {
    try {
      return fetch(`${LC_SERVER_ORIGIN}/api/system/display-hz`, { cache: "no-store" })
        .then((r) => (r && r.ok ? r.json() : null))
        .then((data) => {
          if (data && data.ok) {
            lastRustEngineSeenAt = Date.now();
            if (Number.isInteger(data.monitor_hz) && data.monitor_hz > 0) {
              lastActiveMonitorHz = data.monitor_hz;
            }
            if (Number.isInteger(data.target_fps)) {
              applyTargetFrameRate(data.target_fps);
            }
          }
          return data;
        })
        .catch(() => null);
    } catch {
      return Promise.resolve(null);
    }
  }

  function getActiveVisibleBrowserWindow(preferredWin = null) {
    try {
      const focusedWin = Services.focus?.activeWindow;
      if (
        focusedWin &&
        !focusedWin.closed &&
        focusedWin.document?.documentElement?.getAttribute("windowtype") === "navigator:browser" &&
        focusedWin.windowState !== focusedWin.STATE_MINIMIZED
      ) {
        return focusedWin;
      }
      if (
        preferredWin &&
        !preferredWin.closed &&
        preferredWin.windowState !== preferredWin.STATE_MINIMIZED
      ) {
        return preferredWin;
      }
      for (const w of Services.wm.getEnumerator("navigator:browser")) {
        if (w && !w.closed && w.windowState !== w.STATE_MINIMIZED) {
          return w;
        }
      }
    } catch {}
    return preferredWin || Services.wm.getMostRecentWindow("navigator:browser");
  }

  function getParentOsPid() {
    try {
      if (Services.appinfo && typeof Services.appinfo.processID === "number" && Services.appinfo.processID > 0) {
        return Services.appinfo.processID;
      }
    } catch {}
    return typeof cachedProcInfo?.pid === "number" &&
      Number.isInteger(cachedProcInfo.pid) &&
      cachedProcInfo.pid > 0
      ? cachedProcInfo.pid
      : null;
  }

  function isCalmNonNavUri(uri) {
    const u = String(uri || "").trim().toLowerCase();
    return (
      !u ||
      u === "about:home" ||
      u === "about:newtab" ||
      u === "about:blank" ||
      u.startsWith("about:home?") ||
      u.startsWith("about:home#") ||
      u.startsWith("about:newtab?") ||
      u.startsWith("about:newtab#") ||
      u.startsWith(LC_SERVER_ORIGIN.toLowerCase()) ||
      u.startsWith("http://127.0.0.1:8765") ||
      u.startsWith("http://localhost:8765")
    );
  }

  function pushEngineContext(win, overrides = {}) {
    try {
      const allMinimized =
        overrides.minimized !== undefined
          ? Boolean(overrides.minimized)
          : areAllBrowserWindowsMinimized();
      const targetWin = getActiveVisibleBrowserWindow(win);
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
        if (c && typeof c.pid === "number" && Number.isInteger(c.pid) && c.pid > 0 && c.type === "extension") {
          extensionPids.push(c.pid);
        }
      }

      const dragging =
        overrides.dragging !== undefined
          ? Boolean(overrides.dragging)
          : Boolean(targetWin && isTabDragActive(targetWin));
      const minimized = allMinimized;
      const focused =
        overrides.focused !== undefined
          ? Boolean(!minimized && overrides.focused)
          : Boolean(!minimized && Services.focus && Services.focus.activeWindow);
      const justRestored = Boolean(overrides.just_restored);
      const selectedBrowser = targetWin?.gBrowser?.selectedBrowser;
      const activeNavUri =
        selectedBrowser?.__lcActiveNavTargetUri || selectedBrowser?.currentURI?.spec || "";
      const navigating =
        overrides.navigating !== undefined
          ? Boolean(overrides.navigating)
          : Boolean(
              selectedBrowser?.webProgress?.isLoadingDocument && !isCalmNonNavUri(activeNavUri)
            );
      const hasActiveVideo =
        overrides.has_active_video !== undefined
          ? Boolean(overrides.has_active_video)
          : isWindowActiveVideoPlaying(targetWin);
      const activeTabUrlHash =
        overrides.active_tab_url_hash !== undefined
          ? overrides.active_tab_url_hash
          : computeTopUrlHash(activeNavUri);

      const payload = {
        parent_pid: parentPid,
        active_tab_pid: activeTabPid,
        audible_pids: Array.from(audibleSet),
        extension_pids: extensionPids,
        dragging,
        focused,
        minimized,
        just_restored: justRestored,
        navigating,
        has_active_video: hasActiveVideo,
        active_tab_url_hash: activeTabUrlHash,
      };
      const dedupBody = JSON.stringify(payload);
      if (
        typeof overrides.user_idle_ms === "number" &&
        Number.isFinite(overrides.user_idle_ms) &&
        overrides.user_idle_ms >= 0
      ) {
        payload.user_idle_ms = Math.round(overrides.user_idle_ms);
      }
      const body = payload.user_idle_ms !== undefined ? JSON.stringify(payload) : dedupBody;
      if (!overrides.force && !justRestored && dedupBody === lastEngineContextJson) {
        return Promise.resolve(null);
      }
      lastEngineContextJson = dedupBody;

      return fetch(`${LC_SERVER_ORIGIN}/api/engine/context`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body,
      })
        .then((resp) => (resp && resp.ok ? resp.json() : null))
        .then((data) => {
          if (data && data.ok) {
            lastRustEngineSeenAt = Date.now();
            if (!minimized && Number.isInteger(data.monitor_hz) && data.monitor_hz > 0) {
              lastActiveMonitorHz = data.monitor_hz;
            }
            if (Number.isInteger(data.target_fps)) {
              applyTargetFrameRate(data.target_fps);
            }
          }
          return data;
        })
        .catch(() => null);
    } catch {
      return Promise.resolve(null);
    }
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
    if (!force && cachedRustMem && now - cachedRustMemAt < 4000) {
      return cachedRustMem;
    }
    if (!force && pendingRustMemPromise) {
      return pendingRustMemPromise;
    }
    const url = force
      ? `${LC_SERVER_ORIGIN}/api/engine/memory?fresh=1`
      : `${LC_SERVER_ORIGIN}/api/engine/memory`;
    const req = fetch(url, { cache: "no-store" })
      .then((resp) => (resp.ok ? resp.json() : null))
      .then((data) => {
        if (data && data.ok) {
          lastRustEngineSeenAt = Date.now();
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
    if (!force && cachedRustSummary && now - cachedRustSummaryAt < 4000) {
      return cachedRustSummary;
    }
    if (!force && pendingRustSummaryPromise) {
      return pendingRustSummaryPromise;
    }
    const url = force
      ? `${LC_SERVER_ORIGIN}/api/engine/memory?summary=1&fresh=1`
      : `${LC_SERVER_ORIGIN}/api/engine/memory?summary=1`;
    const req = fetch(url, { cache: "no-store" })
      .then((resp) => (resp.ok ? resp.json() : null))
      .then((data) => {
        if (data && data.ok) {
          lastRustEngineSeenAt = Date.now();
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
      const normalizedMode = String(mode || "all");
      const excludePids = [];
      let apiMode = normalizedMode;
      if (normalizedMode === "no-gpu") {
        apiMode = "background";
        const info = procInfo || cachedProcInfo;
        for (const c of info?.children || []) {
          if (c.pid && c.type === "gpu") excludePids.push(c.pid);
        }
      }
      const engResp = await fetch(`${LC_SERVER_ORIGIN}/api/engine/purge`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          mode: apiMode,
          exclude_pids: excludePids,
        }),
      });
      return engResp.ok ? await engResp.json() : null;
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
  let autoCleanRustActive = false;
  let autoCleanRustEndpointMissing = false;
  let autoCleanSyncSeq = 0;
  let autoCleanLastSyncKey = "";
  let autoCleanLastSyncAt = 0;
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

  function areAllBrowserWindowsMinimized() {
    try {
      let hasAnyWin = false;
      for (const w of Services.wm.getEnumerator("navigator:browser")) {
        if (!w || w.closed) continue;
        hasAnyWin = true;
        if (w.windowState !== w.STATE_MINIMIZED) return false;
      }
      return hasAnyWin;
    } catch {
      return false;
    }
  }

  function hasOpenOptionsPage() {
    try {
      if (autoCleanPrefsSyncers.size > 0) return true;
      for (const w of Services.wm.getEnumerator("navigator:browser")) {
        if (!w || w.closed || !w.gBrowser) continue;
        for (const t of w.gBrowser.tabs || []) {
          const spec = String(t?.linkedBrowser?.currentURI?.spec || "").toLowerCase();
          if (spec.startsWith("about:preferences") || spec.startsWith("about:settings")) {
            return true;
          }
        }
      }
    } catch {}
    return false;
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

  function extractNextRunMsFromRust(data, fallbackSeconds) {
    const absMs = Number(data?.next_run_ms);
    if (Number.isFinite(absMs) && absMs > Date.now()) {
      return Math.max(1000, Math.round(absMs - Date.now()));
    }
    const raw =
      data?.remaining_secs ??
      data?.next_run_in_secs ??
      data?.next_in_seconds ??
      data?.remaining_seconds ??
      data?.interval_seconds;
    const secs = Number(raw);
    if (Number.isFinite(secs) && secs > 0) {
      return Math.round(secs * 1000);
    }
    return Math.max(5, Number(fallbackSeconds) || 600) * 1000;
  }

  async function syncAutoCleanConfigToRust(cfg, force = false) {
    const key = `${cfg.enabled ? 1 : 0}:${cfg.intervalSeconds}`;
    const now = Date.now();
    if (!force && autoCleanRustActive && key === autoCleanLastSyncKey && now - autoCleanLastSyncAt < 250) {
      return true;
    }
    autoCleanLastSyncKey = key;
    autoCleanLastSyncAt = now;
    try {
      const resp = await fetch(`${LC_SERVER_ORIGIN}/api/engine/autoclean`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          enabled: Boolean(cfg.enabled),
          interval_seconds: Number(cfg.intervalSeconds),
        }),
      });
      if (resp.ok) {
        const data = await resp.json().catch(() => null);
        if (!data || data.ok !== false) {
          autoCleanRustActive = true;
          autoCleanRustEndpointMissing = false;
          clearAutoCleanTimer();
          autoCleanNextAt = cfg.enabled
            ? Date.now() + extractNextRunMsFromRust(data, cfg.intervalSeconds)
            : 0;
          notifyAutoCleanUI();
          return true;
        }
      } else if (resp.status === 404 || resp.status === 405) {
        autoCleanRustEndpointMissing = true;
      }
    } catch {}
    autoCleanRustActive = false;
    return false;
  }

  async function fetchRustAutoCleanStatus() {
    try {
      const resp = await fetch(`${LC_SERVER_ORIGIN}/api/engine/autoclean`, { cache: "no-store" });
      if (!resp.ok) return;
      const data = await resp.json().catch(() => null);
      if (!data || data.ok === false) return;
      const cfg = getAutoCleanConfig();
      if (cfg.enabled && data.enabled !== false) {
        autoCleanRustActive = true;
        clearAutoCleanTimer();
        const nextMs = extractNextRunMsFromRust(data, cfg.intervalSeconds);
        autoCleanNextAt = Date.now() + nextMs;
        notifyAutoCleanUI();
      }
    } catch {}
  }

  function scheduleAutoCleanFallbackTimer(cfg, delayOverrideMs = null) {
    clearAutoCleanTimer();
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
          await minimizeMemoryNow(true, {
            skipHeapMinimizeIfAudible: true,
            isAutoClean: true,
          });
        }
      } catch {}
      rescheduleAutoClean();
    }, delayMs);
    notifyAutoCleanUI();
  }

  function rescheduleAutoClean(delayOverrideMs = null) {
    const seq = ++autoCleanSyncSeq;
    clearAutoCleanTimer();
    const cfg = getAutoCleanConfig();
    if (!cfg.enabled) {
      autoCleanNextAt = 0;
      notifyAutoCleanUI();
      syncAutoCleanConfigToRust(cfg).catch(() => {});
      return;
    }

    if (delayOverrideMs != null) {
      scheduleAutoCleanFallbackTimer(cfg, delayOverrideMs);
      return;
    }

    autoCleanNextAt = Date.now() + cfg.intervalSeconds * 1000;
    notifyAutoCleanUI();

    syncAutoCleanConfigToRust(cfg)
      .then((ok) => {
        if (seq !== autoCleanSyncSeq) return;
        if (!ok && getAutoCleanConfig().enabled) {
          scheduleAutoCleanFallbackTimer(getAutoCleanConfig());
        }
      })
      .catch(() => {
        if (seq !== autoCleanSyncSeq) return;
        if (getAutoCleanConfig().enabled) {
          scheduleAutoCleanFallbackTimer(getAutoCleanConfig());
        }
      });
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

      // 1. При загрузке about:preferences добавляем ТОЛЬКО лёгкую кнопку навигации «Очистка памяти»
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

      // 2. Создаём только пустой контейнер-заглушку; 6 карточек DOM и сетевые запросы строятся лениво при переходе в #memory!
      const box = doc.createElementNS(htmlNs, "section");
      box.id = "lc-autoclean-group";
      box.setAttribute("data-category", "paneLcMemory");
      box.hidden = true;
      mainPane.appendChild(box);

      // 2б. Отдельная карточка «Встроенный Tor и свои мосты» прямо в разделе «Поиск» (about:preferences#search),
      // чтобы пользователь сразу видел настройку мостов рядом с Google / DuckDuckGo / Tor!
      const searchTorSection = doc.createElementNS(htmlNs, "section");
      searchTorSection.id = "lc-search-tor-bridges-section";
      searchTorSection.setAttribute("data-category", "paneSearch");
      searchTorSection.hidden = true;
      searchTorSection.style.marginTop = "20px";
      const existingSearchSections = mainPane.querySelectorAll('[data-category="paneSearch"]');
      if (existingSearchSections.length > 0) {
        existingSearchSections[existingSearchSections.length - 1].insertAdjacentElement("afterend", searchTorSection);
      } else {
        mainPane.appendChild(searchTorSection);
      }

      let paneBuilt = false;
      let searchTorBuilt = false;
      let refreshEngineLine = () => {};
      let updateStatusCountdown = () => {};
      let refreshTorStatus = () => {};
      let refreshTorBridges = () => {};
      let refreshSearchTorStatus = () => {};
      let refreshSearchTorBridges = () => {};

      const ensureSearchTorPaneBuilt = () => {
        if (searchTorBuilt) return;
        searchTorBuilt = true;

        const card = doc.createElementNS(htmlNs, "div");
        card.className = "lc-pref-card";

        const title = doc.createElementNS(htmlNs, "h2");
        title.className = "lc-pref-title";
        title.textContent = "🧅 Встроенный Tor и свои мосты (obfs4 / snowflake)";

        const desc = doc.createElementNS(htmlNs, "p");
        desc.className = "lc-pref-desc";
        desc.textContent =
          "Поисковик Tor подключается только через мосты (obfs4 / Snowflake) и полностью неактивен в обычном режиме (0 МБ ОЗУ). При блокировке встроенных мостов провайдером вставьте свои строки ниже:";

        const torRow = doc.createElementNS(htmlNs, "div");
        torRow.className = "lc-pref-interval-row";
        const torBtn = doc.createElementNS(htmlNs, "button");
        torBtn.id = "lc-search-tor-connect-btn";
        torBtn.type = "button";
        torBtn.textContent = "🧅 Подключить сеть Tor";
        torBtn.style.cssText =
          "padding:6px 12px;border-radius:6px;border:1px solid rgba(158,98,189,.55);background:rgba(125,70,152,.22);color:var(--in-content-text-color,inherit);cursor:pointer;";
        const torStopBtn = doc.createElementNS(htmlNs, "button");
        torStopBtn.id = "lc-search-tor-stop-btn";
        torStopBtn.type = "button";
        torStopBtn.textContent = "⏹ Отключить Tor";
        torStopBtn.hidden = true;
        torStopBtn.style.cssText =
          "padding:6px 12px;border-radius:6px;border:1px solid var(--in-content-box-border-color,rgba(128,128,128,.35));background:transparent;color:var(--in-content-text-color,inherit);cursor:pointer;";
        const torStatusEl = doc.createElementNS(htmlNs, "span");
        torStatusEl.id = "lc-search-tor-status-text";
        torStatusEl.className = "lc-pref-status";
        torStatusEl.textContent = "Проверка Tor SOCKS5…";

        refreshSearchTorStatus = async () => {
          if (!searchTorSection.isConnected || searchTorSection.hidden) return;
          try {
            const r = await fetch(`${LC_SERVER_ORIGIN}/api/system/tor/status`, { cache: "no-store" });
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
            const r = await fetch(`${LC_SERVER_ORIGIN}/api/system/tor/ensure`, { method: "POST" });
            if (r.ok) {
              const st = await r.json();
              torStatusEl.textContent = st.message || "Подключение к сети Tor…";
              torStopBtn.hidden = !st.running || Boolean(st.external);
            }
            pwin?.setTimeout(refreshSearchTorStatus, 2500);
            pwin?.setTimeout(refreshSearchTorStatus, 6500);
          } finally {
            torBtn.disabled = false;
          }
        });

        torStopBtn.addEventListener("click", async () => {
          torStopBtn.disabled = true;
          try {
            const r = await fetch(`${LC_SERVER_ORIGIN}/api/system/tor/stop`, { method: "POST" });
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

        const bridgesBox = doc.createElementNS(htmlNs, "div");
        bridgesBox.className = "lc-tor-bridges-box";
        const bridgesTitle = doc.createElementNS(htmlNs, "div");
        bridgesTitle.className = "lc-tor-bridges-title";
        bridgesTitle.textContent = "Свои мосты Tor (obfs4 / snowflake)";
        const bridgesHint = doc.createElementNS(htmlNs, "p");
        bridgesHint.className = "lc-tor-bridges-hint";
        bridgesHint.textContent =
          "Получить свежие мосты (obfs4 / snowflake) можно в Telegram-боте @GetBridgesBot (по одному мосту на строку).";
        const bridgesInput = doc.createElementNS(htmlNs, "textarea");
        bridgesInput.id = "lc-search-tor-bridges-input";
        bridgesInput.rows = 3;
        bridgesInput.placeholder = "obfs4 1.2.3.4:443 FINGERPRINT cert=... iat-mode=0\nsnowflake 192.0.2.3:80 ...";
        const bridgesActions = doc.createElementNS(htmlNs, "div");
        bridgesActions.className = "lc-pref-interval-row";
        const saveBtn = doc.createElementNS(htmlNs, "button");
        saveBtn.id = "lc-search-tor-bridges-save-btn";
        saveBtn.type = "button";
        saveBtn.textContent = "Сохранить мосты";
        saveBtn.style.cssText =
          "padding:6px 12px;border-radius:6px;border:1px solid rgba(158,98,189,.55);background:rgba(125,70,152,.22);color:var(--in-content-text-color,inherit);cursor:pointer;font-weight:500;";
        const resetBtn = doc.createElementNS(htmlNs, "button");
        resetBtn.id = "lc-search-tor-bridges-reset-btn";
        resetBtn.type = "button";
        resetBtn.textContent = "Сбросить на встроенные";
        resetBtn.style.cssText =
          "padding:6px 12px;border-radius:6px;border:1px solid var(--in-content-box-border-color,rgba(128,128,128,.35));background:transparent;color:var(--in-content-text-color,inherit);cursor:pointer;";
        const bridgesStatus = doc.createElementNS(htmlNs, "span");
        bridgesStatus.id = "lc-search-tor-bridges-status";
        bridgesStatus.className = "lc-pref-status";
        bridgesStatus.textContent = "Авто (встроенные obfs4/snowflake)";

        const applySearchBridgesResponse = (data, updateTextarea = true) => {
          let rawText = "";
          let count = 0;
          if (data && typeof data === "object") {
            if (typeof data.bridges === "string") {
              rawText = data.bridges;
            } else if (Array.isArray(data.bridges)) {
              rawText = data.bridges.join("\n");
            }
            if (typeof data.active_count === "number") {
              count = data.active_count;
            } else if (typeof data.count === "number") {
              count = data.count;
            } else if (typeof data.custom_count === "number") {
              count = data.custom_count;
            } else {
              count = rawText
                .split(/\r?\n/)
                .map((l) => l.trim())
                .filter((l) => l.length > 0 && !l.startsWith("#")).length;
            }
          }
          if (updateTextarea) {
            bridgesInput.value = rawText;
          }
          bridgesStatus.textContent =
            count > 0
              ? `Активно своих мостов: ${count}`
              : "Авто (встроенные obfs4/snowflake)";
        };

        refreshSearchTorBridges = async () => {
          if (!searchTorSection.isConnected || searchTorSection.hidden) return;
          try {
            const r = await fetch(`${LC_SERVER_ORIGIN}/api/system/tor/bridges`, {
              cache: "no-store",
            });
            if (r.ok) {
              const data = await r.json().catch(() => null);
              applySearchBridgesResponse(data, true);
            }
          } catch {}
        };

        const postSearchBridges = async (bridgesValue) => {
          saveBtn.disabled = true;
          resetBtn.disabled = true;
          try {
            const r = await fetch(`${LC_SERVER_ORIGIN}/api/system/tor/bridges`, {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ bridges: bridgesValue }),
            });
            if (r.ok) {
              const data = await r.json().catch(() => ({ bridges: bridgesValue }));
              if (data && data.ok === false) {
                bridgesStatus.textContent = data.message || "Некорректные строки мостов obfs4 / snowflake";
              } else {
                applySearchBridgesResponse(data, true);
                refreshTorBridges();
                pwin?.setTimeout(refreshSearchTorStatus, 1200);
              }
            } else {
              bridgesStatus.textContent = "Ошибка сохранения мостов";
            }
          } catch {
            bridgesStatus.textContent = "Нет связи с vault-server";
          } finally {
            saveBtn.disabled = false;
            resetBtn.disabled = false;
          }
        };

        saveBtn.addEventListener("click", () => {
          postSearchBridges(bridgesInput.value);
        });
        resetBtn.addEventListener("click", () => {
          bridgesInput.value = "";
          postSearchBridges("");
        });
        bridgesActions.append(saveBtn, resetBtn, bridgesStatus);
        bridgesBox.append(bridgesTitle, bridgesHint, bridgesInput, bridgesActions);
        card.append(title, desc, torRow, bridgesBox);
        searchTorSection.appendChild(card);
      };

      const syncSearchTorPaneVisibility = () => {
        const curHash = String(pwin?.location?.hash || "").toLowerCase();
        const isSearch = nav.currentView === "paneSearch" || curHash === "#search";
        if (isSearch) {
          ensureSearchTorPaneBuilt();
          searchTorSection.hidden = false;
          refreshSearchTorStatus();
          refreshSearchTorBridges();
        } else {
          searchTorSection.hidden = true;
        }
      };

      const ensureMemoryPaneBuilt = () => {
        if (paneBuilt) return;
        paneBuilt = true;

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
          "Периодически запускает ту же полную очистку, что и кнопка в меню «трёх точек»: усыпляет фоновые вкладки без звука, сбрасывает кэши браузера и сжимает память процессов через нативный Rust-движок.";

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
        engineLine.textContent = "Rust-движок памяти LittleChrome: измерение…";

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
          const applied = applyDnsProvider(dnsSelect.value, true);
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

        // Статус сети Tor + кнопки запуска/отключения по требованию (0 МБ ОЗУ в простое)
        const torRow = doc.createElementNS(htmlNs, "div");
        torRow.className = "lc-pref-interval-row";
        const torBtn = doc.createElementNS(htmlNs, "button");
        torBtn.id = "lc-tor-connect-btn";
        torBtn.type = "button";
        torBtn.textContent = "🧅 Подключить сеть Tor";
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
        refreshTorStatus = async () => {
          if (!box.isConnected || box.hidden) return;
          try {
            const r = await fetch(`${LC_SERVER_ORIGIN}/api/system/tor/status`, { cache: "no-store" });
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
            const r = await fetch(`${LC_SERVER_ORIGIN}/api/system/tor/ensure`, { method: "POST" });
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
            const r = await fetch(`${LC_SERVER_ORIGIN}/api/system/tor/stop`, { method: "POST" });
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

        // Свои мосты Tor (obfs4 / snowflake) + подсказка Telegram-бота @GetBridgesBot
        const torBridgesBox = doc.createElementNS(htmlNs, "div");
        torBridgesBox.className = "lc-tor-bridges-box";
        const torBridgesTitle = doc.createElementNS(htmlNs, "div");
        torBridgesTitle.className = "lc-tor-bridges-title";
        torBridgesTitle.textContent = "Свои мосты Tor (obfs4 / snowflake)";
        const torBridgesHint = doc.createElementNS(htmlNs, "p");
        torBridgesHint.className = "lc-tor-bridges-hint";
        torBridgesHint.textContent =
          "Получить свежие мосты (obfs4 / snowflake) можно в Telegram-боте @GetBridgesBot (по одному мосту на строку).";
        const torBridgesInput = doc.createElementNS(htmlNs, "textarea");
        torBridgesInput.id = "lc-tor-bridges-input";
        torBridgesInput.rows = 3;
        torBridgesInput.placeholder = "obfs4 ... или snowflake ...";
        const torBridgesActions = doc.createElementNS(htmlNs, "div");
        torBridgesActions.className = "lc-pref-interval-row";
        const torBridgesSaveBtn = doc.createElementNS(htmlNs, "button");
        torBridgesSaveBtn.id = "lc-tor-bridges-save-btn";
        torBridgesSaveBtn.type = "button";
        torBridgesSaveBtn.textContent = "Сохранить мосты";
        torBridgesSaveBtn.style.cssText =
          "padding:6px 12px;border-radius:6px;border:1px solid rgba(158,98,189,.55);background:rgba(125,70,152,.22);color:var(--in-content-text-color,inherit);cursor:pointer;font-weight:500;";
        const torBridgesResetBtn = doc.createElementNS(htmlNs, "button");
        torBridgesResetBtn.id = "lc-tor-bridges-reset-btn";
        torBridgesResetBtn.type = "button";
        torBridgesResetBtn.textContent = "Сбросить на встроенные";
        torBridgesResetBtn.style.cssText =
          "padding:6px 12px;border-radius:6px;border:1px solid var(--in-content-box-border-color,rgba(128,128,128,.35));background:transparent;color:var(--in-content-text-color,inherit);cursor:pointer;";
        const torBridgesStatus = doc.createElementNS(htmlNs, "span");
        torBridgesStatus.id = "lc-tor-bridges-status";
        torBridgesStatus.className = "lc-pref-status";
        torBridgesStatus.textContent = "Авто (встроенные obfs4/snowflake)";

        const applyBridgesResponse = (data, updateTextarea = true) => {
          let rawText = "";
          let count = 0;
          if (data && typeof data === "object") {
            if (typeof data.bridges === "string") {
              rawText = data.bridges;
            } else if (Array.isArray(data.bridges)) {
              rawText = data.bridges.join("\n");
            }
            if (typeof data.count === "number") {
              count = data.count;
            } else if (typeof data.custom_count === "number") {
              count = data.custom_count;
            } else if (typeof data.active_count === "number") {
              count = data.active_count;
            } else {
              count = rawText
                .split(/\r?\n/)
                .map((l) => l.trim())
                .filter((l) => l.length > 0 && !l.startsWith("#")).length;
            }
          }
          if (updateTextarea) {
            torBridgesInput.value = rawText;
          }
          torBridgesStatus.textContent =
            count > 0
              ? `Активно своих мостов: ${count}`
              : "Авто (встроенные obfs4/snowflake)";
        };

        refreshTorBridges = async () => {
          if (!box.isConnected || box.hidden) return;
          try {
            const r = await fetch(`${LC_SERVER_ORIGIN}/api/system/tor/bridges`, {
              cache: "no-store",
            });
            if (r.ok) {
              const data = await r.json().catch(() => null);
              applyBridgesResponse(data, true);
            }
          } catch {}
        };

        const postTorBridges = async (bridgesValue) => {
          torBridgesSaveBtn.disabled = true;
          torBridgesResetBtn.disabled = true;
          try {
            const r = await fetch(`${LC_SERVER_ORIGIN}/api/system/tor/bridges`, {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ bridges: bridgesValue }),
            });
            if (r.ok) {
              const data = await r.json().catch(() => ({ bridges: bridgesValue }));
              applyBridgesResponse(data, true);
              pwin?.setTimeout(refreshTorStatus, 1200);
            } else {
              torBridgesStatus.textContent = "Ошибка сохранения мостов";
            }
          } catch {
            torBridgesStatus.textContent = "Нет связи с vault-server";
          } finally {
            torBridgesSaveBtn.disabled = false;
            torBridgesResetBtn.disabled = false;
          }
        };

        torBridgesSaveBtn.addEventListener("click", () => {
          postTorBridges(torBridgesInput.value);
        });
        torBridgesResetBtn.addEventListener("click", () => {
          torBridgesInput.value = "";
          postTorBridges("");
        });
        torBridgesActions.append(torBridgesSaveBtn, torBridgesResetBtn, torBridgesStatus);
        torBridgesBox.append(torBridgesTitle, torBridgesHint, torBridgesInput, torBridgesActions);
        searchCard.append(searchTitle, searchDesc, privSearchRow, torRow, torBridgesBox);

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
            await fetch(`${LC_SERVER_ORIGIN}/api/system/theme`, {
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
        clearDesc.textContent = "В режиме инкогнито используются изолированные куки только в ОЗУ (без записи на диск — автоматически удаляются при закрытии окна) и блокируются навязчивые разрешения вкладок. Кнопка ниже полностью очищает историю, куки, кэш, хранилища сайтов, разрешения и открытые вкладки.";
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
        alwaysInput.placeholder = "Например: example.com или github.com";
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

        refreshEngineLine = async () => {
          if (!box.isConnected || box.hidden) return;
          const rustMem = await fetchRustEngineMemory();
          if (rustMem && rustMem.ok) {
            const ramBytes =
              rustMem.private_ws_bytes > 0 ? rustMem.private_ws_bytes : rustMem.working_set_bytes;
            engineLine.textContent =
              `Rust-движок памяти LittleChrome (${rustMem.engine || "littlechrome-rust-engine"}): ОЗУ ${formatRam(ramBytes)}` +
              ` · Процессов браузера: ${rustMem.process_count}`;
          } else {
            engineLine.textContent = "Rust-движок памяти LittleChrome: активен после запуска vault-server";
          }
        };

        const presetValues = new Set([15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 14400]);

        updateStatusCountdown = () => {
          if (!box.isConnected) {
            autoCleanCountdownTickers.delete(updateStatusCountdown);
            ensureAutoCleanCountdownTicker();
            return;
          }
          if (box.hidden) return;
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
          const prev = getAutoCleanConfig().intervalSeconds;
          Services.prefs.setIntPref(PREF_AUTOCLEAN_INTERVAL_SECS, clamped);
          if (prev === clamped) rescheduleAutoClean();
        };

        const saveFromCustomInputs = () => {
          const raw = Number(customInput.value);
          const mult = unitSelect.value === "hour" ? 3600 : unitSelect.value === "min" ? 60 : 1;
          saveIntervalSeconds((Number.isFinite(raw) && raw > 0 ? raw : 1) * mult);
        };

        checkbox.addEventListener("change", () => {
          const next = Boolean(checkbox.checked);
          const prev = getAutoCleanConfig().enabled;
          Services.prefs.setBoolPref(PREF_AUTOCLEAN_ENABLED, next);
          if (prev === next) rescheduleAutoClean();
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
              alwaysActiveSyncers.delete(renderAlwaysActiveList);
              ensureAutoCleanCountdownTicker();
            },
            { once: true }
          );
        }

        autoCleanPrefsSyncers.add(syncUIFromPrefs);
        ensureAutoCleanCountdownTicker();
        syncUIFromPrefs();
      };

      const showLcMemoryPane = () => {
        ensureMemoryPaneBuilt();
        for (const ch of Array.from(mainPane.children)) {
          if (ch !== box) ch.hidden = true;
        }
        box.hidden = false;
        try {
          nav.currentView = "paneLcMemory";
        } catch {}
        refreshEngineLine();
        refreshTorStatus();
        refreshTorBridges();
        fetchRustAutoCleanStatus();
        updateStatusCountdown();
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
          searchTorSection.hidden = true;
        } else {
          hideLcMemoryPane();
          syncSearchTorPaneVisibility();
        }
      });

      nav.addEventListener("click", (ev) => {
        const clicked = ev.target && ev.target.closest ? ev.target.closest("moz-page-nav-button") : null;
        if (clicked && clicked !== navBtn) {
          hideLcMemoryPane();
          pwin?.setTimeout(syncSearchTorPaneVisibility, 30);
        }
      });

      if (pwin) {
        pwin.addEventListener("hashchange", () => {
          const curHash = String(pwin.location?.hash || "").toLowerCase();
          if (curHash === "#memory") {
            showLcMemoryPane();
            searchTorSection.hidden = true;
          } else {
            syncSearchTorPaneVisibility();
          }
        });
      }

      if (String(pwin?.location?.hash || "").toLowerCase() === "#memory") {
        pwin.setTimeout(showLcMemoryPane, 40);
        pwin.setTimeout(showLcMemoryPane, 320);
      } else {
        syncSearchTorPaneVisibility();
        pwin?.setTimeout(syncSearchTorPaneVisibility, 120);
        pwin?.setTimeout(syncSearchTorPaneVisibility, 420);
      }
    } catch {}
  }

  function hasAnyAudibleTab() {
    try {
      for (const win of Services.wm.getEnumerator("navigator:browser")) {
        if (!win || win.closed || !win.gBrowser) continue;
        for (const tab of win.gBrowser.tabs || []) {
          if (tab && (tab.soundPlaying || tab.hasAttribute("soundplaying"))) {
            return true;
          }
        }
      }
    } catch {}
    return false;
  }

  function hasVisibleAudibleTab() {
    try {
      for (const win of Services.wm.getEnumerator("navigator:browser")) {
        if (!win || win.closed || !win.gBrowser) continue;
        if (win.windowState === win.STATE_MINIMIZED) continue;
        for (const tab of win.gBrowser.tabs || []) {
          if (tab.soundPlaying || tab.hasAttribute("soundplaying")) {
            return true;
          }
        }
      }
    } catch {}
    return false;
  }

  async function minimizeMemoryNow(discardAllBackground = true, opts = {}) {
    const isAuto = Boolean(opts && opts.isAutoClean);
    const hasAudible = hasAnyAudibleTab();
    const anyVisibleWin = Array.from(Services.wm.getEnumerator("navigator:browser")).some(
      (w) => w && !w.closed && w.windowState !== w.STATE_MINIMIZED
    );

    let beforeRust = null;
    let beforeInfo = null;
    let beforePriv = 0;
    if (!isAuto) {
      // Фиксируем честный снимок Private WS ДО triggerHeapMinimize() и выгрузки вкладок,
      // чтобы бейдж «✓ −X МБ» показывал реальное чистое освобождение после стабилизации (без завышения).
      beforeRust = await fetchRustEngineMemory(true);
      if (!hasAudible) {
        beforeInfo = beforeRust ? null : await getCachedProcInfo(true);
      }
      const beforeProcBytes = beforeInfo ? getTotalBrowserBytes(beforeInfo) : 0;
      beforePriv =
        beforeRust && beforeRust.private_ws_bytes > 0
          ? beforeRust.private_ws_bytes
          : beforeRust && beforeRust.working_set_bytes > 0
            ? beforeRust.working_set_bytes
            : beforeProcBytes;
    }

    let discardedCount = 0;
    if (discardAllBackground) {
      for (const win of Services.wm.getEnumerator("navigator:browser")) {
        if (!win.gBrowser || (win.gBrowser.tabs?.length || 0) <= 1) continue;
        const skipStats = isAuto || win.windowState === win.STATE_MINIMIZED;
        for (const tab of Array.from(win.gBrowser.tabs)) {
          if (isTabDiscardEligible(tab)) {
            if (await softFreezeTab(win, tab, beforeInfo, skipStats)) {
              discardedCount++;
            }
          }
        }
      }
    }

    // Синхронизируем свежий контекст (minimized, audible_pids) в Rust governor ДО /api/engine/purge.
    const forceContextPush = !isAuto || !hasAudible || anyVisibleWin || !lastEngineContextJson;
    await pushEngineContext(
      null,
      forceContextPush ? { force: true, minimized: !anyVisibleWin } : { minimized: !anyVisibleWin }
    );

    let purgeRes = null;
    if (hasAudible) {
      // Во время воспроизведения медиа (как в авто-, так и в ручной очистке) НИКОГДА не дёргаем
      // 3-проходный minimizeMemoryUsage / heap-minimize и лишние requestProcInfo():
      // в свёрнутом режиме используем "minimized_audible", при открытом окне — "background".
      const audibleMode = anyVisibleWin ? "background" : "minimized_audible";
      purgeRes = await requestOsWorkingSetTrim(null, audibleMode);
    } else if (isAuto) {
      // Фоновая авто-очистка без звука: при открытом окне — мягкий "post_load", при свёрнутом — "all".
      purgeRes = await requestOsWorkingSetTrim(null, anyVisibleWin ? "post_load" : "all");
    } else {
      // Ручная тихая очистка: безопасная асинхронная 3-проходная компактификация Gecko (с защитным cooldown >= 45с)
      await minimizeMemoryUsageSafe("manual");
      const midInfo = await getCachedProcInfo(true);
      purgeRes = await requestOsWorkingSetTrim(midInfo, "all");
    }

    if (isAuto) {
      const pBefore = Number(purgeRes?.before_priv_ws_bytes || purgeRes?.before_ws_bytes || 0);
      const pAfter = Number(purgeRes?.after_priv_ws_bytes || purgeRes?.after_ws_bytes || 0);
      const pFreed = Number(
        purgeRes?.freed_priv_ws_bytes ??
          purgeRes?.freed_ws_bytes ??
          Math.max(0, pBefore - pAfter)
      );
      return {
        discardedCount,
        beforeBytes: pBefore,
        afterBytes: pAfter,
        freedBytes: Math.max(0, pFreed),
      };
    }

    await sleepMs(350);

    const afterRust = await fetchRustEngineMemory(true);
    const afterInfo = hasAudible || afterRust ? null : await getCachedProcInfo(true);
    const afterProcBytes = afterInfo ? getTotalBrowserBytes(afterInfo) : 0;
    const afterPriv =
      afterRust && afterRust.private_ws_bytes > 0
        ? afterRust.private_ws_bytes
        : afterRust && afterRust.working_set_bytes > 0
          ? afterRust.working_set_bytes
          : afterProcBytes || Number(purgeRes?.after_priv_ws_bytes || purgeRes?.after_ws_bytes || 0);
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
    if (rustMem && rustMem.ok) {
      return { text: "Использование памяти: измерение…", level: "low" };
    }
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

  let startupHomeCleanupScheduled = false;

  const AUTOSCROLL_AGENT_CSS =
    ':root[lc-autoscrolling="true"], :root[lc-autoscrolling="true"] *, :root[lc-autoscrolling="true"] *::before, :root[lc-autoscrolling="true"] *::after { cursor: none !important; }';
  const activeAutoscrollWindows = new Set();
  let parentAutoscrollSheetRegistered = false;
  let parentAutoscrollSheetUri = null;
  function ensureParentAutoscrollAgentSheet() {
    if (parentAutoscrollSheetRegistered) return;
    try {
      if (!parentAutoscrollSheetUri) {
        parentAutoscrollSheetUri = Services.io.newURI(
          "data:text/css;charset=utf-8," + encodeURIComponent(AUTOSCROLL_AGENT_CSS)
        );
      }
      const sss = Cc["@mozilla.org/content/style-sheet-service;1"].getService(
        Ci.nsIStyleSheetService
      );
      if (!sss.sheetRegistered(parentAutoscrollSheetUri, sss.AGENT_SHEET)) {
        sss.loadAndRegisterSheet(parentAutoscrollSheetUri, sss.AGENT_SHEET);
      }
      parentAutoscrollSheetRegistered = true;
    } catch {}
  }
  function setAutoscrollCursorHidden(active) {
    ensureParentAutoscrollAgentSheet();
    const next = Boolean(active);
    try {
      const syncParentDocTree = (doc, seen) => {
        if (!doc || seen.has(doc)) return;
        seen.add(doc);
        const root = doc.documentElement;
        if (root) {
          if (next) {
            if (root.getAttribute("lc-autoscrolling") !== "true") {
              root.setAttribute("lc-autoscrolling", "true");
            }
          } else if (root.hasAttribute("lc-autoscrolling")) {
            root.removeAttribute("lc-autoscrolling");
          }
        }
        const frames = doc.defaultView?.frames;
        if (frames && typeof frames.length === "number") {
          for (let i = 0; i < frames.length; i++) {
            try { syncParentDocTree(frames[i]?.document, seen); } catch {}
          }
        }
      };
      const seenDocs = new Set();
      for (const bw of Services.wm.getEnumerator("navigator:browser")) {
        if (!bw || bw.closed) continue;
        syncParentDocTree(bw.document, seenDocs);
        try {
          for (const t of bw.gBrowser?.tabs || []) {
            const cdoc = t.linkedBrowser?.contentDocument;
            if (cdoc) syncParentDocTree(cdoc, seenDocs);
          }
        } catch {}
      }
    } catch {}
    try {
      if (Services.ppmm?.initialProcessData) {
        Services.ppmm.initialProcessData.lcAutoscrollActive = next;
      }
      if (Services.ppmm && typeof Services.ppmm.broadcastAsyncMessage === "function") {
        Services.ppmm.broadcastAsyncMessage("LittleChrome:Autoscroll", { active: next });
      }
    } catch {}
  }

  // ==================== 4. ПОДКЛЮЧЕНИЕ К ОКНАМ БРАУЗЕРА ====================
  function attachBrowserWindow(win) {
    if (!win || win.__lcWindowAttached) return;
    win.__lcWindowAttached = true;
    if (!startupHomeCleanupScheduled) {
      const earlyCleanupTimer = win.setTimeout(() => {
        if (!win.closed) scheduleStartupHomeCleanup(50);
      }, 700);
      win.addEventListener("unload", () => win.clearTimeout(earlyCleanupTimer), { once: true });
    }

    const wrapOpenPreferences = () => {
      try {
        if (typeof win.openPreferences === "function" && !win.__lcOpenPrefsWrapped) {
          const origOpenPreferences = win.openPreferences.bind(win);
          win.openPreferences = function lcOpenPreferences(paneID, extraArgs) {
            const targetPane =
              !paneID || paneID === "paneGeneral" || paneID === "paneSync" ? "paneHome" : paneID;
            return origOpenPreferences(targetPane, extraArgs);
          };
          win.__lcOpenPrefsWrapped = true;
        }
      } catch {}
    };
    wrapOpenPreferences();

    attachRebranderToDoc(win.document);

    const setupFeatures = () => {
      wrapOpenPreferences();
      const doc = win.document;
      if (!win.gBrowser || !win.gBrowser.tabContainer) return;

      const now = Date.now();
      for (const t of win.gBrowser.tabs) {
        t.__lcLastActive = now;
        syncTabAlwaysActiveAttr(t);
        enforceMinimalTabIcon(t);
      }

      // --- 4.0 Chrome-style плавное перетаскивание вкладок через pointer capture по всему окну браузера ---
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

        // Двухслойное высокочастотное отслеживание курсора при перетаскивании вкладки:
        //  1) внутри окна — прозрачный полнооконный щит #lc-drag-shield с pointer capture:
        //     pointermove приходит в chrome-документ с 0 мс задержки, даже поверх веб-страницы (<browser>);
        //  2) за пределами окна (рабочий стол, панель задач, выше заголовка, 2-й монитор)
        //     или при любом срыве DOM-событий — прямой опрос аппаратного курсора Win32 GetCursorPos
        //     и физической ЛКМ GetAsyncKeyState через vault-server (~2.8 мс RTT, быстрее кадра VSync).
        // Вкладка идёт строго 1-в-1 за курсором по X без дрейфа и не залипает при отпускании за окном.
        const HW_CURSOR_URL = `${LC_SERVER_ORIGIN}/api/system/cursor`;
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

            // Непрерывный VSync-цикл на время удержания ЛКМ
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

            // Страховочный таймер: при обычном VSync rAF ничего не делает, но если окно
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

      // Отслеживаем активность вкладок, отложенно сбрасываем WebRender-слои у покинутой вкладки
      // (без ре-растеризации при быстром Ctrl+Tab), пробуждаем мягко-замороженные и обновляем контекст
      let lastSelectedTab = win.gBrowser?.selectedTab || null;
      let prevTabLayerTimer = null;
      let prevTabLayerTarget = null;
      win.gBrowser.tabContainer.addEventListener("TabSelect", (ev) => {
        lastUserActivityAt = Date.now();
        if (win.windowState !== win.STATE_MINIMIZED) {
          applyTargetFrameRate(lastActiveMonitorHz > 0 ? lastActiveMonitorHz : -1);
        }
        const prev = lastSelectedTab;
        const tab = ev.target;
        if (prevTabLayerTimer) {
          win.clearTimeout(prevTabLayerTimer);
          prevTabLayerTimer = null;
          prevTabLayerTarget = null;
        }
        if (prev && prev !== tab && !prev.selected && !prev.closing) {
          if (win.windowState === win.STATE_MINIMIZED) {
            try { prev.linkedBrowser?.preserveLayers?.(false); } catch {}
          } else {
            prevTabLayerTarget = prev;
            prevTabLayerTimer = win.setTimeout(() => {
              prevTabLayerTimer = null;
              const target = prevTabLayerTarget;
              prevTabLayerTarget = null;
              if (
                target &&
                !win.closed &&
                !target.selected &&
                !target.closing &&
                target.linkedBrowser
              ) {
                try { target.linkedBrowser.preserveLayers?.(false); } catch {}
              }
            }, 4500);
          }
        }
        lastSelectedTab = tab || null;
        let wasSleepingOrDeactivated = false;
        if (tab) {
          wasSleepingOrDeactivated =
            tab.hasAttribute("lc-soft-frozen") ||
            tab.hasAttribute("lc-sleeping") ||
            tab.hasAttribute("lc-min-deactivated");
          tab.__lcLastActive = Date.now();
          wakeSoftFrozenTab(tab);
          if (
            win.windowState !== win.STATE_MINIMIZED &&
            !tab.hasAttribute("pending") &&
            tab.linkedBrowser
          ) {
            try {
              tab.linkedBrowser.docShellIsActive = true;
              tab.linkedBrowser.preserveLayers?.(true);
            } catch {}
          }
          syncTabAlwaysActiveAttr(tab);
          enforceMinimalTabIcon(tab);
        }
        if (!win.__lcOpeningUrlContextLock) {
          pushEngineContext(win, { force: true, user_idle_ms: 0 });
        }
      });

      win.gBrowser.tabContainer.addEventListener("TabOpen", (ev) => {
        lastUserActivityAt = Date.now();
        if (ev.target) {
          ev.target.__lcLastActive = Date.now();
          enforceMinimalTabIcon(ev.target);
          win.setTimeout(() => enforceMinimalTabIcon(ev.target), 60);
        }
        if (win.__lcOpeningUrlContextLock) return;
        // Не включаем navigating: true для about:home / about:newtab / about:blank / 127.0.0.1:8765,
        // чтобы не сбрасывать is_calm_idle и не активировать in_cpu_nav на пустых/домашних вкладках!
        const openUri = ev.target?.linkedBrowser?.currentURI?.spec || "";
        if (openUri && !isCalmNonNavUri(openUri)) {
          pushEngineContext(win, { navigating: true, force: true });
        } else if (!win.gBrowser?.selectedBrowser?.__lcActiveNavTargetUri) {
          pushEngineContext(win, { navigating: false });
        }
      });

      let soundStopDebounceTimer = null;
      win.gBrowser.tabContainer.addEventListener("TabAttrModified", (ev) => {
        const changed = ev.detail && ev.detail.changed;
        if (Array.isArray(changed)) {
          if (changed.includes("soundplaying")) {
            const tab = ev.target;
            const isNowPlaying = Boolean(
              tab && (tab.soundPlaying || tab.hasAttribute("soundplaying"))
            );
            if (isNowPlaying) {
              if (soundStopDebounceTimer) {
                win.clearTimeout(soundStopDebounceTimer);
                soundStopDebounceTimer = null;
              }
              if (win.windowState === win.STATE_MINIMIZED && tab && !tab.hasAttribute("pending")) {
                try {
                  if (tab.linkedBrowser) tab.linkedBrowser.docShellIsActive = true;
                } catch {}
                tab.removeAttribute("lc-min-deactivated");
              }
              pushEngineContext(win, { force: true });
            } else {
              if (soundStopDebounceTimer) {
                win.clearTimeout(soundStopDebounceTimer);
              }
              soundStopDebounceTimer = win.setTimeout(() => {
                soundStopDebounceTimer = null;
                if (!win.closed) {
                  if (win.windowState === win.STATE_MINIMIZED && areAllBrowserWindowsMinimized()) {
                    applyMinimizedTabStates(win);
                  }
                  pushEngineContext(win);
                }
              }, 3500);
            }
          }
          const hasImage = changed.includes("image");
          const hasLabel = changed.includes("label");
          if (hasImage || hasLabel) {
            const tab = ev.target;
            const curUri = tab?.linkedBrowser?.currentURI?.spec || "";
            if (hasImage || curUri.startsWith("about:")) {
              enforceMinimalTabIcon(tab);
            }
            if (hasImage || (tab && tab.__lcLastUri !== curUri)) {
              if (tab) tab.__lcLastUri = curUri;
              syncTabAlwaysActiveAttr(tab);
            }
          }
        }
      });

      // --- Защита от всплеска ОЗУ 500 МБ при сворачивании/разворачивании из трея (включая медиа-вкладки) ---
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
          const resp = await fetch(`${LC_SERVER_ORIGIN}/api/engine/purge`, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ mode, exclude_pids: [] }),
          });
          if (resp && resp.ok) {
            invalidateRustMemCache();
            return await resp.json().catch(() => null);
          }
        } catch {}
        return null;
      };

      const handleWindowStateChange = (fromFocus = false) => {
        const isMin = win.windowState === win.STATE_MINIMIZED;
        if (isMin && !wasMinimized) {
          wasMinimized = true;
          lastBlurAt = Date.now();
          clearTrayTimers();
          if (ctxDebounceTimer) {
            win.clearTimeout(ctxDebounceTimer);
            ctxDebounceTimer = null;
          }
          if (prevTabLayerTimer) {
            win.clearTimeout(prevTabLayerTimer);
            prevTabLayerTimer = null;
            prevTabLayerTarget = null;
          }
          if (tabCloseTrimTimer) {
            win.clearTimeout(tabCloseTrimTimer);
            tabCloseTrimTimer = null;
          }
          stopAppMenuLiveTimer();
          try { win.__lcCancelPostLoadSettle?.(); } catch {}
          const allMin = areAllBrowserWindowsMinimized();
          pushEngineContext(win, {
            focused: !allMin && Boolean(Services.focus?.activeWindow),
            minimized: allMin,
            force: true,
          });
          if (!allMin) {
            applyMinimizedTabStates(win);
            return;
          }
          const hasAudOnMin = hasAnyAudibleTab();
          // R3: НИКОГДА не переводим layout.frame_rate в 1 при сворачивании (сохраняем -1 Hardware VSync).
          applyTargetFrameRate(-1);
          for (const bw of Services.wm.getEnumerator("navigator:browser")) {
            applyMinimizedTabStates(bw);
          }
          // Без звука: ~450мс settle -> purge("tray_minimize"),
          // а тяжёлый minimizeMemoryUsageSafe() запускаем ТОЛЬКО если после trim осталось > 220 МБ
          // (при <= 220 МБ Rust NtSuspendProcess + FullEmpty сжимают всё на 0% CPU без 3-проходного GC).
          // При активном звуке: пропускаем minimizeMemoryUsageSafe() и ждём ~1500мс для аудио-буфера -> purge("minimized_audible").
          if (!hasAudOnMin) {
            trayMinTimer = win.setTimeout(async () => {
              trayMinTimer = null;
              if (win.closed || win.windowState !== win.STATE_MINIMIZED || !areAllBrowserWindowsMinimized()) return;
              const purgeRes = await runTrayPurge(hasAnyAudibleTab() ? "minimized_audible" : "tray_minimize");
              if (win.closed || win.windowState !== win.STATE_MINIMIZED || !areAllBrowserWindowsMinimized()) return;
              if (hasAnyAudibleTab()) return;
              let curPriv =
                purgeRes && purgeRes.after_priv_ws_bytes > 0
                  ? purgeRes.after_priv_ws_bytes
                  : purgeRes?.after_ws_bytes || 0;
              if (curPriv <= 0) {
                const snap = await fetchRustEngineMemorySummary(false);
                if (win.closed || win.windowState !== win.STATE_MINIMIZED || !areAllBrowserWindowsMinimized()) return;
                curPriv = snap && snap.private_ws_bytes > 0 ? snap.private_ws_bytes : snap?.working_set_bytes || 0;
              }
              if (!hasAnyAudibleTab() && curPriv > 220 * 1024 * 1024) {
                const compacted = await minimizeMemoryUsageSafe("tray_minimize");
                if (compacted && !win.closed && win.windowState === win.STATE_MINIMIZED && areAllBrowserWindowsMinimized()) {
                  await runTrayPurge(hasAnyAudibleTab() ? "minimized_audible" : "tray_minimize");
                }
              }
            }, 450);
          } else {
            trayMinTimer = win.setTimeout(async () => {
              trayMinTimer = null;
              if (win.closed || win.windowState !== win.STATE_MINIMIZED || !areAllBrowserWindowsMinimized()) return;
              await runTrayPurge(hasAnyAudibleTab() ? "minimized_audible" : "tray_minimize");
            }, 1500);
          }
          // Через 15с в трее (только без звука, вне 4..12с окна покоя): сбрасываем WS через Rust governor при > 55 МБ.
          // При активном звуке пропускаем (governor.tick() сам удерживает minimized_audible и не мешает восстановлению).
          if (!hasAudOnMin) {
            trayMinLateTimer = win.setTimeout(async () => {
              trayMinLateTimer = null;
              if (win.closed || win.windowState !== win.STATE_MINIMIZED || !areAllBrowserWindowsMinimized()) return;
              if (hasAnyAudibleTab()) return;
              const snap = await fetchRustEngineMemorySummary(true);
              if (win.closed || win.windowState !== win.STATE_MINIMIZED || !areAllBrowserWindowsMinimized()) return;
              if (hasAnyAudibleTab()) return;
              const curPriv = snap && snap.private_ws_bytes > 0 ? snap.private_ws_bytes : snap?.working_set_bytes || 0;
              if (curPriv > 55 * 1024 * 1024) {
                await runTrayPurge("tray_minimize");
              }
            }, 15000);
          }
          // Пока окно в трее, каждые 45с сбрасываем накопившийся Commit через Rust governor
          // только если память реально выросла > 75 МБ (или > 96 МБ при активном звуке)
          trayMaintainTimer = win.setInterval(async () => {
            if (win.closed || win.windowState !== win.STATE_MINIMIZED || !areAllBrowserWindowsMinimized()) {
              if (trayMaintainTimer) {
                win.clearInterval(trayMaintainTimer);
                trayMaintainTimer = null;
              }
              return;
            }
            const snap = await fetchRustEngineMemorySummary(true);
            const curPriv = snap && snap.private_ws_bytes > 0 ? snap.private_ws_bytes : snap?.working_set_bytes || 0;
            const audNow = hasAnyAudibleTab();
            const maintainLimit = audNow ? 96 * 1024 * 1024 : 75 * 1024 * 1024;
            if (curPriv > maintainLimit) {
              await runTrayPurge(audNow ? "minimized_audible" : "tray_minimize");
            }
          }, 45000);
        } else if (!isMin && wasMinimized) {
          wasMinimized = false;
          lastBlurAt = 0;
          lastUserActivityAt = Date.now();
          clearTrayTimers();
          // Синхронно на 0 мс восстанавливаем Hardware VSync (-1) и активную вкладку + принудительный кадр/компоновку!
          lastAppliedFrameRate = -1;
          try { Services.prefs.setIntPref("layout.frame_rate", -1); } catch {}
          applyTargetFrameRate(-1);
          restoreWindowActiveTab(win);
          try {
            const selBr = win.gBrowser?.selectedBrowser;
            if (selBr) {
              selBr.docShellIsActive = true;
              selBr.preserveLayers?.(true);
            }
            void win.document?.documentElement?.getBoundingClientRect();
            win.requestAnimationFrame?.(() => {
              if (win.closed || win.windowState === win.STATE_MINIMIZED) return;
              try {
                const br = win.gBrowser?.selectedBrowser;
                if (br) {
                  br.docShellIsActive = true;
                  br.preserveLayers?.(true);
                }
                void win.document?.documentElement?.getBoundingClientRect();
              } catch {}
            });
          } catch {}
          // Мгновенно (0 мс) снимаем свёрнутые MIN-квоты и возвращаем MEMORY_PRIORITY_NORMAL БЕЗ EmptyWorkingSet!
          pushEngineContext(win, { focused: true, minimized: false, just_restored: true, force: true });
          // Обновляем счётчик меню без агрессивного trim на 40/400мс (убирает 5-секундный фриз при переключении вкладок!)
          trayRestoreTimer1 = win.setTimeout(() => {
            trayRestoreTimer1 = null;
            if (!win.closed && win.windowState !== win.STATE_MINIMIZED) {
              refreshMemoryBtn(true);
            }
          }, 450);
          // Единственная страховка на +1200мс ТОЛЬКО при реальном всплеске > 250 МБ
          trayRestoreTimer2 = win.setTimeout(async () => {
            trayRestoreTimer2 = null;
            if (isTabDragActive(win) || win.windowState === win.STATE_MINIMIZED) return;
            const snap = await fetchRustEngineMemorySummary(true);
            const curPriv = snap && snap.private_ws_bytes > 0 ? snap.private_ws_bytes : snap?.working_set_bytes || 0;
            if (curPriv > 250 * 1024 * 1024) {
              await runTrayPurge("tray_restore");
            }
            refreshMemoryBtn(true);
          }, 1200);
        } else if (fromFocus && !isMin) {
          lastBlurAt = 0;
          lastUserActivityAt = Date.now();
          applyTargetFrameRate(lastActiveMonitorHz > 0 ? lastActiveMonitorHz : -1);
          if (focusTrimTimer) {
            win.clearTimeout(focusTrimTimer);
            focusTrimTimer = null;
          }
          restoreWindowActiveTab(win);
          // Обычный возврат фокуса (не из свёрнутого трея): НИКОГДА не отправляем just_restored / tray_restore,
          // чтобы focus_grace защитил клики пользователя (Play/переключение треков) и сохранил hot_floor_ws!
          // Используем debounced force-sync для обновления Hz при переключении между окнами на разных мониторах.
          scheduleContextSync(60, { focused: true, minimized: false, force: true });
        }
      };

      let ctxDebounceTimer = null;
      let monitorCheckTimer = null;
      let lastScreenSig = `${win.screen?.left ?? 0}:${win.screen?.top ?? 0}:${win.screen?.width ?? 0}x${win.screen?.height ?? 0}:${win.devicePixelRatio || 1}`;
      const scheduleContextSync = (delayMs = 100, overrides = { force: true }) => {
        if (ctxDebounceTimer) win.clearTimeout(ctxDebounceTimer);
        ctxDebounceTimer = win.setTimeout(() => {
          ctxDebounceTimer = null;
          if (!win.closed) {
            pushEngineContext(win, overrides);
          }
        }, delayMs);
      };
      const scheduleMonitorChangeCheck = () => {
        if (monitorCheckTimer) win.clearTimeout(monitorCheckTimer);
        monitorCheckTimer = win.setTimeout(() => {
          monitorCheckTimer = null;
          if (win.closed || win.windowState === win.STATE_MINIMIZED) return;
          const sig = `${win.screen?.left ?? 0}:${win.screen?.top ?? 0}:${win.screen?.width ?? 0}x${win.screen?.height ?? 0}:${win.devicePixelRatio || 1}`;
          if (sig !== lastScreenSig) {
            lastScreenSig = sig;
            pushEngineContext(win, { force: true });
          }
        }, 140);
      };

      win.addEventListener("sizemodechange", () => handleWindowStateChange(false));
      doc.addEventListener("visibilitychange", () => handleWindowStateChange(false));
      const onFullscreenStateChange = () => {
        if (!win.closed) pushEngineContext(win);
      };
      doc.addEventListener("fullscreenchange", onFullscreenStateChange);
      win.addEventListener("activate", () => handleWindowStateChange(true));
      win.addEventListener("focus", () => handleWindowStateChange(true));
      win.addEventListener("blur", () => {
        lastBlurAt = Date.now();
        if (win.windowState === win.STATE_MINIMIZED || areAllBrowserWindowsMinimized()) {
          handleWindowStateChange(false);
        } else {
          if (ctxDebounceTimer) win.clearTimeout(ctxDebounceTimer);
          ctxDebounceTimer = win.setTimeout(() => {
            ctxDebounceTimer = null;
            if (win.closed) return;
            if (win.windowState === win.STATE_MINIMIZED || areAllBrowserWindowsMinimized()) {
              handleWindowStateChange(false);
              return;
            }
            pushEngineContext(win, {
              focused: Boolean(Services.focus?.activeWindow),
              minimized: false,
              force: false,
            });
          }, 60);
        }
      });
      win.addEventListener("MozUpdateWindowPos", scheduleMonitorChangeCheck);
      win.addEventListener("resize", scheduleMonitorChangeCheck);

      // Без глобальных per-input HTTP POST-будильников (без pointermove/wake-событий):
      // Rust governor считывает Win32 GetLastInputInfo() нативно, а layout.frame_rate остаётся -1 (Hardware VSync).

      // Автоматическая НЕБЛОКИРУЮЩАЯ выгрузка ОЗУ при закрытии любой вкладки (с дебаунсом 1200мс):
      // При > 105 МБ или <= 1 вкладке делает мягкий асинхронный `heap-minimize` (если нет звука) и `mode: "post_load"`
      // purge в Rust-движке (затрагивает и единый общий контент-процесс, в отличие от `"background"`).
      let tabCloseTrimTimer = null;
      win.gBrowser.tabContainer.addEventListener("TabClose", (ev) => {
        const closedBcId = ev?.target?.linkedBrowser?.browsingContext?.id;
        if (typeof closedBcId === "number" && closedBcId > 0) {
          activeVideoByBcId.delete(closedBcId);
        }
        pushEngineContext(win);
        if (tabCloseTrimTimer) win.clearTimeout(tabCloseTrimTimer);
        tabCloseTrimTimer = win.setTimeout(async () => {
          tabCloseTrimTimer = null;
          if (
            win.closed ||
            win.windowState === win.STATE_MINIMIZED ||
            areAllBrowserWindowsMinimized() ||
            isTabDragActive(win)
          ) {
            return;
          }
          if (win.gBrowser?.selectedBrowser?.webProgress?.isLoadingDocument) return;
          pushEngineContext(win);
          const snap = await fetchRustEngineMemorySummary(true);
          if (
            win.closed ||
            win.windowState === win.STATE_MINIMIZED ||
            areAllBrowserWindowsMinimized() ||
            isTabDragActive(win)
          ) {
            return;
          }
          if (win.gBrowser?.selectedBrowser?.webProgress?.isLoadingDocument) return;
          const curPriv =
            snap && snap.private_ws_bytes > 0 ? snap.private_ws_bytes : snap?.working_set_bytes || 0;
          const tabCount = win.gBrowser?.tabs?.length || 0;
          if (curPriv > 105 * 1024 * 1024 || tabCount <= 1) {
            await fetch(`${LC_SERVER_ORIGIN}/api/engine/purge`, {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ mode: "post_load", exclude_pids: [] }),
            }).catch(() => {});
            invalidateRustMemCache();
          }
          refreshMemoryBtn(true);
        }, 1200);
      });

      // Начальная отправка контекста в Rust-губернатор (и учёт начального CLI URL до подключения postLoadProgressListener)
      let navFallbackTimer = null;
      {
        let cliUrl = "";
        try {
          const arg0 = win.arguments && win.arguments[0];
          if (typeof arg0 === "string") {
            cliUrl = arg0.trim();
          } else if (arg0 && typeof arg0.data === "string") {
            cliUrl = arg0.data.trim();
          } else if (arg0 && typeof Ci !== "undefined" && Ci.nsISupportsString) {
            try {
              const qi = arg0.QueryInterface(Ci.nsISupportsString);
              if (qi && typeof qi.data === "string") cliUrl = qi.data.trim();
            } catch {}
          }
        } catch {}
        const selBrowser = win.gBrowser?.selectedBrowser;
        const curSpec = String(selBrowser?.currentURI?.spec || "").trim();
        const isLoading = Boolean(selBrowser?.webProgress?.isLoadingDocument);
        const startupTarget = curSpec && curSpec !== "about:blank" ? curSpec : cliUrl;
        const isExternalHttp = Boolean(
          startupTarget &&
            /^https?:\/\//i.test(startupTarget) &&
            !isCalmNonNavUri(startupTarget)
        );
        const isInitialExternalLoad =
          isExternalHttp &&
          (isLoading || !curSpec || curSpec === "about:blank");
        if (isInitialExternalLoad) {
          if (selBrowser && !selBrowser.__lcActiveNavTargetUri) {
            selBrowser.__lcActiveNavTargetUri = startupTarget;
          }
          pushEngineContext(win, { navigating: true, force: true });
          win.setTimeout(() => {
            if (!win.closed) pushEngineContext(win);
          }, 150);
          navFallbackTimer = win.setTimeout(() => {
            navFallbackTimer = null;
            if (
              win.closed ||
              win.windowState === win.STATE_MINIMIZED ||
              areAllBrowserWindowsMinimized()
            ) {
              return;
            }
            if (selBrowser) selBrowser.__lcActiveNavTargetUri = "";
            pushEngineContext(win, { navigating: false, force: true });
            schedulePostLoadSettle(true, false);
          }, 8000);
        } else {
          pushEngineContext(win, { force: true });
        }
      }
      const extRemoteEnabled = (() => {
        try {
          return Services.prefs.getBoolPref("extensions.webextensions.remote", false);
        } catch {
          return false;
        }
      })();
      if (extRemoteEnabled) {
        const extPidTimer = win.setTimeout(() => {
          getCachedProcInfo(true)
            .then(() => pushEngineContext(win))
            .catch(() => {});
        }, 2000);
        win.addEventListener("unload", () => win.clearTimeout(extPidTimer), { once: true });
      }

      applyUrlbarThemeToWindow(win, currentTheme);
      hookUrlbarSearchSwitcherForWindow(win);
      enforceIncognitoWindowHardening(win);

      {
        const urlbarEl =
          win.gURLBar?.inputField ||
          doc.getElementById("urlbar-input") ||
          doc.getElementById("urlbar");
        if (urlbarEl && !urlbarEl.__lcLazySearchHooked) {
          urlbarEl.__lcLazySearchHooked = true;
          const windowSetupAt = Date.now();
          const onUrlbarInteract = () => {
            ensureLittleChromeSearchEnginesLazy();
          };
          const onUrlbarFocus = () => {
            if (!win.gBrowserInit?.delayedStartupFinished && Date.now() - windowSetupAt < 2000) {
              return;
            }
            ensureLittleChromeSearchEnginesLazy();
          };
          urlbarEl.addEventListener("input", onUrlbarInteract, { passive: true });
          urlbarEl.addEventListener("pointerdown", onUrlbarInteract, { passive: true });
          urlbarEl.addEventListener("focus", onUrlbarFocus, { passive: true });
        }
      }

      // Кнопка авто-прокрутки (СКМ `#autoscroller`): плавно следует за курсором мыши на VSync,
      // полностью скрывает системный курсор через AGENT_SHEET (parent + content) и надёжно восстанавливает его!
      {
        let activeAutoScrollPopup = null;
        let autoScrollRaf = 0;
        let autoScrollCheckTimer = 0;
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

        const onAutoScrollBlur = () => {
          detachAutoScrollFollower();
        };

        const onAutoScrollKeyDown = (ev) => {
          if (ev.key === "Escape") {
            detachAutoScrollFollower();
          }
        };

        const onAutoScrollMouseDown = () => {
          const p = activeAutoScrollPopup || doc.getElementById("autoscroller");
          if (!p || (p.state !== "open" && p.state !== "showing")) {
            detachAutoScrollFollower();
            return;
          }
          if (autoScrollCheckTimer) {
            win.clearTimeout(autoScrollCheckTimer);
          }
          autoScrollCheckTimer = win.setTimeout(() => {
            autoScrollCheckTimer = 0;
            const cur = activeAutoScrollPopup || doc.getElementById("autoscroller");
            if (!cur || (cur.state !== "open" && cur.state !== "showing")) {
              detachAutoScrollFollower();
            }
          }, 60);
        };

        const detachAutoScrollListenersOnly = () => {
          win.removeEventListener("mousemove", onAutoScrollMouseMove, true);
          win.removeEventListener("pointermove", onAutoScrollMouseMove, true);
          win.removeEventListener("blur", onAutoScrollBlur, true);
          win.removeEventListener("keydown", onAutoScrollKeyDown, true);
          win.removeEventListener("mousedown", onAutoScrollMouseDown, true);
          if (autoScrollCheckTimer) {
            win.clearTimeout(autoScrollCheckTimer);
            autoScrollCheckTimer = 0;
          }
          if (autoScrollRaf) {
            win.cancelAnimationFrame(autoScrollRaf);
            autoScrollRaf = 0;
          }
          activeAutoScrollPopup = null;
          autoScrollHasPos = false;
        };

        const detachAutoScrollFollower = () => {
          detachAutoScrollListenersOnly();
          const wasActive = activeAutoscrollWindows.delete(win);
          if (wasActive && activeAutoscrollWindows.size === 0) {
            setAutoscrollCursorHidden(false);
          }
        };

        doc.addEventListener(
          "popupshown",
          (ev) => {
            const p = ev.target;
            if (!p || p.id !== "autoscroller") return;
            detachAutoScrollListenersOnly();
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
            win.addEventListener("blur", onAutoScrollBlur, true);
            win.addEventListener("keydown", onAutoScrollKeyDown, true);
            win.addEventListener("mousedown", onAutoScrollMouseDown, true);
            activeAutoscrollWindows.add(win);
            setAutoscrollCursorHidden(true);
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
      // (без повторных DOM-мутаций и без каскадных ?fresh=1 запросов при каждом открытии меню!)
      let lastAppMenuMemFetchAt = 0;
      const syncAppMenuCustomItems = () => {
        for (const id of ["appMenu-bookmarks-button", "appMenu-library-bookmarks-button"]) {
          const el = doc.getElementById(id);
          if (el && !el.hidden) {
            el.hidden = true;
            el.style.setProperty("display", "none", "important");
          }
        }
        const existingMemBtn = doc.getElementById("appMenu-lc-memory-button");
        const existingTrBtn = doc.getElementById("appMenu-lc-translate-button");
        if (existingMemBtn && existingTrBtn) {
          return;
        }
        const mainView = doc.getElementById("appMenu-mainView");
        const body = mainView?.querySelector(".panel-subview-body") || mainView;
        if (!body) return;

        const anchor =
          doc.getElementById("appMenu-find-button2") ||
          doc.getElementById("appMenu-find-button") ||
          doc.getElementById("appMenu-print-button2") ||
          doc.getElementById("appMenu-settings-button");

        let mBtn = existingMemBtn;
        if (!mBtn) {
          mBtn = doc.createXULElement("toolbarbutton");
          mBtn.id = "appMenu-lc-memory-button";
          mBtn.className = "subviewbutton subviewbutton-iconic";
          mBtn.setAttribute("image", BROOM_ICON_SVG);
          mBtn.setAttribute("closemenu", "none");
          mBtn.setAttribute(
            "label",
            lastMemSnap && lastMemSnap.displayBytes > 0
              ? `Очистить память · ${formatRam(lastMemSnap.displayBytes)}`
              : "Очистить память"
          );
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

        if (!existingTrBtn) {
          const tBtn = doc.createXULElement("toolbarbutton");
          tBtn.id = "appMenu-lc-translate-button";
          tBtn.className = "subviewbutton";
          tBtn.setAttribute("label", "🌐 Перевести страницу");
          tBtn.setAttribute("tooltiptext", "Перевести текущую страницу целиком на выбранный язык");
          tBtn.addEventListener("command", () => {
            try { win.PanelUI?.hide?.(); } catch {}
            fetch(`${LC_SERVER_ORIGIN}/api/system/command`, {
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
      let appMenuLiveTimer = null;
      const getAppMenuPopup = () => win.PanelUI?.panel || doc.getElementById("appMenu-popup");
      const stopAppMenuLiveTimer = () => {
        if (appMenuLiveTimer) {
          win.clearInterval(appMenuLiveTimer);
          appMenuLiveTimer = null;
        }
      };
      const startAppMenuLiveTimer = () => {
        syncAppMenuCustomItems();
        const nowTs = Date.now();
        if (nowTs - lastAppMenuMemFetchAt >= 3000) {
          lastAppMenuMemFetchAt = nowTs;
          refreshMemoryBtn(false);
        }
        if (appMenuLiveTimer) return;
        appMenuLiveTimer = win.setInterval(() => {
          const popup = getAppMenuPopup();
          if (
            win.closed ||
            win.windowState === win.STATE_MINIMIZED ||
            areAllBrowserWindowsMinimized() ||
            !popup ||
            popup.state === "closed"
          ) {
            stopAppMenuLiveTimer();
            return;
          }
          lastAppMenuMemFetchAt = Date.now();
          refreshMemoryBtn(false);
        }, 5000);
      };
      const attachAppMenuPopupListeners = () => {
        const popup = getAppMenuPopup();
        if (popup && !popup.__lcHideBmAttached) {
          popup.__lcHideBmAttached = true;
          popup.addEventListener("popupshowing", syncAppMenuCustomItems);
          popup.addEventListener("popupshown", startAppMenuLiveTimer);
          popup.addEventListener("popuphiding", stopAppMenuLiveTimer);
          popup.addEventListener("popuphidden", stopAppMenuLiveTimer);
        }
      };
      attachAppMenuPopupListeners();
      // Единый лёгкий capture-слушатель только на случай ленивой инициализации #appMenu-popup (Инкогнито)
      if (!doc.__lcAppMenuDocCaptureAttached) {
        doc.__lcAppMenuDocCaptureAttached = true;
        doc.addEventListener(
          "popupshowing",
          (ev) => {
            const t = ev.target;
            if (!t || t.id !== "appMenu-popup") return;
            attachAppMenuPopupListeners();
            syncAppMenuCustomItems();
          },
          true
        );
      }

      // --- 4.1 Карточка ОЗУ при наведении на вкладку ---
      let lastHoveredTab = null;
      let tabHoverDebounceTimer = null;
      const tabMemRowCache = new WeakMap();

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
        const cached = tabMemRowCache.get(tab);
        const nowTs = Date.now();
        if (cached && nowTs - cached.at < 3500) {
          if (row.getAttribute("data-level") !== cached.info.level) {
            row.setAttribute("data-level", cached.info.level);
          }
          if (label && label.textContent !== cached.info.text) {
            label.textContent = cached.info.text;
          }
          return;
        }
        row.removeAttribute("data-level");
        if (label) {
          label.textContent = "Использование памяти: …";
        }
        const info = await computeTabMemory(win, tab);
        if (!info) return;
        tabMemRowCache.set(tab, { info, at: Date.now() });
        if (lastHoveredTab !== tab) return;
        if (row.getAttribute("data-level") !== info.level) {
          row.setAttribute("data-level", info.level);
        }
        if (label && label.textContent !== info.text) {
          label.textContent = info.text;
        }
      }

      function scheduleTabMemoryUpdate(tab, immediate = false) {
        if (!tab) return;
        if (tabHoverDebounceTimer) {
          win.clearTimeout(tabHoverDebounceTimer);
          tabHoverDebounceTimer = null;
        }
        if (immediate) {
          updateForTab(tab);
          return;
        }
        tabHoverDebounceTimer = win.setTimeout(() => {
          tabHoverDebounceTimer = null;
          if (!win.closed && lastHoveredTab === tab && !isTabDragActive(win)) {
            updateForTab(tab);
          }
        }, 220);
      }

      win.gBrowser.tabContainer.addEventListener("TabHoverStart", (ev) => {
        if (isTabDragActive(win)) return;
        const tab = ev.target && ev.target.closest ? ev.target.closest(".tabbrowser-tab") : null;
        if (!tab) return;
        lastHoveredTab = tab;
        scheduleTabMemoryUpdate(tab, false);
      });

      win.gBrowser.tabContainer.addEventListener("TabHoverEnd", () => {
        if (tabHoverDebounceTimer) {
          win.clearTimeout(tabHoverDebounceTimer);
          tabHoverDebounceTimer = null;
        }
      });

      const panel = doc.getElementById("tab-preview-panel");
      if (panel) {
        panel.addEventListener("popupshowing", (ev) => {
          if (isTabDragActive(win)) {
            ev.preventDefault();
            return;
          }
          if (lastHoveredTab) {
            const cached = tabMemRowCache.get(lastHoveredTab);
            if (cached && Date.now() - cached.at < 3500) {
              scheduleTabMemoryUpdate(lastHoveredTab, true);
            } else {
              scheduleTabMemoryUpdate(lastHoveredTab, false);
            }
          }
        });
      }

      win.addEventListener(
        "unload",
        () => {
          if (tabHoverDebounceTimer) {
            win.clearTimeout(tabHoverDebounceTimer);
            tabHoverDebounceTimer = null;
          }
        },
        { once: true }
      );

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
            await discardTabWithStats(win, targetTab, null, false, { allowSwitchSelected: true });
            if (!hasAnyAudibleTab()) {
              await minimizeMemoryUsageSafe("manual_discard");
            }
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

      const runMemoryClean = async (source = "manual") => {
        if (memCleanBusy) return null;
        memCleanBusy = true;
        const startedAt = Date.now();
        const isAuto = source === "auto";
        const isWinMinimized = win.windowState === win.STATE_MINIMIZED;
        if (!(isAuto && isWinMinimized)) {
          setMenuMemVisual("⏳ Очистка памяти…", "busy");
          await sleepMs(60);
        }

        let res = null;
        try {
          res = await minimizeMemoryNow(true, {
            skipHeapMinimizeIfAudible: isAuto,
            isAutoClean: isAuto,
          });
          if (!(isAuto && isWinMinimized)) {
            const elapsed = Date.now() - startedAt;
            if (elapsed < 750) {
              await sleepMs(750 - elapsed);
            }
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
          if (isAuto) {
            fetch(`${LC_SERVER_ORIGIN}/api/engine/autoclean`, {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ last_summary: summaryText }),
            }).catch(() => {});
          }
          if (!isWinMinimized) {
            memFlashUntil = Date.now() + 2400;
            setMenuMemVisual(`✓ Очищено: ${summaryText}`, "flash");
            notifyAutoCleanUI();
          } else if (hasOpenOptionsPage()) {
            notifyAutoCleanUI();
          }
          invalidateRustMemCache();
          if (!isWinMinimized) {
            win.setTimeout(() => {
              if (Date.now() >= memFlashUntil - 50) {
                setMenuMemVisual(
                  lastMemSnap ? `Очистить память · ${formatRam(lastMemSnap.displayBytes)}` : "Очистить память",
                  ""
                );
                if (!win.closed && win.windowState !== win.STATE_MINIMIZED) {
                  refreshMemoryBtn(true);
                }
              }
            }, 2400);
          }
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
          const nextLabel = `Очистить память · ${formatRam(displayBytes)}`;
          if (btn.getAttribute("label") !== nextLabel) {
            setMenuMemVisual(nextLabel, "");
          }
          const nextTip =
            `LittleChrome Memory Saver (Rust Engine)\n` +
            `ОЗУ (Private WS / Диспетчер задач): ${formatRam(displayBytes)}\n` +
            `Общий Working Set: ${formatRam(lastMemSnap.wsBytes)}\n` +
            `Выделено (Private Commit): ${formatRam(lastMemSnap.commitBytes)}`;
          if (btn.getAttribute("tooltiptext") !== nextTip) {
            btn.setAttribute("tooltiptext", nextTip);
          }
        }
      }

      async function refreshMemoryBtn(force = false) {
        const btn = getMenuMemBtn();
        if (!btn) return;
        if (isTabDragActive(win)) return;
        if (win.windowState === win.STATE_MINIMIZED || areAllBrowserWindowsMinimized()) return;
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
          displayBytes = commitBytes;
          wsBytes = displayBytes;
        }
        applyMemSnapToBtn(btn, displayBytes, wsBytes, commitBytes);
      }

      // Однократный неблокирующий пост-нагрузочный декоммит + `post_load` purge:
      // +1500 мс после STATE_STOP, плюс одна опциональная проверка поздней SPA-гидрации на +6000 мс.
      const MB = 1024 * 1024;
      let postLoadSettleTimer = null;
      let postLoadSettleSeq = 0;
      let lastPostShedPrivBytes = 0;

      const isPrefsTabUri = (uri) =>
        typeof uri === "string" &&
        (uri.startsWith("about:preferences") || uri.startsWith("about:settings"));

      const postLoadPurgeOnce = async (fallbackPriv) => {
        let postPriv = fallbackPriv;
        try {
          const pResp = await fetch(`${LC_SERVER_ORIGIN}/api/engine/purge`, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ mode: "post_load", exclude_pids: [] }),
          });
          if (pResp.ok) {
            const pData = await pResp.json().catch(() => null);
            if (
              pData &&
              Number.isFinite(pData.after_priv_ws_bytes) &&
              pData.after_priv_ws_bytes > 0
            ) {
              postPriv = pData.after_priv_ws_bytes;
              applyMemSnapToBtn(
                getMenuMemBtn(),
                postPriv,
                pData.after_ws_bytes || postPriv,
                pData.after_commit_bytes || postPriv
              );
            }
          }
        } catch {}
        invalidateRustMemCache();
        return postPriv;
      };

      let lastAudibleShedAt = 0;
      let lastSpaRouteKey = "";
      let lastSpaSettleAt = 0;

      const extractSpaRouteKey = (spec) => {
        try {
          const u = new URL(spec);
          // Игнорируем смену координат и масштаба карт (/@lat,lng,zoom), чтобы зум/перетаскивание карты не запускали GC!
          const cleanPath = u.pathname.replace(/\/@[-0-9.,a-z]+/gi, "/@");
          return `${u.origin}${cleanPath}`;
        } catch {
          return spec;
        }
      };

      // В открытом окне НЕ вызываем stop-the-world `memory-pressure: heap-minimize`
      // (именно он вызывал 17% CPU-пик и +105 МБ всплеск Parent через 3–4с после загрузки);
      // холодную память без CPU-нагрузки сжимает Rust PulseLru (`postLoadPurgeOnce`).
      const maybeShedBeforePurge = async () => {};

      const cancelPostLoadTimers = () => {
        postLoadSettleSeq++;
        if (postLoadSettleTimer) {
          win.clearTimeout(postLoadSettleTimer);
          postLoadSettleTimer = null;
        }
        if (navFallbackTimer) {
          win.clearTimeout(navFallbackTimer);
          navFallbackTimer = null;
        }
      };
      win.__lcCancelPostLoadSettle = cancelPostLoadTimers;

      const schedulePostLoadSettle = (allowStuckLoad = false, fromSpaLocation = false) => {
        if (postLoadSettleTimer) {
          win.clearTimeout(postLoadSettleTimer);
          postLoadSettleTimer = null;
        }
        const seq = ++postLoadSettleSeq;
        let settleDeferCount = 0;

        const isSettledAndSafe = () =>
          seq === postLoadSettleSeq &&
          !win.closed &&
          win.windowState !== win.STATE_MINIMIZED &&
          !areAllBrowserWindowsMinimized() &&
          !isTabDragActive(win) &&
          (allowStuckLoad || !win.gBrowser?.selectedBrowser?.webProgress?.isLoadingDocument);

        const runLateSpaCheck = async () => {
          postLoadSettleTimer = null;
          if (!isSettledAndSafe()) return;
          try {
            const snap =
              (await fetchRustEngineMemorySummary(false)) ||
              (await fetchRustEngineMemorySummary(true));
            if (!isSettledAndSafe() || !snap || !snap.ok) return;
            const curPriv =
              snap.private_ws_bytes > 0 ? snap.private_ws_bytes : snap.working_set_bytes || 0;
            const activeUri = win.gBrowser?.selectedTab?.linkedBrowser?.currentURI?.spec || "";
            const anyAudible = hasAnyAudibleTab();
            if (!isPrefsTabUri(activeUri) && ((!anyAudible && curPriv > 235 * MB) || (anyAudible && curPriv > 320 * MB))) {
              await maybeShedBeforePurge(curPriv, anyAudible, 320 * MB, fromSpaLocation);
              lastPostShedPrivBytes = await postLoadPurgeOnce(curPriv);
            }
          } catch {}
        };

        const runSettleOnce = async () => {
          postLoadSettleTimer = null;
          if (!isSettledAndSafe()) return;
          if (getWindowUserIdleMs() < 1800 && settleDeferCount < 2) {
            settleDeferCount++;
            postLoadSettleTimer = win.setTimeout(runSettleOnce, 1800);
            return;
          }
          try {
            const snap =
              (await fetchRustEngineMemorySummary(false)) ||
              (await fetchRustEngineMemorySummary(true));
            if (!isSettledAndSafe() || !snap || !snap.ok) return;
            const curPriv =
              snap.private_ws_bytes > 0 ? snap.private_ws_bytes : snap.working_set_bytes || 0;
            const activeUri = win.gBrowser?.selectedTab?.linkedBrowser?.currentURI?.spec || "";
            const anyAudible = hasAnyAudibleTab();

            if (!isPrefsTabUri(activeUri) && ((!anyAudible && curPriv > 235 * MB) || (anyAudible && curPriv > 320 * MB))) {
              await maybeShedBeforePurge(curPriv, anyAudible, 320 * MB, fromSpaLocation);
              lastPostShedPrivBytes = await postLoadPurgeOnce(curPriv);
              if (seq === postLoadSettleSeq && !win.closed) {
                postLoadSettleTimer = win.setTimeout(runLateSpaCheck, anyAudible ? 3500 : 2000);
              }
            }
          } catch {}
        };

        postLoadSettleTimer = win.setTimeout(runSettleOnce, fromSpaLocation ? 3500 : 2500);
      };

      const postLoadProgressListener = {
        onLocationChange(browser, webProgress, request, location) {
          if (!webProgress?.isTopLevel) return;
          const nextSpec = location?.spec || "";
          if (browser && nextSpec) {
            browser.__lcLastTopUri = nextSpec;
          }
          if (browser !== win.gBrowser?.selectedBrowser) return;
          if (!/^https?:\/\//i.test(nextSpec)) return;
          const routeKey = extractSpaRouteKey(nextSpec);
          if (!routeKey || routeKey === lastSpaRouteKey) return;
          lastSpaRouteKey = routeKey;
          const nowTs = Date.now();
          if (!webProgress.isLoadingDocument && nowTs - lastSpaSettleAt >= 10000) {
            lastSpaSettleAt = nowTs;
            schedulePostLoadSettle(true, true);
          }
        },
        onStateChange(browser, webProgress, request, stateFlags) {
          const START = Ci.nsIWebProgressListener.STATE_START;
          const STOP = Ci.nsIWebProgressListener.STATE_STOP;
          const DOC = Ci.nsIWebProgressListener.STATE_IS_DOCUMENT;
          if ((stateFlags & START) && (stateFlags & DOC) && webProgress?.isTopLevel) {
            const navBcId = browser?.browsingContext?.id;
            if (typeof navBcId === "number" && navBcId > 0) {
              activeVideoByBcId.delete(navBcId);
            }
            const isHomeOrNewtab = (u) => /^about:(?:home|newtab)(?:$|[?#])/i.test(String(u || ""));
            const prevUri = browser?.__lcLastTopUri || browser?.currentURI?.spec || "";
            const nextUri = request?.URI?.spec || request?.name || "";
            if (isHomeOrNewtab(prevUri) && nextUri && !isHomeOrNewtab(nextUri) && nextUri !== "about:blank") {
              ensureLittleChromeSearchEnginesLazy();
            }
            if (browser !== win.gBrowser?.selectedBrowser) return;
            if (postLoadSettleTimer) {
              win.clearTimeout(postLoadSettleTimer);
              postLoadSettleTimer = null;
            }
            if (navFallbackTimer) {
              win.clearTimeout(navFallbackTimer);
              navFallbackTimer = null;
            }
            postLoadSettleSeq++;
            const isRealExternalNav = Boolean(nextUri && !isCalmNonNavUri(nextUri));
            if (browser) {
              browser.__lcActiveNavTargetUri = isRealExternalNav ? nextUri : "";
            }
            if (isRealExternalNav) {
              pushEngineContext(win, { navigating: true, force: true });
              win.setTimeout(() => {
                if (!win.closed && win.windowState !== win.STATE_MINIMIZED && !areAllBrowserWindowsMinimized()) {
                  pushEngineContext(win);
                }
              }, 150);
              navFallbackTimer = win.setTimeout(() => {
                navFallbackTimer = null;
                if (
                  win.closed ||
                  win.windowState === win.STATE_MINIMIZED ||
                  areAllBrowserWindowsMinimized()
                ) {
                  return;
                }
                if (browser) browser.__lcActiveNavTargetUri = "";
                pushEngineContext(win, { navigating: false, force: true });
                schedulePostLoadSettle(true, false);
              }, 5500);
            } else {
              pushEngineContext(win, { navigating: false });
            }
          } else if ((stateFlags & STOP) && (stateFlags & DOC) && webProgress?.isTopLevel) {
            if (browser) browser.__lcActiveNavTargetUri = "";
            if (browser !== win.gBrowser?.selectedBrowser) return;
            if (navFallbackTimer) {
              win.clearTimeout(navFallbackTimer);
              navFallbackTimer = null;
            }
            pushEngineContext(win, { navigating: false, force: true });
            schedulePostLoadSettle(false, false);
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
      // Однократное планирование для не-домашней стартовой вкладки (about:home/about:newtab очищается после teardownDevTools)
      const initStartupUri = win.gBrowser?.selectedTab?.linkedBrowser?.currentURI?.spec || "";
      if (initStartupUri !== "about:home" && initStartupUri !== "about:newtab") {
        schedulePostLoadSettle();
      }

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

      // --- 4.4 Двухступенчатый Memory Saver (Этап 1: 30с softFreeze + preserveLayers(false) без перезагрузки; Этап 2: только в видимых окнах >= 180с при > 220 МБ -> discardBrowser) ---
      const idleTimer = win.setInterval(() => {
        if (!win || win.closed || (win.gBrowser?.tabs?.length || 0) <= 1) return;
        if (win.windowState === win.STATE_MINIMIZED || areAllBrowserWindowsMinimized()) return;
        let enabled = true;
        try {
          enabled = Services.prefs.getBoolPref("littlechrome.memorySaver.enabled", true);
        } catch {}
        if (!enabled) return;
        (async () => {
          try {
            if (win.windowState === win.STATE_MINIMIZED || areAllBrowserWindowsMinimized()) return;
            const nowTs = Date.now();
            const tabs = Array.from(win.gBrowser.tabs);
            const stage1Ms = 30 * 1000;
            const stage2Ms = 180 * 1000;
            let loadedCount = 0;
            for (const t of tabs) {
              if (!t.closing && !t.hasAttribute("pending") && t.linkedPanel) {
                loadedCount++;
              }
            }
            if (loadedCount <= 1) return;
            const snap = await fetchRustEngineMemorySummary(false);
            if (win.closed || win.windowState === win.STATE_MINIMIZED || areAllBrowserWindowsMinimized()) {
              return;
            }
            const curPriv =
              snap && snap.private_ws_bytes > 0
                ? snap.private_ws_bytes
                : snap?.working_set_bytes || 0;
            const allowStage2Discard = curPriv > 220 * 1024 * 1024;
            let sleptAny = false;
            for (const tab of tabs) {
              const lastActive = tab.__lcLastActive || 0;
              const idleMs = nowTs - lastActive;
              if (allowStage2Discard && idleMs >= stage2Ms && isTabStage2DiscardEligible(tab)) {
                if (await discardTabWithStats(win, tab, null, false)) {
                  sleptAny = true;
                }
              } else if (idleMs >= stage1Ms && isTabDiscardEligible(tab)) {
                if (await softFreezeTab(win, tab, null, false)) {
                  sleptAny = true;
                }
              }
            }
            if (sleptAny) {
              // При открытом окне НЕ вызываем глобальный heap-minimize и PurgeMode::All ("no-gpu"),
              // чтобы автоусыпление фоновой вкладки никогда не давало 4–6% CPU-пик на активной вкладке!
              await requestOsWorkingSetTrim(null, "background");
              refreshMemoryBtn(true);
            }
          } catch {}
        })();
      }, 60000);

      const seenClosePreResumeEvents = new WeakSet();
      const onWindowClosePreResume = (evt) => {
        if (evt && typeof evt === "object") {
          if (seenClosePreResumeEvents.has(evt)) return;
          seenClosePreResumeEvents.add(evt);
        }
        if (win.windowState === win.STATE_MINIMIZED || areAllBrowserWindowsMinimized()) {
          try {
            lastAppliedFrameRate = -1;
            Services.prefs.setIntPref("layout.frame_rate", -1);
          } catch {}
          requestEngineResumeOnQuit(true, true, win);
        }
      };
      let closePreResumeRoot = null;
      try {
        if (win.windowRoot && win.windowRoot !== win) {
          closePreResumeRoot = win.windowRoot;
          closePreResumeRoot.addEventListener("close", onWindowClosePreResume, true);
        }
      } catch {
        closePreResumeRoot = null;
      }
      win.addEventListener("close", onWindowClosePreResume, true);

      win.addEventListener(
        "unload",
        () => {
          if (closePreResumeRoot) {
            try {
              closePreResumeRoot.removeEventListener("close", onWindowClosePreResume, true);
            } catch {}
          }
          win.removeEventListener("close", onWindowClosePreResume, true);
          if (win.windowState === win.STATE_MINIMIZED || areAllBrowserWindowsMinimized()) {
            requestEngineResumeOnQuit(false);
          }
          doc.removeEventListener("fullscreenchange", onFullscreenStateChange);
          win.clearInterval(idleTimer);
          stopAppMenuLiveTimer();
          clearTrayTimers();
          if (soundStopDebounceTimer) {
            win.clearTimeout(soundStopDebounceTimer);
            soundStopDebounceTimer = null;
          }
          if (prevTabLayerTimer) {
            win.clearTimeout(prevTabLayerTimer);
            prevTabLayerTimer = null;
            prevTabLayerTarget = null;
          }
          if (tabCloseTrimTimer) {
            win.clearTimeout(tabCloseTrimTimer);
            tabCloseTrimTimer = null;
          }
          if (ctxDebounceTimer) {
            win.clearTimeout(ctxDebounceTimer);
            ctxDebounceTimer = null;
          }
          if (monitorCheckTimer) {
            win.clearTimeout(monitorCheckTimer);
            monitorCheckTimer = null;
          }
          postLoadSettleSeq++;
          if (postLoadSettleTimer) {
            win.clearTimeout(postLoadSettleTimer);
            postLoadSettleTimer = null;
          }
          if (navFallbackTimer) {
            win.clearTimeout(navFallbackTimer);
            navFallbackTimer = null;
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

  function isBrowserWindowReadyForNav(w) {
    try {
      return Boolean(
        w &&
          !w.closed &&
          w.gBrowser &&
          typeof w.gBrowser.addTab === "function" &&
          w.gBrowser.selectedBrowser &&
          (!w.gBrowserInit || w.gBrowserInit.delayedStartupFinished !== false)
      );
    } catch {
      return false;
    }
  }

  function findReadyBrowserWindow() {
    try {
      const activeVis = getActiveVisibleBrowserWindow();
      if (isBrowserWindowReadyForNav(activeVis)) return activeVis;
    } catch {}
    try {
      const recent = Services.wm.getMostRecentWindow("navigator:browser");
      if (isBrowserWindowReadyForNav(recent)) return recent;
    } catch {}
    try {
      let minimizedFallback = null;
      for (const w of Services.wm.getEnumerator("navigator:browser")) {
        if (!isBrowserWindowReadyForNav(w)) continue;
        if (w.windowState !== w.STATE_MINIMIZED) return w;
        if (!minimizedFallback) minimizedFallback = w;
      }
      if (minimizedFallback) return minimizedFallback;
    } catch {}
    return null;
  }

  function openUrlInBrowser(targetUrl, attempt = 0) {
    const cleanUrl = String(targetUrl || "").trim();
    if (!cleanUrl) return;
    let uri;
    try {
      if (/^[A-Za-z]:[\\/]/.test(cleanUrl) || /^\\\\/.test(cleanUrl)) {
        const localFile = Cc["@mozilla.org/file/local;1"].createInstance(Ci.nsIFile);
        localFile.initWithPath(cleanUrl.replace(/\//g, "\\"));
        uri = Services.io.newFileURI(localFile);
      } else {
        uri = Services.io.newURI(cleanUrl);
      }
    } catch {
      return;
    }

    const win = findReadyBrowserWindow();
    if (!win) {
      if (attempt < 40) {
        scheduleBootstrapTimeout(() => openUrlInBrowser(cleanUrl, attempt + 1), 150);
      }
      return;
    }

    try {
      const isNav = !isCalmNonNavUri(uri.spec);
      const wasMinimized = win.windowState === win.STATE_MINIMIZED;
      lastUserActivityAt = Date.now();
      try { win.__lcCancelPostLoadSettle?.(); } catch {}
      applyTargetFrameRate(lastActiveMonitorHz > 0 ? lastActiveMonitorHz : -1);
      if (wasMinimized) {
        restoreWindowActiveTab(win);
        try { win.restore(); } catch {}
      }
      pushEngineContext(win, {
        navigating: isNav,
        focused: true,
        minimized: false,
        just_restored: wasMinimized,
        user_idle_ms: 0,
        force: true,
      });

      let tab = null;
      let openedOk = false;
      win.__lcOpeningUrlContextLock = true;
      try {
        try {
          tab = win.gBrowser.addTab(uri.spec, {
            triggeringPrincipal: Services.scriptSecurityManager.getSystemPrincipal(),
          });
          if (tab) {
            if (tab.linkedBrowser) {
              tab.linkedBrowser.__lcActiveNavTargetUri = isNav ? uri.spec : "";
            }
            win.gBrowser.selectedTab = tab;
            openedOk = true;
          }
        } catch {}

        if (!openedOk && typeof win.openTrustedLinkIn === "function") {
          try {
            win.openTrustedLinkIn(uri.spec, "tab");
            tab = win.gBrowser.selectedTab || null;
            if (tab?.linkedBrowser) {
              tab.linkedBrowser.__lcActiveNavTargetUri = isNav ? uri.spec : "";
            }
            openedOk = Boolean(tab);
          } catch {}
        }

        if (!openedOk && win.gBrowser?.selectedBrowser?.loadURI) {
          try {
            win.gBrowser.selectedBrowser.__lcActiveNavTargetUri = isNav ? uri.spec : "";
            win.gBrowser.selectedBrowser.loadURI(uri, {
              triggeringPrincipal: Services.scriptSecurityManager.getSystemPrincipal(),
            });
            tab = win.gBrowser.selectedTab || null;
            openedOk = true;
          } catch {}
        }
      } finally {
        win.__lcOpeningUrlContextLock = false;
      }

      if (!openedOk) {
        if (attempt < 40) {
          scheduleBootstrapTimeout(() => openUrlInBrowser(cleanUrl, attempt + 1), 150, win);
        }
        return;
      }

      if (tab) {
        try { tab.removeAttribute("lc-min-deactivated"); } catch {}
        wakeSoftFrozenTab(tab);
        try {
          if (tab.linkedBrowser) {
            tab.linkedBrowser.docShellIsActive = true;
            tab.linkedBrowser.preserveLayers?.(true);
          }
        } catch {}
      }
      try { win.focus(); } catch {}
      try {
        if (win.gBrowser.selectedBrowser) {
          win.gBrowser.selectedBrowser.docShellIsActive = true;
          win.gBrowser.selectedBrowser.preserveLayers?.(true);
        }
      } catch {}
      try { tab?.linkedBrowser?.focus?.(); } catch {}
      try { win.gBrowser.selectedBrowser?.focus?.(); } catch {}
      pushEngineContext(win, {
        navigating: isNav,
        focused: true,
        minimized: false,
        just_restored: wasMinimized,
        user_idle_ms: 0,
        force: true,
      });
    } catch {
      if (attempt < 12) {
        scheduleBootstrapTimeout(() => openUrlInBrowser(cleanUrl, attempt + 1), 150, win);
      }
    }
  }

  // Мост одиночного экземпляра для Windows Default Browser: открывает внешние URL в текущем окне
  async function startBrowserCommandSyncLoop() {
    let seq = 0;
    let wasOffline = false;
    let errStreak = 0;
    while (true) {
      try {
        const resp = await fetch(`${LC_SERVER_ORIGIN}/api/system/command/wait?seq=${seq}`, { cache: "no-store" });
        if (resp.ok) {
          errStreak = 0;
          lastRustEngineSeenAt = Date.now();
          if (wasOffline) {
            wasOffline = false;
            if (!autoCleanRustActive && !autoCleanRustEndpointMissing && getAutoCleanConfig().enabled) {
              rescheduleAutoClean();
            }
          }
          const cmd = await resp.json().catch(() => null);
          if (cmd && typeof cmd.seq === "number" && cmd.seq > seq) {
            seq = cmd.seq;
            try {
              if (cmd.action === "set_fps") {
                const rawFps = String(cmd.arg ?? "").trim();
                if (rawFps !== "") {
                  const fps = Number(rawFps);
                  if (Number.isInteger(fps) && (fps === -1 || (fps >= 1 && fps <= 500))) {
                    applyTargetFrameRate(fps >= 0 && fps < 15 ? -1 : fps);
                  }
                }
              } else if (cmd.action === "soft_gc") {
                if (!softGcCheckInFlight) {
                  softGcCheckInFlight = true;
                  (async () => {
                    try {
                      const win =
                        getActiveVisibleBrowserWindow() ||
                        Services.wm.getMostRecentWindow("navigator:browser");
                      if (
                        areAllBrowserWindowsMinimized() ||
                        hasAnyAudibleTab() ||
                        isAnyActiveVideo() ||
                        isAnyTabDragActive() ||
                        isAnyBrowserWindowLoading() ||
                        (win && isTabDragActive(win))
                      ) {
                        return;
                      }
                      if (getWindowUserIdleMs() < 12000) {
                        return;
                      }
                      const snap = await fetchRustEngineMemorySummary(false);
                      const commitBytes = snap
                        ? snap.commit_bytes || snap.private_ws_bytes || snap.working_set_bytes || 0
                        : 0;
                      const wsBytes = snap ? snap.working_set_bytes || 0 : 0;
                      if (
                        commitBytes <= 220 * 1024 * 1024 ||
                        (wsBytes <= 180 * 1024 * 1024 && commitBytes <= 360 * 1024 * 1024)
                      ) {
                        return;
                      }
                      if (
                        areAllBrowserWindowsMinimized() ||
                        hasAnyAudibleTab() ||
                        isAnyActiveVideo() ||
                        isAnyTabDragActive() ||
                        isAnyBrowserWindowLoading() ||
                        getWindowUserIdleMs() < 12000
                      ) {
                        return;
                      }
                      const compacted = await minimizeMemoryUsageSafe("soft_gc");
                      if (!compacted) return;
                      if (softGcTrimTimer && softGcTrimWin) {
                        try {
                          softGcTrimWin.clearTimeout(softGcTrimTimer);
                        } catch {}
                        softGcTrimTimer = null;
                        softGcTrimWin = null;
                      }
                      const timerWin =
                        win && !win.closed
                          ? win
                          : Services.wm.getMostRecentWindow("navigator:browser");
                      if (timerWin && !timerWin.closed) {
                        softGcTrimWin = timerWin;
                        softGcTrimTimer = timerWin.setTimeout(() => {
                          softGcTrimTimer = null;
                          softGcTrimWin = null;
                          if (
                            !areAllBrowserWindowsMinimized() &&
                            !hasAnyAudibleTab() &&
                            !isAnyActiveVideo() &&
                            !isAnyTabDragActive() &&
                            !isAnyBrowserWindowLoading()
                          ) {
                            requestOsWorkingSetTrim(null, "post_load").catch(() => {});
                          }
                        }, 300);
                      } else if (
                        !areAllBrowserWindowsMinimized() &&
                        !hasAnyAudibleTab() &&
                        !isAnyActiveVideo() &&
                        !isAnyTabDragActive() &&
                        !isAnyBrowserWindowLoading()
                      ) {
                        requestOsWorkingSetTrim(null, "post_load").catch(() => {});
                      }
                    } finally {
                      softGcCheckInFlight = false;
                    }
                  })();
                }
              } else if (cmd.action === "auto_clean") {
                const cfg = getAutoCleanConfig();
                const win = findReadyBrowserWindow() || Services.wm.getMostRecentWindow("navigator:browser");
                if (win && isTabDragActive(win)) {
                  rescheduleAutoClean(5000);
                } else {
                  const shouldUpdateUi = !areAllBrowserWindowsMinimized() || hasOpenOptionsPage();
                  if (shouldUpdateUi) {
                    autoCleanNextAt = Date.now() + cfg.intervalSeconds * 1000;
                    notifyAutoCleanUI();
                  }
                  (async () => {
                    try {
                      if (win && typeof win.__lcTriggerMemoryClean === "function") {
                        await win.__lcTriggerMemoryClean("auto");
                      } else {
                        await minimizeMemoryNow(true, {
                          skipHeapMinimizeIfAudible: true,
                          isAutoClean: true,
                        });
                      }
                    } catch {}
                    const latest = getAutoCleanConfig();
                    if (latest.enabled && (!areAllBrowserWindowsMinimized() || hasOpenOptionsPage())) {
                      autoCleanNextAt = Date.now() + latest.intervalSeconds * 1000;
                      notifyAutoCleanUI();
                    }
                  })();
                }
              } else if (cmd.action === "icon_updated") {
                refreshActiveCustomIcon();
              } else if (cmd.action === "open_url") {
                const targetUrl = String(cmd.arg || cmd.url || "").trim();
                if (targetUrl) {
                  openUrlInBrowser(targetUrl, 0);
                }
              }
            } catch {}
          } else if (!cmd) {
            await sleepMs(100);
          }
        } else {
          wasOffline = true;
          errStreak++;
          await sleepMs(Math.min(4000, 200 * Math.pow(2, Math.min(errStreak - 1, 4))));
        }
      } catch {
        wasOffline = true;
        errStreak++;
        await sleepMs(Math.min(4000, 200 * Math.pow(2, Math.min(errStreak - 1, 4))));
      }
    }
  }

  // R6: неблокирующая синхронизация критичного канала команд сразу, а не-визуальные фоновые
  // инициализации/таймеры откладываем после первой отрисовки окна браузера.
  syncInitialDisplayHz();
  startBrowserCommandSyncLoop();
  {
    let postPaintInitDone = false;
    const runPostPaintBackgroundInit = () => {
      if (postPaintInitDone) return;
      postPaintInitDone = true;
      ensureNativeDohProviders();
      hookGlobalShellService();
      syncExternalThemeStateEverywhere();
      startThemeSyncLoop();
      rescheduleAutoClean();
    };
    const w0 = Services.wm.getMostRecentWindow("navigator:browser");
    if (w0 && !w0.closed && typeof w0.requestAnimationFrame === "function") {
      w0.requestAnimationFrame(() => w0.setTimeout(runPostPaintBackgroundInit, 40));
    } else {
      scheduleBootstrapTimeout(runPostPaintBackgroundInit, 180);
    }
    const scheduleStartupDeferred = (key, delayMs, fn) => {
      const w = Services.wm.getMostRecentWindow("navigator:browser");
      if (w && !w.closed) {
        w.setTimeout(fn, delayMs);
        return;
      }
      try {
        const timer = Cc["@mozilla.org/timer;1"].createInstance(Ci.nsITimer);
        globalThis[key] = timer;
        timer.initWithCallback(
          () => {
            delete globalThis[key];
            fn();
          },
          delayMs,
          Ci.nsITimer.TYPE_ONE_SHOT
        );
      } catch {
        fn();
      }
    };
    scheduleStartupDeferred("__lcCustomIconInitTimer", 95000, () => {
      if (!areAllBrowserWindowsMinimized()) refreshActiveCustomIcon();
    });
  }

  // Универсальная стартовая стабилизация ОЗУ (работает для спокойной стартовой вкладки about:home/about:newtab;
  // внешние HTTP(S) CLI-загрузки не трогает — ими управляет postLoadProgressListener / schedulePostLoadSettle).
  function scheduleStartupHomeCleanup(delayMs = 50) {
    if (startupHomeCleanupScheduled) return;
    startupHomeCleanupScheduled = true;
    const isHomeUri = (uri) => {
      const u = String(uri || "").trim().toLowerCase();
      return (
        !u ||
        u === "about:home" ||
        u === "about:newtab" ||
        u === "about:blank" ||
        u.startsWith("about:home?") ||
        u.startsWith("about:home#") ||
        u.startsWith("about:newtab?") ||
        u.startsWith("about:newtab#")
      );
    };
    const MB = 1024 * 1024;
    let loadWaitAttempts = 0;

    const sendStartupPurgeWithRetry = async (mode = "startup", maxAttempts = 6, retryDelayMs = 600) => {
      for (let i = 0; i < maxAttempts; i++) {
        try {
          const r = await fetch(`${LC_SERVER_ORIGIN}/api/engine/purge`, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ mode, exclude_pids: [] }),
          });
          if (r && r.ok) {
            invalidateRustMemCache();
            return await r.json().catch(() => ({ ok: true }));
          }
        } catch {}
        if (i + 1 < maxAttempts) {
          await sleepMs(retryDelayMs);
        }
      }
      return null;
    };

    const softFreezeStartupBgTabs = async () => {
      try {
        for (const bw of Services.wm.getEnumerator("navigator:browser")) {
          if (!bw || bw.closed || !bw.gBrowser || (bw.gBrowser.tabs?.length || 0) <= 1) continue;
          for (const tab of Array.from(bw.gBrowser.tabs || [])) {
            if (isTabDiscardEligible(tab)) {
              await softFreezeTab(bw, tab, null);
            }
          }
        }
      } catch {}
    };

    const hasAnyRestoredHttpTab = (w) => {
      try {
        for (const tab of Array.from(w?.gBrowser?.tabs || [])) {
          const candidates = [
            tab?.linkedBrowser?.__lcActiveNavTargetUri,
            tab?.linkedBrowser?.currentURI?.spec,
            tab?.__lcLastUri,
          ];
          for (const raw of candidates) {
            const spec = String(raw || "").trim();
            if (/^https?:\/\//i.test(spec) && !isCalmNonNavUri(spec)) {
              return true;
            }
          }
          if (tab?.hasAttribute?.("pending")) {
            try {
              const ssState =
                typeof SessionStore !== "undefined" ? SessionStore.getTabState?.(tab) : "";
              if (ssState && /"url"\s*:\s*"https?:\/\//i.test(ssState)) {
                return true;
              }
            } catch {}
          }
        }
        const arg0 = w?.arguments?.[0];
        let cliUrl = "";
        if (typeof arg0 === "string") {
          cliUrl = arg0.trim();
        } else if (arg0 && typeof arg0.data === "string") {
          cliUrl = arg0.data.trim();
        } else if (arg0 && typeof Ci !== "undefined" && Ci.nsISupportsString) {
          try {
            const qi = arg0.QueryInterface(Ci.nsISupportsString);
            if (qi && typeof qi.data === "string") cliUrl = qi.data.trim();
          } catch {}
        }
        if (/^https?:\/\//i.test(cliUrl) && !isCalmNonNavUri(cliUrl)) {
          return true;
        }
      } catch {}
      return false;
    };

    const runStartupFollowupStage = async (w, homeLimitBytes, generalLimitBytes) => {
      try {
        if (!w || w.closed || isTabDragActive(w)) return;
        const isLoading = Boolean(w.gBrowser?.selectedBrowser?.webProgress?.isLoadingDocument);
        if (isLoading) return;
        if (hasAnyRestoredHttpTab(w)) return;
        const activeSpec =
          w.gBrowser?.selectedBrowser?.__lcActiveNavTargetUri ||
          w.gBrowser?.selectedTab?.linkedBrowser?.currentURI?.spec ||
          "";
        if (activeSpec && !isCalmNonNavUri(activeSpec)) return;
        const limitBytes = isHomeUri(activeSpec) ? homeLimitBytes : generalLimitBytes;
        const snap = await fetchRustEngineMemorySummary(false);
        const curPriv =
          snap && snap.ok
            ? snap.private_ws_bytes > 0
              ? snap.private_ws_bytes
              : snap.working_set_bytes || 0
            : 0;
        if (curPriv > limitBytes) {
          await softFreezeStartupBgTabs();
          await sendStartupPurgeWithRetry("post_load", 3, 500);
        }
      } catch {}
    };

    const runStartupHomeCleanup = async () => {
      try {
        const w = Services.wm.getMostRecentWindow("navigator:browser");
        if (!w || w.closed || isTabDragActive(w)) return;
        if (hasAnyRestoredHttpTab(w)) return;
        const activeSpecEarly =
          w.gBrowser?.selectedBrowser?.__lcActiveNavTargetUri ||
          w.gBrowser?.selectedTab?.linkedBrowser?.currentURI?.spec ||
          "";
        if (activeSpecEarly && !isCalmNonNavUri(activeSpecEarly)) return;
        const isLoading = Boolean(w.gBrowser?.selectedBrowser?.webProgress?.isLoadingDocument);
        if (isLoading && loadWaitAttempts < 14) {
          loadWaitAttempts++;
          w.setTimeout(runStartupHomeCleanup, 250);
          return;
        }
        if (w.closed || isTabDragActive(w)) return;
        if (hasAnyRestoredHttpTab(w)) return;
        const activeSpec =
          w.gBrowser?.selectedBrowser?.__lcActiveNavTargetUri ||
          w.gBrowser?.selectedTab?.linkedBrowser?.currentURI?.spec ||
          "";
        if (activeSpec && !isCalmNonNavUri(activeSpec)) return;
        await softFreezeStartupBgTabs();
        if (w.closed || isTabDragActive(w)) return;

        // После стабилизации окна (~900 мс) мягко поджимаем память (PulseLru mode: "startup"),
        // без stop-the-world heap-minimize.
        w.setTimeout(async () => {
          try {
            if (w.closed || isTabDragActive(w)) return;
            if (w.gBrowser?.selectedBrowser?.webProgress?.isLoadingDocument) return;
            if (hasAnyRestoredHttpTab(w)) return;
            const settleSpec =
              w.gBrowser?.selectedBrowser?.__lcActiveNavTargetUri ||
              w.gBrowser?.selectedTab?.linkedBrowser?.currentURI?.spec ||
              "";
            if (settleSpec && !isCalmNonNavUri(settleSpec)) return;
            await softFreezeStartupBgTabs();
            await sendStartupPurgeWithRetry("startup", 4, 450);
          } catch {}
        }, 900);

        // Опциональная страховочная проверка на +3000 мс (только если > 95 МБ на about:home / > 140 МБ)
        w.setTimeout(() => {
          runStartupFollowupStage(w, 95 * MB, 140 * MB);
        }, 3000);
      } catch {}
    };
    const w = Services.wm.getMostRecentWindow("navigator:browser");
    if (w && !w.closed) {
      w.setTimeout(runStartupHomeCleanup, delayMs);
    } else {
      try {
        const timer = Cc["@mozilla.org/timer;1"].createInstance(Ci.nsITimer);
        globalThis.__lcStartupHomeCleanupTimer = timer;
        timer.initWithCallback(
          () => {
            delete globalThis.__lcStartupHomeCleanupTimer;
            runStartupHomeCleanup();
          },
          delayMs,
          Ci.nsITimer.TYPE_ONE_SHOT
        );
      } catch {}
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
        const tryDestroy = (srv) => {
          if (!srv) return false;
          const wasActive = Boolean(srv.initialized || (srv._listeners && srv._listeners.length > 0));
          if (typeof srv.destroy === "function") {
            try {
              srv.destroy();
            } catch {}
          }
          if (typeof srv.closeAllSocketListeners === "function") {
            try {
              srv.closeAllSocketListeners();
            } catch {}
          }
          return wasActive;
        };
        // 1. Основной путь Gecko 163 (--start-debugger-server использует общий Loader.sys.mjs)
        try {
          const loaderMod = ChromeUtils.importESModule(
            "resource://devtools/shared/loader/Loader.sys.mjs"
          );
          const req = loaderMod?.require || loaderMod?.loader?.require;
          if (typeof req === "function") {
            const srvMod = req("devtools/server/devtools-server");
            if (tryDestroy(srvMod?.DevToolsServer)) return;
          }
        } catch {}
        // 2. Резервный путь через общий DistinctSystemPrincipalLoader (если сервер поднят в отдельном principal loader)
        try {
          const distinctMod = ChromeUtils.importESModule(
            "resource://devtools/shared/loader/DistinctSystemPrincipalLoader.sys.mjs"
          );
          if (typeof distinctMod?.useDistinctSystemPrincipalLoader === "function") {
            const requester = {};
            const distinctLoader = distinctMod.useDistinctSystemPrincipalLoader(requester);
            try {
              const req = distinctLoader?.require;
              if (typeof req === "function") {
                const srvMod = req("devtools/server/devtools-server");
                if (tryDestroy(srvMod?.DevToolsServer)) return;
              }
            } finally {
              try {
                distinctMod.releaseDistinctSystemPrincipalLoader?.(requester);
              } catch {}
            }
          }
        } catch {}
        // 3. Fallback для будущих версий Gecko с прямым ESM-модулем
        try {
          const mod = ChromeUtils.importESModule(
            "resource://devtools/server/devtools-server.sys.mjs"
          );
          tryDestroy(mod?.DevToolsServer);
        } catch {}
      } finally {
        scheduleStartupHomeCleanup(50);
      }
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
    scheduleRdpTeardown(20000);
  } else {
    scheduleStartupHomeCleanup(50);
  }

  return "littlechrome_runtime_ok";
})();
