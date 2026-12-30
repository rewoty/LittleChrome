// ============================================================================
// LittleChrome — Firefox (Gecko) Profile Configuration
// Автоматически применяется лаунчером при каждом запуске браузера.
// ============================================================================

// --- 1. Включение кастомного интерфейса Chrome (userChrome.css / userContent.css) ---
user_pref("toolkit.legacyUserProfileCustomizations.stylesheets", true);
user_pref("svg.context-properties.content.enabled", true);
user_pref("layout.css.has-selector.enabled", true);
user_pref("layout.css.color-mix.enabled", true);

// --- 2. Заголовок окна, карточка вкладки (с ОЗУ при наведении) и вид как в Chrome ---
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

// Чистая и лёгкая домашняя/новая вкладка LittleChrome:
// ТОЛЬКО логотип LittleChrome + строка поиска, без виджетов, ярлыков, новостей и предзагрузки.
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
user_pref("browser.newtabpage.activity-stream.feeds.aboutpreferences", true);
user_pref("browser.newtabpage.activity-stream.section.highlights.includePocket", false);
user_pref("browser.newtabpage.activity-stream.section.highlights.includeBookmarks", false);
user_pref("browser.newtabpage.activity-stream.section.highlights.includeDownloads", false);
user_pref("browser.newtabpage.activity-stream.section.highlights.includeVisited", false);
user_pref("browser.newtabpage.activity-stream.customizationMenu.enabled", true);

// --- 3. Убрать подчёркивание букв (accesskey-мнемоники) в настройках и меню ---
user_pref("ui.key.menuAccessKey", 0);
user_pref("ui.key.menuAccessKeyFocuses", false);
user_pref("ui.key.chromeAccess", 0);
user_pref("ui.key.contentAccess", 0);
user_pref("intl.menuitems.alwaysappendaccesskeys", false);

// --- 4. Полное удаление и блокировка ВСЕХ ИИ / ML функций Firefox (148–151+) ---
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

// --- 5. Отключение авторизации и синхронизации Firefox Account (Mozilla Sync) ---
user_pref("identity.fxaccounts.enabled", false);
user_pref("identity.fxaccounts.toolbar.enabled", false);
user_pref("identity.fxaccounts.pairing.enabled", false);
user_pref("services.sync.engine.passwords", false);

// --- 6. Настройки автозаполнения (signon.* по умолчанию задаются через AutoConfig littlechrome.cfg, чтобы выбор пользователя сохранялся) ---
user_pref("extensions.formautofill.creditCards.enabled", false);

// --- 7. Расширения, темы и плагины (AMO + .xpi + OpenH264 + Widevine + встроенный менеджер паролей) ---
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

// --- 8. Отключение лишних приветственных окон, экранов Safe Mode и телеметрии ---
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
user_pref("browser.newtabpage.activity-stream.newtabWallpapers.enabled", true);
user_pref("browser.newtabpage.activity-stream.newtabWallpapers.customWallpaper.enabled", true);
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

// --- 9. Поведение как в Chrome (поиск в омнибоксе, плавная прокрутка) ---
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
user_pref("general.smoothScroll.mouseWheel.durationMaxMS", 250);
user_pref("general.smoothScroll.mouseWheel.durationMinMS", 120);
user_pref("general.smoothScroll.lines.durationMaxMS", 200);
user_pref("general.smoothScroll.lines.durationMinMS", 100);
user_pref("toolkit.cosmeticAnimations.enabled", true);
user_pref("ui.prefersReducedMotion", 0);
user_pref("ui.tooltip.delay_ms", 600);
user_pref("widget.windows.mica", false);
user_pref("widget.windows.mica.popups", 0);
user_pref("browser.tabs.closeWindowWithLastTab", true);

// --- 10. Упрощение процессов Gecko (без утечки D3D11 Commit) + снижение фоновой нагрузки ---
// Выделенный GPU-композитор WebRender (`layers.gpu-process.enabled = true`) предотвращает
// утечку D3D11-текстур в Parent, RDD включён для декодирования видео (VP8/VP9/AV1/WebM),
// а WebExtensions / Socket / Utility / PrivilegedMozilla / ML отключены.
user_pref("layers.gpu-process.enabled", true);
user_pref("layers.acceleration.disabled", false);
user_pref("gfx.webrender.software", false);
user_pref("gfx.webrender.compositor", true);
user_pref("gfx.webrender.dcomp-win.enabled", true);
user_pref("gfx.webrender.precache-shaders", false);
user_pref("gfx.webrender.shader-warmup", false);
user_pref("layout.frame_rate", -1);
user_pref("layers.offmainthreadcomposition.frame-rate", -1);
user_pref("gfx.vsync.compositor.unobserve-count", 10);
user_pref("layout.css.stylo-threads", 2);
user_pref("apz.frame_delay.enabled", false);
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

// Сбалансированный пул до 2 контент-процессов (1 вкладка = 1 процесс без prelaunch,
// Fission выключен)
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

// Полностью отключаем bfcache (замороженные копии прошлых страниц в RAM)
user_pref("browser.sessionhistory.max_total_viewers", 0);
user_pref("browser.sessionhistory.max_entries", 4);
user_pref("fission.bfcacheInParent", false);

// Сбалансированные лимиты кэшей (быстрая прогрузка сайтов и карт без ре-декодирования и лишнего раздувания ОЗУ)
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
// В Gecko 162.0.2 преф gfx.webrender.low-memory отсутствует; используем актуальные префы WebRender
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
// Отключаем QUIC/HTTP3 (UDP 443), который часто залипает на TUN/VPN-туннелях (убирает подвисание «Ожидание ответа…» и чёрные полосы на картах!)
user_pref("network.http.http3.enable", false);
user_pref("browser.tabs.remote.tabCacheSize", 0);

// Сбалансированный инкрементальный SpiderMonkey GC для Gecko 162.0.2 без idle/startup CPU-пиков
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
// Компактификация кучи SpiderMonkey при простое 5с без вмешательства в короткие интерактивные окна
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

// Мягкое замедление фоновых таймеров (сохраняет лёгкие TCP/WebSocket соединения и снижает фоновый CPU)
user_pref("dom.timeout.enable_budget_timer_throttling", true);
user_pref("dom.min_background_timeout_value", 5000);
user_pref("dom.min_background_timeout_value_without_budget_throttling", 5000);
user_pref("dom.timeout.throttling_delay", 3000);
user_pref("dom.timeout.budget_throttling_max_delay", 15000);

// Отключение тяжёлых неиспользуемых подсистем (WASM-переводчик, Readability, трекинг истории, синтез речи)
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
// Ленивое восстановление фоновых и закреплённых вкладок при старте (убирает стартовый разгон до 400–500 МБ ОЗУ!)
user_pref("browser.sessionstore.restore_on_demand", true);
user_pref("browser.sessionstore.restore_pinned_tabs_on_demand", true);
user_pref("browser.sessionstore.restore_tabs_lazily", true);
// Отключаем жёсткую автовыгрузку Firefox, чтобы работала мягкая заморозка LittleChrome без перезагрузки и потери данных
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

// Отключение неиспользуемого parent-bloat (Normandy, Nimbus, Sidebar Revamp, Push, PiP, SafeBrowsing remote)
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
// Запрещаем Firefox перезаписывать AppUserModelID окна на "Firefox Developer Edition" на панели задач
user_pref("taskbar.grouping.useprofile", false);
// Гарантируем работу Widevine DRM и OpenH264 (GMP / EME плагины)
user_pref("media.eme.enabled", true);
user_pref("media.gmp-provider.enabled", true);
user_pref("media.gmp-manager.updateEnabled", true);
user_pref("media.gmp-widevinecdm.enabled", true);
user_pref("media.gmp-widevinecdm.visible", true);
user_pref("media.gmp-widevinecdm.autoupdate", true);
user_pref("media.gmp-gmpopenh264.enabled", true);
user_pref("media.gmp-gmpopenh264.visible", true);
user_pref("media.gmp-gmpopenh264.autoupdate", true);
// Удалённый DNS через SOCKS5 при использовании Tor
user_pref("network.proxy.socks_remote_dns", true);

// Настройки встроенного Memory Saver LittleChrome (автоусыпление неактивных вкладок через 2 мин)
user_pref("littlechrome.memorySaver.enabled", true);
user_pref("littlechrome.memorySaver.idleMinutes", 2);

// --- 11. Приватность Инкогнито, Поиск и DNS-over-HTTPS ---
// Изоляция куки в инкогнито только в RAM (5 = Total Cookie Protection, без записи на диск)
user_pref("network.cookie.cookieBehavior.pbmode", 5);
user_pref("browser.privatebrowsing.forceMediaMemoryCache", true);
user_pref("privacy.fingerprintingProtection.pbmode", false);
user_pref("privacy.trackingprotection.pbmode.enabled", false);
// Совместимость с локальными помощниками и службами (127.0.0.1 / системные корневые сертификаты)
user_pref("security.enterprise_roots.enabled", true);
user_pref("dom.security.https_only_mode.upgrade_local", false);
user_pref("network.lna.blocking", false);
user_pref("network.lna.block_trackers", false);
user_pref("network.lna.etp.enabled", false);
user_pref("network.websocket.allowInsecureFromHTTPS", true);
// Отдельный поиск в режиме инкогнито (только DuckDuckGo или Tor)
user_pref("browser.search.separatePrivateDefault", true);
user_pref("browser.search.separatePrivateDefault.enabled", true);
user_pref("browser.search.separatePrivateDefault.ui.enabled", true);
// Список провайдеров DNS-over-HTTPS для нативных настроек Firefox (Cloudflare, Google, OpenDNS — без NextDNS)
user_pref("doh-rollout.provider-list", "[{\"id\":\"cloudflare\",\"uri\":\"https://mozilla.cloudflare-dns.com/dns-query\",\"UIName\":\"Cloudflare (1.1.1.1)\",\"http3First\":true,\"autoDefault\":true,\"canonicalName\":\"\"},{\"id\":\"google\",\"uri\":\"https://dns.google/dns-query\",\"UIName\":\"Google (8.8.8.8)\",\"http3First\":true,\"autoDefault\":false,\"canonicalName\":\"\"},{\"id\":\"opendns\",\"uri\":\"https://doh.opendns.com/dns-query\",\"UIName\":\"OpenDNS (208.67.222.222)\",\"http3First\":false,\"autoDefault\":false,\"canonicalName\":\"\"}]");
user_pref("network.trr.default_provider_uri", "https://mozilla.cloudflare-dns.com/dns-query");
// Режим «Только HTTPS» задаётся через AutoConfig (defaultPref в littlechrome.cfg), чтобы выбор пользователя сохранялся!

// --- 12. Отключение фоновых +30с задач обновлений / порталов / SafeBrowsing (AMO и GMP-плагины не затронуты) ---
user_pref("extensions.systemAddon.update.enabled", false);
user_pref("extensions.systemAddon.update.url", "");
user_pref("app.update.auto", false);
user_pref("app.update.checkInstallTime", false);
// Обновления без службы Windows Maintenance Service (pending вместо pending-service — ноль UAC!)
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

// --- 13. Подавление +30с / +60с фоновых задач свежего профиля (Widevine DRM, DoH, Поиск и обновления приложения сохранены!) ---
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
// Устранение +31..35с всплеска UpdateTimerManager и фонового таргетинга (Widevine DRM и AMO не затронуты!)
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

