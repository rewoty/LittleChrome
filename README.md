# LittleChrome

Сверхлёгкий браузер на движке **Mozilla Gecko** + кроссплатформенное нативное **Rust-ядро (`littlechrome-engine` + `android-core`)** с интерфейсом в стиле **Google Chrome**, без ИИ-функций, без Яндекса, без аккаунта Mozilla и телеметрии, со встроенным **Zero-Knowledge E2E-менеджером паролей** и глубокой оптимизацией ОЗУ.

Доступен для **Windows (Rust + Gecko)** и **Android (Kotlin + Jetpack Compose + GeckoView 162 + Rust JNI `liblittlechrome_core.so`)**.

---

## Новое в v1.1.0 (Windows + Android)

- **DNS-over-HTTPS (DoH)**: выбор **Cloudflare (1.1.1.1)**, **Google (8.8.8.8)**, **OpenDNS (208.67.222.222)** или системного DNS без перезапуска.
- **Поиск без Яндекса + Tor**: Яндекс полностью удалён; добавлен поиск **Tor (Ahmia)**. В режиме **Инкогнито** разрешён выбор только между **DuckDuckGo** и **Tor**.
- **Усиленный режим Инкогнито**: полностью запрещено сохранение файлов куки (`cookieBehavior.pbmode = 2` / `ACCEPT_NONE`) и автоматически блокируются **все** разрешения вкладок.
- **Автоматический перевод страниц на скорости Google Translate**: пакетный перевод видимой области экрана первым приоритетом (`~150–300 мс`) с LRU-кэшем и мгновенным возвратом «Оригинал» — без тяжёлых 80 МБ WASM-моделей.
- **Темы всего браузера**: Тёмная (Chrome), Светлая, AMOLED Чёрная, Полночь, Изумрудная, Системная + кастомизация цвета адресной строки.
- **Кнопка «Удалить все данные браузера»**: полная очистка истории, куки, кэша, хранилищ сайтов, разрешений и открытых вкладок.
- **Кроссплатформенное Rust-ядро (`engine/` + `android-core/`)**:
  - Compile-time O(1) FNV-1a хеш-таблица блокировщика трекеров/рекламы (`~80 нс/URL`, zero-alloc).
  - Zero-alloc парсер `/proc/smaps_rollup`, нативный `AndroidMemoryGovernor` и сброс кучи `mallopt(M_PURGE)` на Android (`liblittlechrome_core.so`, arm64-v8a).
  - На Android удалён тяжёлый `material-icons-extended` (заменён на 12 встроенных векторов `LittleChromeIcons`) и включено R8-сжатие.

---

## Замеры производительности Windows Desktop (максимизированное окно `1536×816`, после 3 кругов оптимизации)

- **`about:home`**: **`45.81 МБ`** steady-state (было `71.59 МБ`, **−36%**) · `139.2 FPS` (`0` пропусков) · чистый выход **`712 мс`**.
- **`open.spotify.com`**: **`79.36 МБ`** steady-state (было `108.61 МБ`, **−27%**) → **`81.72–86.63 МБ`** sustained (было `92.31 МБ`) · `137.5 FPS` (`0` пропусков) · чистый выход **`865 мс`**.
- **Rust-процессы**: `littlechrome.exe` = **`516.5 КБ`** (`0.12–0.16 МБ` ОЗУ), `vault-server.exe` = **`2.03 МБ`** (`0.23–0.51 МБ` ОЗУ).

---

## Сборка и релизы

- **Windows Desktop**: `powershell -ExecutionPolicy Bypass -File .\setup.ps1`, запуск через `LittleChrome.lnk` или `bin\littlechrome.exe`.
- **Android APK**: скачивайте готовый `LittleChrome-android-arm64.apk` (с встроенным Rust `liblittlechrome_core.so`) в разделе **Releases** репозитория GitHub.
