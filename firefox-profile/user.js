// ============================================================================
// LittleChrome вЂ” Firefox (Gecko) Profile Configuration
// РђРІС‚РѕРјР°С‚РёС‡РµСЃРєРё РїСЂРёРјРµРЅСЏРµС‚СЃСЏ Р»Р°СѓРЅС‡РµСЂРѕРј РїСЂРё РєР°Р¶РґРѕРј Р·Р°РїСѓСЃРєРµ Р±СЂР°СѓР·РµСЂР°.
// ============================================================================

// --- 1. Р’РєР»СЋС‡РµРЅРёРµ РєР°СЃС‚РѕРјРЅРѕРіРѕ РёРЅС‚РµСЂС„РµР№СЃР° Chrome (userChrome.css / userContent.css) ---
user_pref("toolkit.legacyUserProfileCustomizations.stylesheets", true);
user_pref("svg.context-properties.content.enabled", true);
user_pref("layout.css.has-selector.enabled", true);
user_pref("layout.css.color-mix.enabled", true);

// --- 2. Р—Р°РіРѕР»РѕРІРѕРє РѕРєРЅР°, РєР°СЂС‚РѕС‡РєР° РІРєР»Р°РґРєРё (СЃ РћР—РЈ РїСЂРё РЅР°РІРµРґРµРЅРёРё) Рё РІРёРґ РєР°Рє РІ Chrome ---
user_pref("browser.tabs.inTitlebar", 1);
user_pref("browser.tabs.drawInTitlebar", true);
user_pref("browser.tabs.hoverPreview.enabled", true);
user_pref("browser.tabs.hoverPreview.showThumbnails", false);
user_pref("browser.tabs.groups.hoverPreview.enabled", false);
user_pref("sidebar.openTabsPanel.hoverPreview.enabled", false);
user_pref("browser.tabs.firefox-view", false);
user_pref("browser.tabs.firefox-view-next", false);
user_pref("browser.compactmode.show", true);
user_pref("browser.uidensity", 0);
user_pref("browser.toolbars.bookmarks.visibility", "newtab");

// Р§РёСЃС‚Р°СЏ Рё Р»С‘РіРєР°СЏ РґРѕРјР°С€РЅСЏСЏ/РЅРѕРІР°СЏ РІРєР»Р°РґРєР° LittleChrome:
// РўРћР›Р¬РљРћ Р»РѕРіРѕС‚РёРї LittleChrome + СЃС‚СЂРѕРєР° РїРѕРёСЃРєР°, Р±РµР· РІРёРґР¶РµС‚РѕРІ, СЏСЂР»С‹РєРѕРІ, РЅРѕРІРѕСЃС‚РµР№ Рё РїСЂРµРґР·Р°РіСЂСѓР·РєРё.
user_pref("browser.newtab.preload", false);
user_pref("browser.newtabpage.enabled", true);
user_pref("browser.pagethumbnails.capturing_disabled", true);
user_pref("browser.newtabpage.activity-stream.showSearch", true);
user_pref("browser.newtabpage.activity-stream.logowordmark.alwaysVisible", true);
user_pref("browser.newtabpage.activity-stream.feeds.topsites", false);
user_pref("browser.newtabpage.activity-stream.feeds.system.topsites", false);
user_pref("browser.newtabpage.activity-stream.feeds.section.topstories", false);
user_pref("browser.newtabpage.activity-stream.feeds.system.topstories", false);
user_pref("browser.newtabpage.activity-stream.feeds.section.highlights", false);
user_pref("browser.newtabpage.activity-stream.feeds.discoverystreamfeed", false);
user_pref("browser.newtabpage.activity-stream.feeds.snippets", false);
user_pref("browser.newtabpage.activity-stream.feeds.telemetry", false);
user_pref("browser.newtabpage.activity-stream.feeds.weatherfeed", false);
user_pref("browser.newtabpage.activity-stream.feeds.adsfeed", false);
user_pref("browser.newtabpage.activity-stream.feeds.listsfeed", false);
user_pref("browser.newtabpage.activity-stream.feeds.timerfeed", false);
user_pref("browser.newtabpage.activity-stream.feeds.pictureofthedayfeed", false);
user_pref("browser.newtabpage.activity-stream.feeds.smartshortcutsfeed", false);
user_pref("browser.newtabpage.activity-stream.feeds.extensionwidgetsfeed", false);
user_pref("browser.newtabpage.activity-stream.feeds.framedwidgetsfeed", false);
user_pref("browser.newtabpage.activity-stream.feeds.recentsearchesfeed", false);
user_pref("browser.newtabpage.activity-stream.feeds.sections", false);
user_pref("browser.newtabpage.activity-stream.telemetry", false);
user_pref("browser.newtabpage.activity-stream.showSponsored", false);
user_pref("browser.newtabpage.activity-stream.showSponsoredTopSites", false);
user_pref("browser.newtabpage.activity-stream.showSponsoredCheckboxes", false);
user_pref("browser.newtabpage.activity-stream.showWeather", false);
user_pref("browser.newtabpage.activity-stream.system.showWeather", false);
user_pref("browser.newtabpage.activity-stream.system.showWeatherOptIn", false);
user_pref("browser.newtabpage.activity-stream.showRecentSaves", false);
user_pref("browser.newtabpage.activity-stream.widgets.enabled", false);
user_pref("browser.newtabpage.activity-stream.widgets.system.enabled", false);
user_pref("browser.newtabpage.activity-stream.widgets.lists.enabled", false);
user_pref("browser.newtabpage.activity-stream.widgets.system.lists.enabled", false);
user_pref("browser.newtabpage.activity-stream.widgets.focusTimer.enabled", false);
user_pref("browser.newtabpage.activity-stream.widgets.system.focusTimer.enabled", false);
user_pref("browser.newtabpage.activity-stream.widgets.system.clocks.enabled", false);
user_pref("browser.newtabpage.activity-stream.widgets.system.weather.enabled", false);
user_pref("browser.newtabpage.activity-stream.widgets.weather.enabled", false);
user_pref("browser.newtabpage.activity-stream.widgets.weatherForecast.enabled", false);
user_pref("browser.newtabpage.activity-stream.widgets.system.pictureOfTheDay.enabled", false);
user_pref("browser.newtabpage.activity-stream.widgets.marketGate.enabled", false);
user_pref("browser.newtabpage.activity-stream.asrouter.userprefs.cfr.addons", false);
user_pref("browser.newtabpage.activity-stream.asrouter.userprefs.cfr.features", false);
user_pref("browser.newtabpage.activity-stream.feeds.asrouterfeed", false);
user_pref("browser.newtabpage.activity-stream.feeds.system.telemetry", false);
user_pref("browser.newtabpage.activity-stream.feeds.aboutpreferences", false);
user_pref("browser.newtabpage.activity-stream.section.highlights.includePocket", false);
user_pref("browser.newtabpage.activity-stream.section.highlights.includeBookmarks", false);
user_pref("browser.newtabpage.activity-stream.section.highlights.includeDownloads", false);
user_pref("browser.newtabpage.activity-stream.section.highlights.includeVisited", false);
user_pref("browser.newtabpage.activity-stream.customizationMenu.enabled", false);
user_pref("browser.newtabpage.activity-stream.nova.enabled", false);

// --- 3. РЈР±СЂР°С‚СЊ РїРѕРґС‡С‘СЂРєРёРІР°РЅРёРµ Р±СѓРєРІ (accesskey-РјРЅРµРјРѕРЅРёРєРё) РІ РЅР°СЃС‚СЂРѕР№РєР°С… Рё РјРµРЅСЋ ---
user_pref("ui.key.menuAccessKey", 0);
user_pref("ui.key.menuAccessKeyFocuses", false);
user_pref("ui.key.chromeAccess", 0);
user_pref("ui.key.contentAccess", 0);
user_pref("intl.menuitems.alwaysappendaccesskeys", false);

// --- 4. РџРѕР»РЅРѕРµ СѓРґР°Р»РµРЅРёРµ Рё Р±Р»РѕРєРёСЂРѕРІРєР° Р’РЎР•РҐ РР / ML С„СѓРЅРєС†РёР№ Firefox (148вЂ“151+) ---
user_pref("browser.ai.control.default", "blocked");
user_pref("browser.ai.control.generatedWidgets", "blocked");
user_pref("browser.ai.control.linkPreviewKeyPoints", "blocked");
user_pref("browser.ai.control.pdfjsAltText", "blocked");
user_pref("browser.ai.control.sidebarChatbot", "blocked");
user_pref("browser.ai.control.smartTabGroups", "blocked");
user_pref("browser.ai.control.smartWindow", "blocked");
user_pref("browser.ai.control.speechRecognition", "blocked");
user_pref("browser.ai.control.translations", "blocked");
user_pref("browser.ml.enable", false);
user_pref("extensions.ml.enabled", false);
user_pref("browser.ml.chat.enabled", false);
user_pref("browser.ml.chat.menu", false);
user_pref("browser.ml.chat.page", false);
user_pref("browser.ml.chat.page.footerBadge", false);
user_pref("browser.ml.chat.page.menuBadge", false);
user_pref("browser.ml.chat.shortcuts", false);
user_pref("browser.ml.chat.shortcuts.custom", false);
user_pref("browser.ml.chat.sidebar", false);
user_pref("browser.ml.linkPreview.enabled", false);
user_pref("browser.ml.linkPreview.optin", false);
user_pref("browser.ml.smartAssist.enabled", false);
user_pref("browser.tabs.groups.smart.enabled", false);
user_pref("browser.tabs.groups.smart.userEnabled", false);
user_pref("browser.tabs.groups.smart.optin", false);
user_pref("browser.widgets.generated.enabled", false);
user_pref("browser.search.visualSearch.featureGate", false);
user_pref("pdfjs.enableAltText", false);
user_pref("pdfjs.enableAltTextForEnglish", false);
user_pref("places.semanticHistory.featureGate", false);
user_pref("browser.urlbar.quicksuggest.mlEnabled", false);
user_pref("browser.translations.automaticallyPopup", false);

// --- 5. РћС‚РєР»СЋС‡РµРЅРёРµ Р°РІС‚РѕСЂРёР·Р°С†РёРё Рё СЃРёРЅС…СЂРѕРЅРёР·Р°С†РёРё Firefox Account (Mozilla Sync) ---
user_pref("identity.fxaccounts.enabled", false);
user_pref("identity.fxaccounts.toolbar.enabled", false);
user_pref("identity.fxaccounts.pairing.enabled", false);
user_pref("services.sync.engine.passwords", false);

// --- 6. РќР°СЃС‚СЂРѕР№РєРё Р°РІС‚РѕР·Р°РїРѕР»РЅРµРЅРёСЏ (signon.* РїРѕ СѓРјРѕР»С‡Р°РЅРёСЋ Р·Р°РґР°СЋС‚СЃСЏ С‡РµСЂРµР· AutoConfig littlechrome.cfg, С‡С‚РѕР±С‹ РІС‹Р±РѕСЂ РїРѕР»СЊР·РѕРІР°С‚РµР»СЏ СЃРѕС…СЂР°РЅСЏР»СЃСЏ) ---
user_pref("extensions.formautofill.creditCards.enabled", false);

// --- 7. Р Р°СЃС€РёСЂРµРЅРёСЏ, С‚РµРјС‹ Рё РїР»Р°РіРёРЅС‹ (AMO + .xpi + OpenH264 + Widevine + РІСЃС‚СЂРѕРµРЅРЅС‹Р№ РјРµРЅРµРґР¶РµСЂ РїР°СЂРѕР»РµР№) ---
user_pref("xpinstall.enabled", true);
user_pref("xpinstall.signatures.required", false);
user_pref("extensions.autoDisableScopes", 0);
user_pref("extensions.enabledScopes", 15);
user_pref("extensions.webapi.enabled", true);
user_pref("extensions.update.enabled", true);
user_pref("extensions.update.autoUpdateDefault", true);
user_pref("extensions.getAddons.cache.enabled", true);
user_pref("extensions.getAddons.showPane", true);
user_pref("devtools.debugger.remote-enabled", true);
user_pref("devtools.debugger.prompt-connection", false);
user_pref("devtools.chrome.enabled", true);

// --- 8. РћС‚РєР»СЋС‡РµРЅРёРµ Р»РёС€РЅРёС… РїСЂРёРІРµС‚СЃС‚РІРµРЅРЅС‹С… РѕРєРѕРЅ, СЌРєСЂР°РЅРѕРІ Safe Mode Рё С‚РµР»РµРјРµС‚СЂРёРё ---
user_pref("browser.aboutwelcome.enabled", false);
user_pref("trailhead.firstrun.didSeeAboutWelcome", true);
user_pref("trailhead.firstrun.branches", "nofirstrun-empty");
user_pref("termsofuse.bypassNotification", true);
user_pref("termsofuse.acceptedVersion", 99);
user_pref("termsofuse.acceptedDate", "1797000000000");
user_pref("datareporting.policy.dataSubmissionPolicyBypassNotification", true);
user_pref("browser.messaging-system.whatsNewPanel.enabled", false);
user_pref("browser.newtabpage.activity-stream.asrouter.devtoolsEnabled", false);
user_pref("browser.newtabpage.activity-stream.asrouter.providers.cfr", "{}");
user_pref("browser.newtabpage.activity-stream.asrouter.providers.onboarding", "{}");
user_pref("browser.newtabpage.activity-stream.asrouter.providers.message-groups", "{}");
user_pref("browser.newtabpage.activity-stream.asrouter.providers.snippets", "{}");
user_pref("browser.newtabpage.activity-stream.asrouter.providers.whats-new-panel", "{}");
user_pref("browser.newtabpage.activity-stream.asrouter.providers.messaging-experiments", "{}");
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("browser.startup.preXulSkeletonUI", false);
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("toolkit.startup.max_resumed_crashes", -1);
user_pref("browser.sessionstore.resume_from_crash", false);
user_pref("datareporting.healthreport.uploadEnabled", false);
user_pref("datareporting.healthreport.service.enabled", false);
user_pref("datareporting.healthreport.infoURL", "");
user_pref("telemetry.fog.init_on_shutdown", false);
user_pref("datareporting.usage.uploadEnabled", false);
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("toolkit.telemetry.enabled", false);
user_pref("toolkit.telemetry.unified", false);
user_pref("toolkit.telemetry.archive.enabled", false);
user_pref("toolkit.telemetry.bhrPing.enabled", false);
user_pref("toolkit.telemetry.shutdownPingSender.enabled", false);
user_pref("toolkit.telemetry.shutdownPingSender.enabledFirstSession", false);
user_pref("toolkit.telemetry.firstShutdownPing.enabled", false);
user_pref("toolkit.telemetry.newProfilePing.enabled", false);
user_pref("toolkit.telemetry.updatePing.enabled", false);
user_pref("toolkit.telemetry.user_characteristics_ping.opt-out", true);
user_pref("toolkit.telemetry.pioneer-new-studies-available", false);
user_pref("toolkit.telemetry.geckoview.streaming", false);
user_pref("toolkit.telemetry.rejected", true);
user_pref("toolkit.telemetry.prompted", 2);
user_pref("toolkit.telemetry.infoURL", "");
user_pref("toolkit.telemetry.server_owner", "");
user_pref("toolkit.telemetry.dap_enabled", false);
user_pref("toolkit.telemetry.dap.leader.url", "");
user_pref("toolkit.telemetry.dap.helper.url", "");
user_pref("toolkit.telemetry.coverage.opt-out", true);
user_pref("toolkit.coverage.opt-out", true);
user_pref("toolkit.coverage.endpoint.base", "");
user_pref("dom.private-attribution.submission.enabled", false);
user_pref("dom.private-attribution.submission.url", "");
user_pref("browser.ping-centre.telemetry", false);
user_pref("browser.newtabpage.ping.enabled", false);
user_pref("browser.newtabpage.activity-stream.newtabWallpapers.enabled", false);
user_pref("browser.newtabpage.activity-stream.newtabWallpapers.customWallpaper.enabled", false);
user_pref("browser.newtabpage.activity-stream.telemetry.privatePing.enabled", false);
user_pref("browser.newtabpage.activity-stream.telemetry.structuredIngestion", false);
user_pref("browser.newtabpage.activity-stream.telemetry.structuredIngestion.endpoint", "");
user_pref("browser.newtabpage.activity-stream.telemetry.ut.events", false);
user_pref("browser.newtabpage.activity-stream.telemetry.surfaceId", "");
user_pref("browser.urlbar.eventTelemetry.enabled", false);
user_pref("nimbus.debug", false);
user_pref("nimbus.validation.enabled", false);
user_pref("nimbus.telemetry.targetingContextEnabled", false);
user_pref("identity.fxaccounts.telemetry.clientAssociationPing.enabled", false);
user_pref("identity.fxaccounts.telemetry.clientInfoPing.enabled", false);
user_pref("browser.crashReports.unsubmittedCheck.enabled", false);
user_pref("browser.crashReports.unsubmittedCheck.autoSubmit2", false);
user_pref("browser.tabs.crashReporting.sendReport", false);
user_pref("dom.ipc.plugins.reportCrashURL", false);
user_pref("breakpad.reportURL", "");
user_pref("default-browser-agent.enabled", false);
user_pref("extensions.htmlaboutaddons.recommendations.enabled", false);
user_pref("security.certerrors.recordEventTelemetry", false);
user_pref("security.protectionspopup.recordEventTelemetry", false);
user_pref("security.app_menu.recordEventTelemetry", false);
user_pref("security.identitypopup.recordEventTelemetry", false);
user_pref("extensions.pocket.enabled", false);
user_pref("browser.discovery.enabled", false);
user_pref("app.shield.optoutstudies.enabled", false);
user_pref("browser.preferences.moreFromMozilla", false);
user_pref("browser.vpn_promo.enabled", false);
user_pref("browser.promo.focus.enabled", false);
user_pref("browser.promo.pin.enabled", false);
user_pref("browser.messaging-system.fxatoolbar.enabled", false);

// --- 9. РџРѕРІРµРґРµРЅРёРµ РєР°Рє РІ Chrome (РїРѕРёСЃРє РІ РѕРјРЅРёР±РѕРєСЃРµ, РїР»Р°РІРЅР°СЏ РїСЂРѕРєСЂСѓС‚РєР°) ---
user_pref("keyword.enabled", true);
user_pref("browser.urlbar.trimURLs", true);
user_pref("browser.urlbar.suggest.quicksuggest.all", false);
user_pref("browser.urlbar.suggest.quicksuggest.sponsored", false);
user_pref("browser.urlbar.suggest.quicksuggest.nonsponsored", false);
user_pref("browser.urlbar.quicksuggest.enabled", false);
user_pref("browser.urlbar.quicksuggest.remoteSettings.enabled", false);
user_pref("browser.urlbar.merino.enabled", false);
user_pref("browser.urlbar.merino.endpointURL", "");
user_pref("browser.urlbar.suggest.trending", false);
user_pref("browser.urlbar.trending.featureGate", false);
user_pref("browser.urlbar.sponsoredTopSites", false);
user_pref("browser.urlbar.addons.featureGate", false);
user_pref("browser.urlbar.fakespot.featureGate", false);
user_pref("browser.urlbar.mdn.featureGate", false);
user_pref("browser.urlbar.pocket.featureGate", false);
user_pref("browser.urlbar.weather.featureGate", false);
user_pref("browser.urlbar.yelp.featureGate", false);
user_pref("browser.urlbar.clipboard.featureGate", false);
user_pref("browser.urlbar.suggest.topsites", false);
user_pref("browser.urlbar.suggest.weather", false);
user_pref("browser.urlbar.suggest.yelp", false);
user_pref("browser.urlbar.suggest.addons", false);
user_pref("browser.urlbar.suggest.mdn", false);
user_pref("browser.urlbar.suggest.pocket", false);
user_pref("general.smoothScroll", true);
user_pref("general.smoothScroll.mouseWheel.durationMaxMS", 25);
user_pref("general.smoothScroll.mouseWheel.durationMinMS", 10);
user_pref("general.smoothScroll.lines.durationMaxMS", 25);
user_pref("general.smoothScroll.lines.durationMinMS", 10);
user_pref("toolkit.cosmeticAnimations.enabled", false);
user_pref("ui.prefersReducedMotion", 1);
user_pref("ui.tooltip.delay_ms", 600);
user_pref("widget.windows.mica", false);
user_pref("widget.windows.mica.popups", 0);
user_pref("browser.tabs.closeWindowWithLastTab", true);

// --- 10. РЈРїСЂРѕС‰РµРЅРёРµ РїСЂРѕС†РµСЃСЃРѕРІ Gecko (Р±РµР· СѓС‚РµС‡РєРё D3D11 Commit) + СЃРЅРёР¶РµРЅРёРµ С„РѕРЅРѕРІРѕР№ РЅР°РіСЂСѓР·РєРё ---
// Р’С‹РґРµР»РµРЅРЅС‹Р№ GPU-РєРѕРјРїРѕР·РёС‚РѕСЂ WebRender (`layers.gpu-process.enabled = true`) РїСЂРµРґРѕС‚РІСЂР°С‰Р°РµС‚
// СѓС‚РµС‡РєСѓ D3D11-С‚РµРєСЃС‚СѓСЂ РІ Parent, RDD РІРєР»СЋС‡С‘РЅ РґР»СЏ РґРµРєРѕРґРёСЂРѕРІР°РЅРёСЏ РІРёРґРµРѕ (VP8/VP9/AV1/WebM),
// Р° WebExtensions / Socket / Utility / PrivilegedMozilla / ML РѕС‚РєР»СЋС‡РµРЅС‹.
user_pref("layers.gpu-process.enabled", true);
user_pref("layers.acceleration.disabled", false);
user_pref("gfx.webrender.software", false);
user_pref("gfx.webrender.compositor", true);
user_pref("gfx.webrender.dcomp-win.enabled", true);
user_pref("gfx.webrender.precache-shaders", false);
user_pref("gfx.webrender.shader-warmup", false);
user_pref("layout.frame_rate", -1);
user_pref("layers.offmainthreadcomposition.frame-rate", -1);
user_pref("gfx.vsync.compositor.unobserve-count", 2);
user_pref("layout.css.stylo-threads", 2);
user_pref("apz.frame_delay.enabled", true);
user_pref("apz.paint_skipping.enabled", true);
user_pref("apz.overscroll.enabled", false);
user_pref("nglayout.initialpaint.delay", 0);
user_pref("extensions.webextensions.remote", false);
user_pref("network.process.enabled", false);
user_pref("network.http.network_access_on_socket_process.enabled", false);
user_pref("media.rdd-process.enabled", true);
user_pref("media.utility-process.enabled", false);
user_pref("media.utility-mf-cdm.enabled", false);
user_pref("media.utility-applemedia.enabled", false);
user_pref("browser.opaqueResponseBlocking.javascriptValidator", false);
user_pref("widget.windows.utility_process_file_picker", -1);
user_pref("media.wmf.media-engine.enabled", 0);
user_pref("media.utility-ffvpx.enabled", false);
user_pref("media.utility-wmf.enabled", false);
user_pref("media.utility-opus.enabled", false);
user_pref("media.utility-vorbis.enabled", false);
user_pref("media.utility-wav.enabled", false);
user_pref("browser.launcherProcess.enabled", false);
user_pref("security.utility_pkcs11_module.enabled", false);
user_pref("browser.tabs.remote.separatePrivilegedContentProcess", false);
user_pref("browser.tabs.remote.separatePrivilegedMozillaWebContentProcess", false);
user_pref("browser.tabs.remote.separateFileUriProcess", false);
user_pref("browser.ml.llama.hwInference", false);

// РЎР±Р°Р»Р°РЅСЃРёСЂРѕРІР°РЅРЅС‹Р№ РїСѓР» РґРѕ 2 РєРѕРЅС‚РµРЅС‚-РїСЂРѕС†РµСЃСЃРѕРІ (1 РІРєР»Р°РґРєР° = 1 РїСЂРѕС†РµСЃСЃ Р±РµР· prelaunch,
// Fission РІС‹РєР»СЋС‡РµРЅ)
user_pref("fission.autostart", false);
user_pref("fission.webContentIsolationStrategy", 0);
user_pref("dom.ipc.processCount", 2);
user_pref("dom.ipc.processCount.webIsolated", 1);
user_pref("dom.ipc.processCount.webCOOP+COEP", 1);
user_pref("dom.ipc.processCount.webServiceWorker", 1);
user_pref("dom.ipc.processCount.privilegedabout", 1);
user_pref("dom.ipc.processCount.file", 1);
user_pref("dom.ipc.processCount.webLargeAllocation", 1);
user_pref("dom.ipc.processCount.privilegedmozilla", 1);
user_pref("dom.ipc.processCount.inference", 0);
user_pref("dom.ipc.processPrelaunch.enabled", false);
user_pref("dom.ipc.processPrelaunch.fission.number", 0);
user_pref("dom.ipc.keepProcessesAlive.web", 0);
user_pref("dom.ipc.keepProcessesAlive.webIsolated", 0);
user_pref("dom.ipc.keepProcessesAlive.webServiceWorker", 0);
user_pref("dom.ipc.keepProcessesAlive.webCOOP+COEP", 0);
user_pref("dom.ipc.keepProcessesAlive.file", 0);
user_pref("dom.ipc.keepProcessesAlive.extension", 0);
user_pref("dom.ipc.keepProcessesAlive.privilegedabout", 0);
user_pref("dom.ipc.keepProcessesAlive.privilegedmozilla", 0);
user_pref("dom.ipc.keepProcessesAlive.prealloc", 0);
user_pref("browser.tabs.remote.warmup.enabled", false);
user_pref("browser.tabs.remote.warmup.maxTabs", 0);
user_pref("dom.serviceWorkers.idle_timeout", 3000);
user_pref("dom.workers.maxPerDomain", 2);
user_pref("media.autoplay.default", 5);
user_pref("media.block-autoplay-until-in-foreground", true);
user_pref("nglayout.enable_drag_images", false);

// РџРѕР»РЅРѕСЃС‚СЊСЋ РѕС‚РєР»СЋС‡Р°РµРј bfcache (Р·Р°РјРѕСЂРѕР¶РµРЅРЅС‹Рµ РєРѕРїРёРё РїСЂРѕС€Р»С‹С… СЃС‚СЂР°РЅРёС† РІ RAM)
user_pref("browser.sessionhistory.max_total_viewers", 0);
user_pref("browser.sessionhistory.max_entries", 4);
user_pref("fission.bfcacheInParent", false);

// РЎР±Р°Р»Р°РЅСЃРёСЂРѕРІР°РЅРЅС‹Рµ Р»РёРјРёС‚С‹ РєСЌС€РµР№ (Р±С‹СЃС‚СЂР°СЏ РїСЂРѕРіСЂСѓР·РєР° СЃР°Р№С‚РѕРІ Рё РєР°СЂС‚ Р±РµР· СЂРµ-РґРµРєРѕРґРёСЂРѕРІР°РЅРёСЏ Рё Р»РёС€РЅРµРіРѕ СЂР°Р·РґСѓРІР°РЅРёСЏ РћР—РЈ)
user_pref("browser.cache.memory.enable", true);
user_pref("browser.cache.memory.capacity", 2048);
user_pref("browser.cache.memory.max_entry_size", 512);
user_pref("image.mem.discardable", true);
user_pref("image.mem.animated.discardable", true);
user_pref("image.mem.surfacecache.max_size_kb", 8192);
user_pref("image.mem.surfacecache.size_factor", 16);
user_pref("image.mem.surfacecache.min_expiration_ms", 12000);
user_pref("image.mem.surfacecache.discard_factor", 2);
user_pref("image.mem.max_decoded_image_kb", 2048);
user_pref("image.mem.decode_bytes_at_a_time", 524288);
user_pref("image.multithreaded_decoding.limit", 2);
user_pref("image.mem.shared.unmap.min_expiration_ms", 1000);
user_pref("image.mem.shared.unmap.force-enabled", true);
user_pref("media.cubeb.sandbox", true);
user_pref("media.memory_cache_max_size", 2048);
user_pref("media.memory_caches_combined_limit_kb", 4096);
user_pref("media.cache_size", 4096);
user_pref("media.mediasource.eviction_threshold.audio", 8388608);
user_pref("media.mediasource.eviction_threshold.video", 6291456);
user_pref("media.cache_readahead_limit", 15);
user_pref("media.cache_resume_threshold", 5);
user_pref("media.suspend-bkgnd-video.enabled", true);
user_pref("gfx.canvas.accelerated", false);
user_pref("gfx.canvas.accelerated.cache-items", 128);
user_pref("gfx.canvas.accelerated.cache-size", 4);
user_pref("layers.max-active-gl-contexts", 2);
user_pref("webgl.disabled", false);
user_pref("webgl.msaa-samples", 0);
user_pref("webgl.max-warnings-per-context", 0);
// Р’ Gecko 162.0.2 РїСЂРµС„ gfx.webrender.low-memory РѕС‚СЃСѓС‚СЃС‚РІСѓРµС‚; РёСЃРїРѕР»СЊР·СѓРµРј Р°РєС‚СѓР°Р»СЊРЅС‹Рµ РїСЂРµС„С‹ WebRender
user_pref("gfx.webrender.trim-paused-renderers.mode", 0);
user_pref("gfx.webrender.compositor.surface-pool-size", 3);
user_pref("gfx.webrender.max-shared-surface-size", 1024);
user_pref("gfx.webrender.picture-tile-width", 512);
user_pref("gfx.webrender.picture-tile-height", 512);
user_pref("gfx.webrender.batched-texture-uploads", true);
user_pref("gfx.webrender.program-binary-disk", true);
user_pref("gfx.webrender.max-partial-present-rects", -1);
user_pref("gfx.content.skia-font-cache-size", 12);
user_pref("layout.throttled_frame_rate", 30);
user_pref("browser.cache.disk.enable", false);
user_pref("browser.cache.disk.smart_size.enabled", false);
user_pref("browser.cache.disk.capacity", 0);
user_pref("browser.cache.disk.metadata_memory_limit", 256);
user_pref("browser.cache.disk.max_entry_size", 2048);
user_pref("browser.cache.offline.enable", false);
user_pref("network.buffer.cache.size", 16384);
user_pref("network.buffer.cache.count", 6);
user_pref("network.dnsCacheEntries", 512);
user_pref("network.dnsCacheExpiration", 600);
user_pref("network.http.max-persistent-connections-per-server", 8);
user_pref("network.ssl_tokens_cache_capacity", 1024);
user_pref("network.predictor.enabled", false);
user_pref("network.predictor.enable-prefetch", false);
user_pref("network.http.rcwn.enabled", true);
// РћС‚РєР»СЋС‡Р°РµРј QUIC/HTTP3 (UDP 443), РєРѕС‚РѕСЂС‹Р№ С‡Р°СЃС‚Рѕ Р·Р°Р»РёРїР°РµС‚ РЅР° TUN/VPN-С‚СѓРЅРЅРµР»СЏС… (СѓР±РёСЂР°РµС‚ РїРѕРґРІРёСЃР°РЅРёРµ В«РћР¶РёРґР°РЅРёРµ РѕС‚РІРµС‚Р°вЂ¦В» Рё С‡С‘СЂРЅС‹Рµ РїРѕР»РѕСЃС‹ РЅР° РєР°СЂС‚Р°С…!)
user_pref("network.http.http3.enable", false);
user_pref("browser.tabs.remote.tabCacheSize", 0);

// РЎР±Р°Р»Р°РЅСЃРёСЂРѕРІР°РЅРЅС‹Р№ РёРЅРєСЂРµРјРµРЅС‚Р°Р»СЊРЅС‹Р№ SpiderMonkey GC РґР»СЏ Gecko 162.0.2 Р±РµР· idle/startup CPU-РїРёРєРѕРІ
user_pref("javascript.options.mem.gc_compacting", true);
user_pref("javascript.options.mem.gc_per_zone", true);
user_pref("javascript.options.mem.gc_incremental", true);
user_pref("javascript.options.mem.gc_balanced_heap_limits", true);
user_pref("javascript.options.mem.gc_high_frequency_heap_growth_max", 120);
user_pref("javascript.options.mem.gc_high_frequency_heap_growth_min", 125);
user_pref("javascript.options.mem.gc_high_frequency_small_heap_growth", 150);
user_pref("javascript.options.mem.gc_heap_growth_factor", 20);
user_pref("javascript.options.mem.gc_low_frequency_heap_growth", 125);
user_pref("javascript.options.mem.gc_allocation_threshold_mb", 6);
user_pref("javascript.options.mem.gc_dynamic_heap_growth", true);
user_pref("javascript.options.mem.gc_malloc_threshold_base_mb", 8);
user_pref("javascript.options.mem.gc_min_empty_chunk_count", 1);
user_pref("javascript.options.mem.gc_max_empty_chunk_count", 1);
user_pref("javascript.options.mem.nursery.max_kb", 4096);
user_pref("javascript.options.mem.gc_incremental_slice_ms", 4);
user_pref("javascript.options.mem.gc_max_helper_threads", 2);
user_pref("javascript.options.mem.gc_max_parallel_marking_threads", 1);
user_pref("javascript.options.concurrent_multiprocess_gcs.max", 1);
user_pref("javascript.options.concurrent_multiprocess_gcs.cpu_divisor", 4);
user_pref("javascript.options.mem.gc_parallel_marking", false);
// РљРѕРјРїР°РєС‚РёС„РёРєР°С†РёСЏ РєСѓС‡Рё SpiderMonkey РїСЂРё РїСЂРѕСЃС‚РѕРµ 5СЃ Р±РµР· РІРјРµС€Р°С‚РµР»СЊСЃС‚РІР° РІ РєРѕСЂРѕС‚РєРёРµ РёРЅС‚РµСЂР°РєС‚РёРІРЅС‹Рµ РѕРєРЅР°
user_pref("javascript.options.compact_on_user_inactive", true);
user_pref("javascript.options.compact_on_user_inactive_delay", 4000);
user_pref("javascript.options.blinterp.threshold", 10);
user_pref("javascript.options.baselinejit.threshold", 100);
user_pref("javascript.options.ion", true);
user_pref("javascript.options.ion.offthread_compilation", true);
user_pref("javascript.options.ion.threshold", 1000);
user_pref("javascript.options.wasm_optimizingjit", true);
user_pref("javascript.options.discardSystemSource", true);
user_pref("memory.ghost_window_timeout_seconds", 15);

// РњСЏРіРєРѕРµ Р·Р°РјРµРґР»РµРЅРёРµ С„РѕРЅРѕРІС‹С… С‚Р°Р№РјРµСЂРѕРІ (СЃРѕС…СЂР°РЅСЏРµС‚ Р»С‘РіРєРёРµ TCP/WebSocket СЃРѕРµРґРёРЅРµРЅРёСЏ Рё СЃРЅРёР¶Р°РµС‚ С„РѕРЅРѕРІС‹Р№ CPU)
user_pref("dom.timeout.enable_budget_timer_throttling", true);
user_pref("dom.min_background_timeout_value", 5000);
user_pref("dom.min_background_timeout_value_without_budget_throttling", 5000);
user_pref("dom.timeout.throttling_delay", 3000);
user_pref("dom.timeout.budget_throttling_max_delay", 15000);

// РћС‚РєР»СЋС‡РµРЅРёРµ С‚СЏР¶С‘Р»С‹С… РЅРµРёСЃРїРѕР»СЊР·СѓРµРјС‹С… РїРѕРґСЃРёСЃС‚РµРј (WASM-РїРµСЂРµРІРѕРґС‡РёРє, Readability, С‚СЂРµРєРёРЅРі РёСЃС‚РѕСЂРёРё, СЃРёРЅС‚РµР· СЂРµС‡Рё)
user_pref("browser.translations.enable", false);
user_pref("reader.parse-on-load.enabled", false);
user_pref("browser.places.interactions.enabled", false);
user_pref("places.history.expiration.transient_current_max_pages", 500);
user_pref("layout.css.visited_links_enabled", false);
user_pref("browser.shopping.experience2023.enabled", false);
user_pref("browser.send_pings", false);
user_pref("beacon.enabled", false);
user_pref("dom.battery.enabled", false);
user_pref("dom.gamepad.enabled", false);
user_pref("media.webspeech.synth.enabled", false);
user_pref("media.webspeech.recognition.enable", false);
user_pref("browser.sessionstore.max_tabs_undo", 2);
user_pref("browser.sessionstore.max_windows_undo", 1);
user_pref("browser.sessionstore.max_serialize_back", 3);
user_pref("browser.sessionstore.max_serialize_forward", 1);
user_pref("browser.sessionstore.interval", 300000);
// Р›РµРЅРёРІРѕРµ РІРѕСЃСЃС‚Р°РЅРѕРІР»РµРЅРёРµ С„РѕРЅРѕРІС‹С… Рё Р·Р°РєСЂРµРїР»С‘РЅРЅС‹С… РІРєР»Р°РґРѕРє РїСЂРё СЃС‚Р°СЂС‚Рµ (СѓР±РёСЂР°РµС‚ СЃС‚Р°СЂС‚РѕРІС‹Р№ СЂР°Р·РіРѕРЅ РґРѕ 400вЂ“500 РњР‘ РћР—РЈ!)
user_pref("browser.sessionstore.restore_on_demand", true);
user_pref("browser.sessionstore.restore_pinned_tabs_on_demand", true);
user_pref("browser.sessionstore.restore_tabs_lazily", true);
// РћС‚РєР»СЋС‡Р°РµРј Р¶С‘СЃС‚РєСѓСЋ Р°РІС‚РѕРІС‹РіСЂСѓР·РєСѓ Firefox, С‡С‚РѕР±С‹ СЂР°Р±РѕС‚Р°Р»Р° РјСЏРіРєР°СЏ Р·Р°РјРѕСЂРѕР·РєР° LittleChrome Р±РµР· РїРµСЂРµР·Р°РіСЂСѓР·РєРё Рё РїРѕС‚РµСЂРё РґР°РЅРЅС‹С…
user_pref("browser.tabs.unloadOnLowMemory", false);
user_pref("browser.tabs.min_inactive_duration_before_unload", 60000);
user_pref("accessibility.force_disabled", 1);
user_pref("network.http.speculative-parallel-limit", 2);
user_pref("network.prefetch-next", false);
user_pref("network.dns.disablePrefetch", false);
user_pref("network.trr.request_timeout_ms", 600);
user_pref("network.trr.early-AAAA", true);
user_pref("browser.places.speculativeConnect.enabled", false);
user_pref("browser.urlbar.speculativeConnect.enabled", false);

// РћС‚РєР»СЋС‡РµРЅРёРµ РЅРµРёСЃРїРѕР»СЊР·СѓРµРјРѕРіРѕ parent-bloat (Normandy, Nimbus, Sidebar Revamp, Push, PiP, SafeBrowsing remote)
user_pref("sidebar.revamp", false);
user_pref("app.normandy.enabled", false);
user_pref("app.normandy.first_run", false);
user_pref("app.normandy.api_url", "");
user_pref("app.normandy.shieldLearnMoreUrl", "");
user_pref("messaging-system.rsexperimentloader.enabled", false);
user_pref("nimbus.rollouts.enabled", false);
user_pref("browser.safebrowsing.downloads.enabled", false);
user_pref("browser.safebrowsing.downloads.remote.enabled", false);
user_pref("browser.safebrowsing.downloads.remote.block_potentially_unwanted", false);
user_pref("browser.safebrowsing.downloads.remote.block_uncommon", false);
user_pref("browser.safebrowsing.blockedURIs.enabled", false);
user_pref("browser.contentblocking.report.lockwise.enabled", false);
user_pref("browser.contentblocking.report.monitor.enabled", false);
user_pref("browser.contentblocking.report.vpn.enabled", false);
user_pref("browser.ipProtection.enabled", false);
user_pref("signon.storage.rust.active", false);
user_pref("dom.push.enabled", false);
user_pref("dom.webnotifications.serviceworker.enabled", false);
user_pref("browser.region.update.enabled", false);
user_pref("browser.region.network.url", "");
user_pref("browser.search.geoip.url", "");
user_pref("media.videocontrols.picture-in-picture.video-toggle.enabled", false);
user_pref("browser.uitour.enabled", false);
user_pref("extensions.webcompat-reporter.enabled", false);
user_pref("browser.backup.enabled", false);
user_pref("browser.profiles.enabled", false);
user_pref("browser.contentanalysis.enabled", false);
user_pref("browser.taskbar.lists.enabled", false);
// Р—Р°РїСЂРµС‰Р°РµРј Firefox РїРµСЂРµР·Р°РїРёСЃС‹РІР°С‚СЊ AppUserModelID РѕРєРЅР° РЅР° "Firefox Developer Edition" РЅР° РїР°РЅРµР»Рё Р·Р°РґР°С‡
user_pref("taskbar.grouping.useprofile", false);
// Р“Р°СЂР°РЅС‚РёСЂСѓРµРј СЂР°Р±РѕС‚Сѓ Widevine DRM Рё OpenH264 (GMP / EME РїР»Р°РіРёРЅС‹)
user_pref("media.eme.enabled", true);
user_pref("media.gmp-provider.enabled", true);
user_pref("media.gmp-manager.updateEnabled", true);
user_pref("media.gmp-widevinecdm.enabled", true);
user_pref("media.gmp-widevinecdm.visible", true);
user_pref("media.gmp-widevinecdm.autoupdate", true);
user_pref("media.gmp-gmpopenh264.enabled", true);
user_pref("media.gmp-gmpopenh264.visible", true);
user_pref("media.gmp-gmpopenh264.autoupdate", true);
// РЈРґР°Р»С‘РЅРЅС‹Р№ DNS С‡РµСЂРµР· SOCKS5 РїСЂРё РёСЃРїРѕР»СЊР·РѕРІР°РЅРёРё Tor
user_pref("network.proxy.socks_remote_dns", true);

// РќР°СЃС‚СЂРѕР№РєРё РІСЃС‚СЂРѕРµРЅРЅРѕРіРѕ Memory Saver LittleChrome (Р°РІС‚РѕСѓСЃС‹РїР»РµРЅРёРµ РЅРµР°РєС‚РёРІРЅС‹С… РІРєР»Р°РґРѕРє С‡РµСЂРµР· 2 РјРёРЅ)
user_pref("littlechrome.memorySaver.enabled", true);
user_pref("littlechrome.memorySaver.idleMinutes", 2);

// --- 11. РџСЂРёРІР°С‚РЅРѕСЃС‚СЊ РРЅРєРѕРіРЅРёС‚Рѕ, РџРѕРёСЃРє Рё DNS-over-HTTPS ---
// РР·РѕР»СЏС†РёСЏ РєСѓРєРё РІ РёРЅРєРѕРіРЅРёС‚Рѕ С‚РѕР»СЊРєРѕ РІ RAM (5 = Total Cookie Protection, Р±РµР· Р·Р°РїРёСЃРё РЅР° РґРёСЃРє)
user_pref("network.cookie.cookieBehavior.pbmode", 5);
user_pref("browser.privatebrowsing.forceMediaMemoryCache", true);
user_pref("privacy.fingerprintingProtection.pbmode", false);
user_pref("privacy.trackingprotection.pbmode.enabled", false);
// РЎРѕРІРјРµСЃС‚РёРјРѕСЃС‚СЊ СЃ Р»РѕРєР°Р»СЊРЅС‹РјРё РїРѕРјРѕС‰РЅРёРєР°РјРё Рё СЃР»СѓР¶Р±Р°РјРё (127.0.0.1 / СЃРёСЃС‚РµРјРЅС‹Рµ РєРѕСЂРЅРµРІС‹Рµ СЃРµСЂС‚РёС„РёРєР°С‚С‹)
user_pref("security.enterprise_roots.enabled", true);
user_pref("dom.security.https_only_mode.upgrade_local", false);
user_pref("network.lna.blocking", false);
user_pref("network.lna.block_trackers", false);
user_pref("network.lna.etp.enabled", false);
user_pref("network.websocket.allowInsecureFromHTTPS", true);
// РћС‚РґРµР»СЊРЅС‹Р№ РїРѕРёСЃРє РІ СЂРµР¶РёРјРµ РёРЅРєРѕРіРЅРёС‚Рѕ (С‚РѕР»СЊРєРѕ DuckDuckGo РёР»Рё Tor)
user_pref("browser.search.separatePrivateDefault", true);
user_pref("browser.search.separatePrivateDefault.enabled", true);
user_pref("browser.search.separatePrivateDefault.ui.enabled", true);
// РЎРїРёСЃРѕРє РїСЂРѕРІР°Р№РґРµСЂРѕРІ DNS-over-HTTPS РґР»СЏ РЅР°С‚РёРІРЅС‹С… РЅР°СЃС‚СЂРѕРµРє Firefox (Cloudflare, Google, OpenDNS вЂ” Р±РµР· NextDNS)
user_pref("doh-rollout.provider-list", "[{\"id\":\"cloudflare\",\"uri\":\"https://mozilla.cloudflare-dns.com/dns-query\",\"UIName\":\"Cloudflare (1.1.1.1)\",\"http3First\":true,\"autoDefault\":true,\"canonicalName\":\"\"},{\"id\":\"google\",\"uri\":\"https://dns.google/dns-query\",\"UIName\":\"Google (8.8.8.8)\",\"http3First\":true,\"autoDefault\":false,\"canonicalName\":\"\"},{\"id\":\"opendns\",\"uri\":\"https://doh.opendns.com/dns-query\",\"UIName\":\"OpenDNS (208.67.222.222)\",\"http3First\":false,\"autoDefault\":false,\"canonicalName\":\"\"}]");
user_pref("network.trr.default_provider_uri", "https://mozilla.cloudflare-dns.com/dns-query");
// Р РµР¶РёРј В«РўРѕР»СЊРєРѕ HTTPSВ» Р·Р°РґР°С‘С‚СЃСЏ С‡РµСЂРµР· AutoConfig (defaultPref РІ littlechrome.cfg), С‡С‚РѕР±С‹ РІС‹Р±РѕСЂ РїРѕР»СЊР·РѕРІР°С‚РµР»СЏ СЃРѕС…СЂР°РЅСЏР»СЃСЏ!

// --- 12. РћС‚РєР»СЋС‡РµРЅРёРµ С„РѕРЅРѕРІС‹С… +30СЃ Р·Р°РґР°С‡ РѕР±РЅРѕРІР»РµРЅРёР№ / РїРѕСЂС‚Р°Р»РѕРІ / SafeBrowsing (AMO Рё GMP-РїР»Р°РіРёРЅС‹ РЅРµ Р·Р°С‚СЂРѕРЅСѓС‚С‹) ---
user_pref("extensions.systemAddon.update.enabled", false);
user_pref("extensions.systemAddon.update.url", "");
user_pref("app.update.auto", false);
user_pref("app.update.checkInstallTime", false);
// РћР±РЅРѕРІР»РµРЅРёСЏ Р±РµР· СЃР»СѓР¶Р±С‹ Windows Maintenance Service (pending РІРјРµСЃС‚Рѕ pending-service вЂ” РЅРѕР»СЊ UAC!)
user_pref("app.update.service.enabled", false);
user_pref("app.update.staging.enabled", true);
user_pref("app.feedback.baseURL", "");
user_pref("browser.search.update", false);
user_pref("network.captive-portal-service.enabled", false);
user_pref("captivedetect.canonicalURL", "");
user_pref("network.connectivity-service.enabled", false);
user_pref("network.connectivity-service.IPv4.url", "");
user_pref("network.connectivity-service.IPv6.url", "");
user_pref("browser.safebrowsing.provider.google4.dataSharing.enabled", false);
user_pref("browser.safebrowsing.provider.google4.dataSharingURL", "");
user_pref("browser.safebrowsing.provider.google4.reportURL", "");
user_pref("browser.safebrowsing.provider.google4.reportMalwareMistakeURL", "");
user_pref("browser.safebrowsing.provider.google4.reportPhishMistakeURL", "");
user_pref("browser.safebrowsing.provider.mozilla.lists", "");
user_pref("browser.safebrowsing.malware.enabled", false);
user_pref("browser.safebrowsing.phishing.enabled", false);
user_pref("extensions.blocklist.enabled", false);
user_pref("services.blocklist.update_enabled", false);
user_pref("security.remote_settings.crlite_filters.enabled", false);
user_pref("security.remote_settings.intermediates.enabled", false);
user_pref("browser.safebrowsing.provider.mozilla.updateURL", "");
user_pref("browser.safebrowsing.provider.mozilla.gethashURL", "");
user_pref("browser.safebrowsing.provider.google4.updateURL", "");
user_pref("browser.safebrowsing.provider.google4.gethashURL", "");
user_pref("browser.safebrowsing.provider.google.updateURL", "");
user_pref("browser.safebrowsing.provider.google.gethashURL", "");
user_pref("browser.search.serpEventTelemetry.enabled", false);
user_pref("browser.search.serpEventTelemetryCategorization.enabled", false);
user_pref("browser.newtabpage.activity-stream.discoverystream.enabled", false);
user_pref("toolkit.telemetry.server", "data:,");

// --- 13. РџРѕРґР°РІР»РµРЅРёРµ +30СЃ / +60СЃ С„РѕРЅРѕРІС‹С… Р·Р°РґР°С‡ СЃРІРµР¶РµРіРѕ РїСЂРѕС„РёР»СЏ (Widevine DRM, DoH, РџРѕРёСЃРє Рё РѕР±РЅРѕРІР»РµРЅРёСЏ РїСЂРёР»РѕР¶РµРЅРёСЏ СЃРѕС…СЂР°РЅРµРЅС‹!) ---
user_pref("services.settings.server", "");
user_pref("services.settings.poll_interval", 86400);
user_pref("security.remote_settings.onecrl.enabled", false);
user_pref("browser.topsites.contile.enabled", false);
user_pref("browser.topsites.useRemoteSetting", false);
user_pref("browser.newtabpage.activity-stream.default.sites", "");
user_pref("browser.newtabpage.activity-stream.feeds.favicon", false);
user_pref("browser.newtabpage.activity-stream.feeds.places", false);
user_pref("browser.newtabpage.activity-stream.feeds.systemtick", false);
user_pref("browser.newtabpage.activity-stream.asrouter.useRemoteL10n", false);
user_pref("browser.newtabpage.activity-stream.improvesearch.topSiteSearchShortcuts", false);
user_pref("doh-rollout.disable-heuristics", true);
user_pref("browser.laterrun.enabled", false);
user_pref("browser.shell.didSkipDefaultBrowserCheckOnFirstRun", true);
user_pref("datareporting.policy.firstRunURL", "");
user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);
user_pref("toolkit.telemetry.ecosystemtelemetry.enabled", false);
user_pref("toolkit.telemetry.hybridContent.enabled", false);
user_pref("network.trr.confirmation_telemetry_enabled", false);
// РЈСЃС‚СЂР°РЅРµРЅРёРµ +31..35СЃ РІСЃРїР»РµСЃРєР° UpdateTimerManager Рё С„РѕРЅРѕРІРѕРіРѕ С‚Р°СЂРіРµС‚РёРЅРіР° (Widevine DRM Рё AMO РЅРµ Р·Р°С‚СЂРѕРЅСѓС‚С‹!)
user_pref("app.update.timerFirstInterval", 600000);
user_pref("app.update.timerMinimumDelay", 300);
user_pref("app.update.background.enabled", false);
user_pref("app.update.background.scheduling.enabled", false);
user_pref("app.update.background.messaging.targeting.snapshot.intervalSec", 2147483);
user_pref("app.update.url", "");
user_pref("app.update.url.manual", "");
user_pref("app.update.url.details", "");
user_pref("app.update.bits.enabled", false);
user_pref("extensions.quarantinedDomains.enabled", false);
user_pref("browser.safebrowsing.downloads.remote.url", "");
user_pref("toolkit.telemetry.initDelay", 86400);
user_pref("browser.newtabpage.activity-stream.prerender", false);
user_pref("browser.bookmarks.restore_default_bookmarks", false);

