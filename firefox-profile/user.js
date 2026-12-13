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

// --- 6. Отключение встроенного менеджера паролей Firefox (используем LittleChrome Vault) ---
user_pref("signon.rememberSignons", false);
user_pref("signon.autofillForms", false);
user_pref("signon.generation.enabled", false);
user_pref("signon.management.page.breach-alerts.enabled", false);
user_pref("extensions.formautofill.creditCards.enabled", false);

// --- 7. Автоподключение встроенного расширения LittleChrome ---
user_pref("xpinstall.signatures.required", false);
user_pref("extensions.autoDisableScopes", 0);
user_pref("extensions.enabledScopes", 15);
user_pref("devtools.debugger.remote-enabled", true);
user_pref("devtools.debugger.prompt-connection", false);
user_pref("devtools.chrome.enabled", true);

// --- 8. Отключение лишних приветственных окон, экранов Safe Mode и телеметрии ---
user_pref("browser.aboutwelcome.enabled", false);
user_pref("trailhead.firstrun.didSeeAboutWelcome", true);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("toolkit.startup.max_resumed_crashes", -1);
user_pref("browser.sessionstore.resume_from_crash", false);
user_pref("datareporting.healthreport.uploadEnabled", false);
user_pref("toolkit.telemetry.enabled", false);
user_pref("toolkit.telemetry.unified", false);
user_pref("toolkit.telemetry.archive.enabled", false);
user_pref("toolkit.telemetry.bhrPing.enabled", false);
user_pref("toolkit.telemetry.shutdownPingSender.enabled", false);
user_pref("toolkit.telemetry.newProfilePing.enabled", false);
user_pref("toolkit.telemetry.updatePing.enabled", false);
user_pref("browser.ping-centre.telemetry", false);
user_pref("extensions.pocket.enabled", false);
user_pref("browser.discovery.enabled", false);
user_pref("app.shield.optoutstudies.enabled", false);

// --- 9. Поведение как в Chrome (поиск в омнибоксе, плавная прокрутка) ---
user_pref("keyword.enabled", true);
user_pref("browser.urlbar.trimURLs", true);
user_pref("browser.urlbar.suggest.quicksuggest.sponsored", false);
user_pref("browser.urlbar.suggest.quicksuggest.nonsponsored", false);
user_pref("browser.urlbar.quicksuggest.enabled", false);
user_pref("browser.urlbar.quicksuggest.remoteSettings.enabled", false);
user_pref("browser.urlbar.merino.enabled", false);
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
user_pref("browser.tabs.closeWindowWithLastTab", true);

// --- 10. Глубокая оптимизация движка Gecko + плавность 165 Гц ---
// Выделенный GPU-композитор WebRender для честных 165 Гц без рывков UI-потока,
// но БЕЗ предзагрузки всех шейдеров в RAM (precache-shaders=false экономит ~300+ МБ!)
// и без лишних процессов RDD/Utility/PrivilegedContent.
user_pref("layers.gpu-process.enabled", true);
user_pref("gfx.webrender.compositor", true);
user_pref("gfx.webrender.precache-shaders", false);
user_pref("layout.frame_rate", -1);
user_pref("apz.frame_delay.enabled", false);
user_pref("media.rdd-process.enabled", false);
user_pref("media.utility-process.enabled", false);
user_pref("browser.opaqueResponseBlocking.javascriptValidator", false);
user_pref("widget.windows.utility_process_file_picker", -1);
user_pref("media.wmf.media-engine.enabled", 0);
user_pref("media.utility-ffvpx.enabled", false);
user_pref("media.utility-wmf.enabled", false);
user_pref("media.utility-opus.enabled", false);
user_pref("media.utility-vorbis.enabled", false);
user_pref("media.utility-wav.enabled", false);
user_pref("browser.tabs.remote.separatePrivilegedContentProcess", false);
user_pref("browser.tabs.remote.separateFileUriProcess", false);

// Единый общий контент-процесс (вместо 2+ дублирующих процессов по 150-220 МБ каждый!)
user_pref("fission.webContentIsolationStrategy", 0);
user_pref("dom.ipc.processCount", 1);
user_pref("dom.ipc.processCount.webIsolated", 1);
user_pref("dom.ipc.processCount.file", 1);
user_pref("dom.ipc.processCount.webLargeAllocation", 1);
user_pref("dom.ipc.processCount.privilegedmozilla", 1);
user_pref("dom.ipc.processPrelaunch.enabled", false);
user_pref("dom.ipc.processPrelaunch.fission.number", 0);
user_pref("dom.ipc.keepProcessesAlive.web", 0);
user_pref("dom.ipc.keepProcessesAlive.privilegedabout", 0);
user_pref("browser.tabs.remote.warmup.enabled", false);
user_pref("browser.tabs.remote.warmup.maxTabs", 0);
user_pref("dom.serviceWorkers.idle_timeout", 3000);
user_pref("dom.workers.maxPerDomain", 2);
user_pref("media.autoplay.default", 5);
user_pref("media.block-autoplay-until-in-foreground", true);
user_pref("nglayout.enable_drag_images", false);

// Полностью отключаем bfcache (замороженные копии прошлых страниц в RAM)
user_pref("browser.sessionhistory.max_total_viewers", 0);
user_pref("browser.sessionhistory.max_entries", 8);
user_pref("fission.bfcacheInParent", false);

// Сбалансированные лимиты кэшей (быстрая прогрузка обложек Spotify при низком RAM)
user_pref("browser.cache.memory.enable", true);
user_pref("browser.cache.memory.capacity", 4096);
user_pref("browser.cache.memory.max_entry_size", 512);
user_pref("image.mem.discardable", true);
user_pref("image.mem.animated.discardable", true);
user_pref("image.mem.surfacecache.max_size_kb", 12288);
user_pref("image.mem.surfacecache.min_expiration_ms", 15000);
user_pref("image.mem.surfacecache.discard_factor", 2);
user_pref("image.mem.max_decoded_image_kb", 24576);
user_pref("image.mem.decode_bytes_at_a_time", 262144);
user_pref("image.mem.shared.unmap.min_expiration_ms", 10000);
user_pref("image.mem.shared.unmap.force-enabled", true);
user_pref("media.memory_cache_max_size", 2048);
user_pref("media.memory_caches_combined_limit_kb", 4096);
user_pref("media.cache_readahead_limit", 15);
user_pref("media.cache_resume_threshold", 10);
user_pref("gfx.canvas.accelerated.cache-items", 512);
user_pref("gfx.canvas.accelerated.cache-size", 4);
user_pref("gfx.webrender.max-shared-surface-size", 2048);
user_pref("gfx.webrender.program-binary-disk", true);
user_pref("gfx.webrender.max-partial-present-rects", 1);
user_pref("gfx.content.skia-font-cache-size", 2);
user_pref("browser.cache.disk.smart_size.enabled", false);
user_pref("browser.cache.disk.capacity", 98304);
user_pref("browser.cache.disk.metadata_memory_limit", 512);
user_pref("browser.cache.disk.max_entry_size", 8192);
user_pref("browser.cache.offline.enable", false);
user_pref("network.buffer.cache.size", 32768);
user_pref("network.buffer.cache.count", 32);
user_pref("network.dnsCacheEntries", 1024);
user_pref("network.dnsCacheExpiration", 300);
user_pref("network.http.max-persistent-connections-per-server", 8);
user_pref("network.ssl_tokens_cache_capacity", 1024);
user_pref("network.predictor.enabled", false);
user_pref("network.predictor.enable-prefetch", false);
user_pref("network.http.rcwn.enabled", false);
user_pref("browser.tabs.remote.tabCacheSize", 0);

// Сбалансированный SpiderMonkey GC + быстрый JIT (плавная работа без подлагиваний и без роста ОЗУ)
user_pref("javascript.options.mem.gc_compacting", true);
user_pref("javascript.options.mem.gc_per_zone", true);
user_pref("javascript.options.mem.gc_incremental", true);
user_pref("javascript.options.mem.gc_balanced_heap_limits", true);
user_pref("javascript.options.mem.gc_high_frequency_heap_growth_max", 118);
user_pref("javascript.options.mem.gc_high_frequency_heap_growth_min", 110);
user_pref("javascript.options.mem.gc_low_frequency_heap_growth", 110);
user_pref("javascript.options.mem.high_water_mark", 24);
user_pref("javascript.options.mem.gc_allocation_threshold_mb", 20);
user_pref("javascript.options.mem.gc_min_empty_chunk_count", 0);
user_pref("javascript.options.mem.gc_max_empty_chunk_count", 1);
user_pref("javascript.options.mem.nursery.max_kb", 4096);
user_pref("javascript.options.mem.gc_incremental_slice_ms", 8);
user_pref("javascript.options.compact_on_user_inactive", true);
user_pref("javascript.options.compact_on_user_inactive_delay", 12000);
user_pref("javascript.options.blinterp.threshold", 10);
user_pref("javascript.options.baselinejit.threshold", 40);
user_pref("javascript.options.ion.threshold", 4000);
user_pref("javascript.options.wasm_optimizingjit", false);
user_pref("javascript.options.discardSystemSource", true);

// Мягкое замедление фоновых таймеров (0% CPU при сохранённом лёгком TCP/WebSocket соединении)
user_pref("dom.min_background_timeout_value", 5000);
user_pref("dom.timeout.throttling_delay", 5000);
user_pref("dom.timeout.budget_throttling_max_delay", 15000);

// Отключение тяжёлых неиспользуемых подсистем (WASM-переводчик, Readability, трекинг истории, синтез речи)
user_pref("browser.translations.enable", false);
user_pref("reader.parse-on-load.enabled", false);
user_pref("browser.places.interactions.enabled", false);
user_pref("places.history.expiration.transient_current_max_pages", 15000);
user_pref("layout.css.visited_links_enabled", false);
user_pref("extensions.getAddons.cache.enabled", false);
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
user_pref("browser.sessionstore.interval", 60000);
// Отключаем жёсткую автовыгрузку Firefox, чтобы работала мягкая заморозка LittleChrome без перезагрузки и потери данных
user_pref("browser.tabs.unloadOnLowMemory", false);
user_pref("browser.tabs.min_inactive_duration_before_unload", 60000);
user_pref("accessibility.force_disabled", 1);
user_pref("network.http.speculative-parallel-limit", 6);
user_pref("network.prefetch-next", false);
user_pref("network.dns.disablePrefetch", false);
user_pref("browser.places.speculativeConnect.enabled", false);
user_pref("browser.urlbar.speculativeConnect.enabled", false);

// Отключение неиспользуемого parent-bloat (Normandy, Nimbus, Sidebar Revamp, Push, PiP, SafeBrowsing remote)
user_pref("sidebar.revamp", false);
user_pref("app.normandy.enabled", false);
user_pref("app.normandy.api_url", "");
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

// Настройки встроенного Memory Saver LittleChrome (автоусыпление неактивных вкладок через 2 мин)
user_pref("littlechrome.memorySaver.enabled", true);
user_pref("littlechrome.memorySaver.idleMinutes", 2);

// --- 11. Приватность Инкогнито, Поиск и DNS-over-HTTPS ---
// Полный запрет сохранения файлов куки в режиме инкогнито (2 = BEHAVIOR_REJECT)
user_pref("network.cookie.cookieBehavior.pbmode", 2);
user_pref("browser.privatebrowsing.forceMediaMemoryCache", true);
// Отдельный поиск в режиме инкогнито (только DuckDuckGo или Tor)
user_pref("browser.search.separatePrivateDefault", true);
user_pref("browser.search.separatePrivateDefault.enabled", true);
user_pref("browser.search.separatePrivateDefault.ui.enabled", true);
// Список провайдеров DNS-over-HTTPS для нативных настроек Firefox (Cloudflare, Google, OpenDNS — без NextDNS)
user_pref("doh-rollout.provider-list", "[{\"id\":\"cloudflare\",\"uri\":\"https://mozilla.cloudflare-dns.com/dns-query\",\"UIName\":\"Cloudflare (1.1.1.1)\",\"http3First\":true,\"autoDefault\":true,\"canonicalName\":\"\"},{\"id\":\"google\",\"uri\":\"https://dns.google/dns-query\",\"UIName\":\"Google (8.8.8.8)\",\"http3First\":true,\"autoDefault\":false,\"canonicalName\":\"\"},{\"id\":\"opendns\",\"uri\":\"https://doh.opendns.com/dns-query\",\"UIName\":\"OpenDNS (208.67.222.222)\",\"http3First\":false,\"autoDefault\":false,\"canonicalName\":\"\"}]");
user_pref("network.trr.default_provider_uri", "https://mozilla.cloudflare-dns.com/dns-query");
