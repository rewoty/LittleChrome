<#
.SYNOPSIS
  Локальная сборка чистых дистрибутивов LittleChrome для Windows x64:
  1. dist-windows\LittleChrome-windows-x64.zip (полностью автономный ZIP со встроенным подписанным движком Gecko + Tor, БЕЗ личных данных)
  2. dist-windows\LittleChrome-Setup-x64.exe (самораспаковывающийся установщик с регистрацией браузера по умолчанию и обновлением без потери данных)
#>
param(
    [string]$GeckoSourceDir = "",
    [string]$TorDir = "",
    [switch]$SkipCargoBuild
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

$rustBin = Get-ChildItem -Path (Join-Path $env:ProgramFiles "Rust stable GNU *\bin") -Directory -ErrorAction SilentlyContinue |
    Sort-Object { $_.Parent.Name } -Descending |
    Select-Object -First 1 -ExpandProperty FullName
if ($rustBin -and (Test-Path (Join-Path $rustBin "cargo.exe"))) {
    $env:PATH = "$rustBin;" + $env:PATH
} else {
    $whereCargo = where.exe cargo 2>$null | Select-Object -First 1
    if ($whereCargo) {
        $env:PATH = (Split-Path -Parent $whereCargo) + ";" + $env:PATH
    }
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "Не найден cargo. Установите Rust (например, в $env:ProgramFiles\Rust stable GNU *\bin) или добавьте его в PATH."
}
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $env:LOCALAPPDATA "geckochrome-target" }
$env:CARGO_TARGET_DIR = $targetDir

if (-not $SkipCargoBuild) {
    Write-Host "[1/5] Сборка всех бинарников Windows (release)..." -ForegroundColor Cyan
    cargo build --workspace --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}

$releaseDir = Join-Path $targetDir "release"
$launcherExe = Join-Path $releaseDir "littlechrome.exe"
$serverExe = Join-Path $releaseDir "vault-server.exe"
$setupStubExe = Join-Path $releaseDir "littlechrome-setup.exe"

foreach ($f in @($launcherExe, $serverExe, $setupStubExe)) {
    if (-not (Test-Path $f)) { throw "Не найден бинарник: $f" }
}

# Синхронизируем локальную папку bin\ репозитория, чтобы запуск из корня репо всегда использовал свежие бинарники
$repoBinDir = Join-Path $root "bin"
New-Item -ItemType Directory -Path $repoBinDir -Force | Out-Null
foreach ($syncItem in @(
    @{ Src = $launcherExe; Dst = (Join-Path $repoBinDir "littlechrome.exe") },
    @{ Src = $serverExe;   Dst = (Join-Path $repoBinDir "vault-server.exe") }
)) {
    try {
        Copy-Item $syncItem.Src $syncItem.Dst -Force -ErrorAction Stop
    } catch {
        Write-Warning "Не удалось обновить $($syncItem.Dst) (возможно, файл занят запущенным dev-экземпляром): $($_.Exception.Message)"
    }
}

# Находим оригинальный ПОДПИСАННЫЙ движок Gecko (для 100% работы Widevine DRM)
if (-not $GeckoSourceDir) {
    $candidates = @(
        (Join-Path $root "runtime"),
        "C:\Program Files\Mozilla Firefox",
        "C:\Program Files\Firefox Developer Edition",
        (Join-Path $root "dist-windows\LittleChrome\runtime")
    )
    # Предпочитаем полную сборку с updater.exe (чтобы работали инкрементальные обновления Gecko)
    foreach ($c in $candidates) {
        if ((Test-Path (Join-Path $c "firefox.exe")) -and (Test-Path (Join-Path $c "updater.exe"))) {
            $GeckoSourceDir = $c
            break
        }
    }
    if (-not $GeckoSourceDir) {
        foreach ($c in $candidates) {
            if (Test-Path (Join-Path $c "firefox.exe")) {
                $GeckoSourceDir = $c
                break
            }
        }
    }
}
if ($GeckoSourceDir -and -not [System.IO.Path]::IsPathRooted($GeckoSourceDir)) {
    $GeckoSourceDir = Join-Path $root $GeckoSourceDir
}
if ($TorDir -and -not [System.IO.Path]::IsPathRooted($TorDir)) {
    $TorDir = Join-Path $root $TorDir
}
if (-not $GeckoSourceDir -or -not (Test-Path (Join-Path $GeckoSourceDir "firefox.exe"))) {
    throw "Не найден движок Gecko (firefox.exe). Укажите -GeckoSourceDir."
}

$sig = Get-AuthenticodeSignature (Join-Path $GeckoSourceDir "firefox.exe")
if ($sig.Status -ne "Valid") {
    throw "firefox.exe не имеет валидной цифровой подписи Mozilla ($($sig.Status)) — Widevine DRM не будет работать!"
}
Write-Host "[2/5] Движок Gecko подтверждён (Authenticode: Valid): $GeckoSourceDir" -ForegroundColor Green

$distRoot = Join-Path $root "dist-windows"
$stage = Join-Path $distRoot "LittleChrome"
$preservedGeckoDir = ""
$effectiveGeckoSourceDir = $GeckoSourceDir
$fullDistRoot = ([System.IO.Path]::GetFullPath($distRoot)).TrimEnd('\', '/') + "\"
$fullGeckoSource = ([System.IO.Path]::GetFullPath($GeckoSourceDir)).TrimEnd('\', '/')
if ($fullGeckoSource -eq $fullDistRoot.TrimEnd('\') -or $fullGeckoSource.StartsWith($fullDistRoot, [System.StringComparison]::OrdinalIgnoreCase)) {
    $preservedGeckoDir = Join-Path $env:TEMP ("lc_gecko_preserve_" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Path $preservedGeckoDir -Force | Out-Null
    Write-Host "[2.5/5] Сохранение GeckoSourceDir во временный каталог перед очисткой dist-windows..." -ForegroundColor Cyan
    Get-ChildItem $GeckoSourceDir -Force | ForEach-Object {
        Copy-Item $_.FullName (Join-Path $preservedGeckoDir $_.Name) -Recurse -Force
    }
    $effectiveGeckoSourceDir = $preservedGeckoDir
}

try {
if (Test-Path $distRoot) { Remove-Item $distRoot -Recurse -Force }
New-Item -ItemType Directory -Path "$stage\bin", "$stage\assets", "$stage\runtime" -Force | Out-Null

# 1. Исполняемые файлы LittleChrome
Copy-Item $launcherExe "$stage\LittleChrome.exe" -Force
Copy-Item $serverExe "$stage\bin\vault-server.exe" -Force

# 2. Чистые ресурсы, профиль-шаблон и расширение (БЕЗ data/ и личных данных!)
Copy-Item "$root\assets\littlechrome.ico" "$stage\assets\littlechrome.ico" -Force
Copy-Item "$root\firefox-profile" "$stage\firefox-profile" -Recurse -Force
Copy-Item "$root\extension" "$stage\extension" -Recurse -Force
Copy-Item "$root\README.md" "$stage\README.md" -Force

# 3. Копируем оригинальный подписанный движок Gecko в runtime/ (сохраняем updater.exe, uninstall/helper.exe и др. для частичных .mar обновлений)
Write-Host "[3/5] Копирование подписанного движка Gecko в runtime\..." -ForegroundColor Cyan
$skipNames = @("install.log", "installation_telemetry.json", "default-browser-agent.exe")
Get-ChildItem $effectiveGeckoSourceDir -Force | Where-Object { $skipNames -notcontains $_.Name.ToLowerInvariant() } | ForEach-Object {
    Copy-Item $_.FullName (Join-Path "$stage\runtime" $_.Name) -Recurse -Force
}
} finally {
    if ($preservedGeckoDir -and (Test-Path $preservedGeckoDir)) {
        Remove-Item $preservedGeckoDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
# Гарантированно удаляем телеметрический default-browser-agent.exe и устаревший policies.json из staging
$dbaPath = Join-Path "$stage\runtime" "default-browser-agent.exe"
if (Test-Path $dbaPath) {
    Remove-Item $dbaPath -Force -ErrorAction SilentlyContinue
}
$staleDistDir = Join-Path "$stage\runtime" "distribution"
$stalePolicies = Join-Path $staleDistDir "policies.json"
if (Test-Path $stalePolicies) {
    Remove-Item $stalePolicies -Force -ErrorAction SilentlyContinue
}
if ((Test-Path $staleDistDir) -and -not (Get-ChildItem $staleDistDir -Force | Select-Object -First 1)) {
    Remove-Item $staleDistDir -Force -ErrorAction SilentlyContinue
}
$staleProfilePolicies = Join-Path "$stage\firefox-profile" "policies.json"
if (Test-Path $staleProfilePolicies) {
    Remove-Item $staleProfilePolicies -Force -ErrorAction SilentlyContinue
}
# Актуализируем встроенный AutoConfig (строго LF) прямо в staged runtime\
$acDir = "$stage\runtime\defaults\pref"
New-Item -ItemType Directory -Path $acDir -Force | Out-Null
[System.IO.File]::WriteAllText(
    (Join-Path $acDir "autoconfig.js"),
    "pref(`"general.config.filename`", `"littlechrome.cfg`");`npref(`"general.config.obscure_value`", 0);`n",
    (New-Object System.Text.UTF8Encoding($false))
)
$cfgLines = @(
    "// LittleChrome built-in default preferences (user choices in about:preferences persist)",
    "defaultPref(`"browser.launcherProcess.enabled`", false);",
    "defaultPref(`"dom.security.https_only_mode`", true);",
    "defaultPref(`"dom.security.https_only_mode.upgrade_local`", false);",
    "defaultPref(`"dom.security.https_only_mode_pbm`", false);",
    "defaultPref(`"dom.security.https_only_mode_ever_enabled`", true);",
    "defaultPref(`"dom.security.https_only_mode_ever_enabled_pbm`", false);",
    "defaultPref(`"signon.rememberSignons`", false);",
    "defaultPref(`"signon.autofillForms`", false);",
    "defaultPref(`"signon.generation.enabled`", false);",
    "defaultPref(`"signon.management.page.breach-alerts.enabled`", false);",
    "defaultPref(`"datareporting.healthreport.uploadEnabled`", false);",
    "defaultPref(`"datareporting.usage.uploadEnabled`", false);",
    "defaultPref(`"datareporting.policy.dataSubmissionEnabled`", false);",
    "defaultPref(`"datareporting.policy.dataSubmissionPolicyBypassNotification`", true);",
    "lockPref(`"telemetry.fog.init_on_shutdown`", false);",
    "defaultPref(`"toolkit.telemetry.enabled`", false);",
    "defaultPref(`"toolkit.telemetry.unified`", false);",
    "defaultPref(`"toolkit.telemetry.shutdownPingSender.enabled`", false);",
    "defaultPref(`"app.normandy.enabled`", false);",
    "defaultPref(`"app.shield.optoutstudies.enabled`", false);",
    "defaultPref(`"nimbus.rollouts.enabled`", false);",
    "lockPref(`"app.update.auto`", false);",
    "lockPref(`"app.update.url`", `"`");",
    "defaultPref(`"app.update.url.manual`", `"`");",
    "defaultPref(`"app.update.url.details`", `"`");",
    "defaultPref(`"app.update.background.enabled`", false);",
    "defaultPref(`"app.update.background.scheduling.enabled`", false);",
    "defaultPref(`"app.update.background.messaging.targeting.snapshot.intervalSec`", 2147483);",
    "defaultPref(`"browser.newtabpage.ping.enabled`", false);",
    "defaultPref(`"browser.newtabpage.activity-stream.newtabWallpapers.enabled`", false);",
    "defaultPref(`"browser.newtabpage.activity-stream.newtabWallpapers.customWallpaper.enabled`", false);"
) -join "`n"
[System.IO.File]::WriteAllText(
    "$stage\runtime\littlechrome.cfg",
    ($cfgLines + "`n"),
    (New-Object System.Text.UTF8Encoding($false))
)
# Удаляем локальные install/uninstall-логи внутри runtime\uninstall (сохраняя helper.exe для частичных MAR-обновлений)
Get-ChildItem "$stage\runtime\uninstall" -Filter "*.log" -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue

# 4. Копируем tor.exe (если есть) в runtime\tor\
if (-not $TorDir -and (Test-Path "$root\runtime\tor\tor.exe")) {
    $TorDir = "$root\runtime\tor"
}
if ($TorDir -and (Test-Path (Join-Path $TorDir "tor.exe"))) {
    New-Item -ItemType Directory -Path "$stage\runtime\tor" -Force | Out-Null
    Copy-Item "$TorDir\*" "$stage\runtime\tor\" -Recurse -Force
    Write-Host "Включён встроенный Tor: $TorDir" -ForegroundColor Green
}

# 5. Строгий аудит приватности: НИ ОДНОГО личного файла!
$forbidden = Get-ChildItem $stage -Recurse -Force | Where-Object {
    $_.Name -match '\.(db|db-shm|db-wal|sqlite|log|p12|pfx|keystore|jks|pem|lnk|old)$' -or
    $_.FullName -match '\\data(\\|$)|vault_session|theme\.json|logins\.|cookies\.|places\.sqlite'
}
if ($forbidden) {
    $forbidden | Select-Object FullName | Format-Table
    throw "Аудит приватности провален: обнаружены личные файлы!"
}
$stageSig = Get-AuthenticodeSignature "$stage\runtime\firefox.exe"
if ($stageSig.Status -ne "Valid") {
    throw "Цифровая подпись runtime\firefox.exe нарушена после копирования!"
}

# 6. Упаковка портативного ZIP (через tar.exe -a -cf для высокой скорости на 100+ МБ)
Write-Host "[4/5] Сборка LittleChrome-windows-x64.zip..." -ForegroundColor Cyan
$zipPath = Join-Path $distRoot "LittleChrome-windows-x64.zip"
Push-Location $distRoot
tar.exe -a -cf $zipPath "LittleChrome"
$tarCode = $LASTEXITCODE
Pop-Location
if ($tarCode -ne 0 -or -not (Test-Path $zipPath)) {
    Compress-Archive -Path $stage -DestinationPath $zipPath -CompressionLevel Optimal
}

# 7. Сборка самораспаковывающегося установщика LittleChrome-Setup-x64.exe (stub + ZIP + 16B footer)
Write-Host "[5/5] Сборка LittleChrome-Setup-x64.exe..." -ForegroundColor Cyan
$setupOut = Join-Path $distRoot "LittleChrome-Setup-x64.exe"
$stubBytes = [System.IO.File]::ReadAllBytes($setupStubExe)
$offset = [uint64]$stubBytes.Length
$magic = [System.Text.Encoding]::ASCII.GetBytes("LCSETUP1")
$offsetBytes = [System.BitConverter]::GetBytes($offset)

$outStream = [System.IO.File]::Create($setupOut)
try {
    $outStream.Write($stubBytes, 0, $stubBytes.Length)
    $zipStream = [System.IO.File]::OpenRead($zipPath)
    try {
        $zipStream.CopyTo($outStream)
    } finally {
        $zipStream.Dispose()
    }
    $outStream.Write($magic, 0, $magic.Length)
    $outStream.Write($offsetBytes, 0, $offsetBytes.Length)
} finally {
    $outStream.Dispose()
}

$zipSizeMb = [math]::Round((Get-Item $zipPath).Length / 1MB, 1)
$setupSizeMb = [math]::Round((Get-Item $setupOut).Length / 1MB, 1)
$zipSha = (Get-FileHash $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$setupSha = (Get-FileHash $setupOut -Algorithm SHA256).Hash.ToLowerInvariant()
Write-Host "ГОТОВО!" -ForegroundColor Green
Write-Host "  Portable ZIP : $zipPath ($zipSizeMb МБ) | SHA-256: $zipSha"
Write-Host "  Installer EXE: $setupOut ($setupSizeMb МБ) | SHA-256: $setupSha"
