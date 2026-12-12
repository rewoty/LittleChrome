# LittleChrome

Сверхлёгкий браузер на движке **Mozilla Gecko** с интерфейсом в стиле **Google Chrome**, без ИИ-функций, без аккаунта Mozilla и телеметрии, со встроенным **Zero-Knowledge E2E-менеджером паролей** и агрессивной оптимизацией ОЗУ.

Доступен для **Windows (Rust + Gecko)** и **Android (Kotlin + Jetpack Compose + GeckoView)**.

---

## 1. Windows Desktop (`engine/`, `launcher/`, `vault-server/`, `firefox-profile/`, `extension/`)

- **Нативный Rust-движок экономии ОЗУ (`engine/` — `littlechrome-engine`)**:
  - Адаптивный 3-уровневый губернатор памяти (`ProcessMemoryPriority`, `EcoQoS` для фоновых процессов, защита от thrashing, отложенный GC-catchup).
  - Точный расчёт `PrivateWorkingSetSize` через Win32 `PROCESS_MEMORY_COUNTERS_EX2` (совпадает с Диспетчером задач).
  - Проверенный результат на максимизированном окне (`1536×816`): **~92 МБ** на `open.spotify.com` и **~44 МБ** на домашней странице при **145 FPS**.
- **Настраиваемая автоочистка памяти (`about:preferences#memory`)**:
  - Включение/выключение и выбор интервала (1–180 мин), кнопка очистки с индикатором загрузки на панели инструментов, автоусыпление неактивных вкладок, отображение ОЗУ вкладки при наведении.
- **Chrome-интерфейс и 165 Гц перетаскивание вкладок**:
  - Чистая домашняя страница (логотип **LittleChrome** + строка поиска, без виджетов).
  - Кастомизация цвета адресной строки, иконка Minimalism, вход в Google Аккаунт.
- **Zero-Knowledge E2E-менеджер паролей (`vault-server/` + `extension/`)**:
  - `PBKDF2-SHA256` (310 000 итераций) + `HKDF-SHA256` + `AES-256-GCM` на клиенте, `Argon2id` на сервере (`SQLite`).
  - Автозаполнение на сайтах, генератор паролей, импорт/экспорт CSV.
- **Независимый GUI-лаунчер (`launcher/`)**:
  - Запуск без окна терминала (`windows_subsystem = "windows"`), единый `AppUserModelID = LittleChrome.Browser`.

### Сборка и запуск на Windows

```powershell
powershell -ExecutionPolicy Bypass -File .\setup.ps1
```

После сборки запускайте `LittleChrome.lnk` или `bin\littlechrome.exe`.

---

## 2. Android (`android/`)

Полноценный Android-браузер на **Mozilla GeckoView 162** (`geckoview-omni-arm64-v8a` — тот же Gecko + WebRender + Widevine DRM для Spotify/видео):

- **Интерфейс в стиле Google Chrome (Material 3)**:
  - Чистая домашняя страница (логотип Minimalism + строка поиска, без виджетов).
  - Тёмная/светлая/системная тема и **кастомизация цвета адресной строки**.
  - Переключатель **«Версия для ПК»**, вкладки инкогнито, быстрый вход в Аккаунт Google.
- **Gecko Memory Saver для Android**:
  - Живой индикатор ОЗУ `🍃 XX` на панели с анимацией очистки при нажатии.
  - Автоусыпление фоновых вкладок с сохранением состояния (`GeckoSession.SessionState`).
  - Настраиваемая **автоматическая очистка памяти** (вкл/выкл и интервал `1–180 мин`), очистка кэшей Gecko и сигнал `TRIM_MEMORY_RUNNING_CRITICAL`.
  - Низкопотребляющий конфиг Gecko (`littlechrome-gecko.yaml` через `configFilePath`): ограничены `bfcache`, кэши изображений и JS-heap, отключены ИИ и телеметрия.
- **Блокировщик трекеров и рекламы**:
  - `ContentBlocking` Strict Enhanced Tracking Protection + встроенный фильтр трекеров/рекламы/Spotify-Canvas без поломки DRM.
- **Встроенный E2E-менеджер паролей (совместим с ПК-версией)**:
  - Идентичная криптография (`PBKDF2-SHA256` + `HKDF-SHA256` + `AES-256-GCM`).
  - Работает полностью **офлайн** на телефоне или синхронизируется по Wi-Fi с ПК-сервером `vault-server` (`http://<IP-ПК>:8765`).
  - Нативная интеграция с `GeckoRuntime.setAutocompleteStorageDelegate` (автозаполнение и предложение сохранить пароль на сайтах).

### Получение готового APK

Сборка `.apk` выполняется автоматически в **GitHub Actions** (workflow `Build Android APK (LittleChrome GeckoView)`):

1. Откройте вкладку **Actions** в репозитории GitHub.
2. Выберите последний успешный запуск **Build Android APK (LittleChrome GeckoView)**.
3. Скачайте артефакт **`LittleChrome-Android-APK`** (`LittleChrome-android-arm64.apk`) и установите на Android-устройство.

Локальная сборка (при наличии JDK 17 и Android SDK 37):

```bash
cd android
gradle testArm64DebugUnitTest assembleArm64Release
```
