# ============================================================================
# LittleChrome — Скрипт проверки зависимостей, сборки и создания ярлыка Windows
# Использование: powershell -ExecutionPolicy Bypass -File .\setup.ps1
# ============================================================================

$ErrorActionPreference = "Stop"

$env:Path = [System.Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [System.Environment]::GetEnvironmentVariable('Path','User')

Write-Host "=== LittleChrome Setup ===" -ForegroundColor Cyan

# 1. Проверка Rust / Cargo
$cargo = Get-Command cargo -ErrorAction SilentlyContinue
if (-not $cargo) {
    Write-Host "[!] Rust (cargo) не найден." -ForegroundColor Yellow
    Write-Host "    Установите MinGW + Rust GNU:" -ForegroundColor Yellow
    Write-Host "    winget install --id BrechtSanders.WinLibs.POSIX.MSVCRT -e" -ForegroundColor White
    Write-Host "    winget install --id Rustlang.Rust.GNU -e" -ForegroundColor White
    exit 1
} else {
    Write-Host "[OK] Rust найден: $(cargo --version)" -ForegroundColor Green
}

# 2. Проверка встроенного или системного движка браузера
$ffCandidates = @(
    ".\runtime\firefox.exe",
    "$env:ProgramFiles\Mozilla Firefox\firefox.exe",
    "${env:ProgramFiles(x86)}\Mozilla Firefox\firefox.exe",
    "$env:LOCALAPPDATA\Mozilla Firefox\firefox.exe",
    "$env:ProgramFiles\Firefox Developer Edition\firefox.exe",
    "$env:ProgramFiles\Firefox Nightly\firefox.exe"
)
$ffFound = $ffCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1

if (-not $ffFound) {
    Write-Host "[!] Движок браузера не найден в .\runtime\ или системе." -ForegroundColor Yellow
    Write-Host "    Используйте готовую сборку LittleChrome-Setup-x64.exe или распакуйте движок в .\runtime\." -ForegroundColor Yellow
} else {
    Write-Host "[OK] Движок браузера найден: $ffFound" -ForegroundColor Green
}

# 3. Сборка Rust workspace в ASCII target-dir (совместимость с MinGW ld.exe и windres)
$targetDir = Join-Path $env:LOCALAPPDATA "geckochrome-target"
$env:CARGO_TARGET_DIR = $targetDir

Write-Host ""
Write-Host "Сборка vault-server и littlechrome (release, без окна терминала)..." -ForegroundColor Cyan
cargo build --release

# 4. Копирование готовых бинарников в .\bin\
New-Item -ItemType Directory -Force -Path ".\bin" | Out-Null
Copy-Item (Join-Path $targetDir "release\littlechrome.exe") ".\bin\littlechrome.exe" -Force
Copy-Item (Join-Path $targetDir "release\vault-server.exe") ".\bin\vault-server.exe" -Force
if (Test-Path ".\bin\geckochrome.exe") {
    Remove-Item ".\bin\geckochrome.exe" -Force
}

# 5. Создание независимого ярлыка LittleChrome.lnk в корне проекта
$root = (Get-Location).Path
$wsh = New-Object -ComObject WScript.Shell
$lnk = $wsh.CreateShortcut((Join-Path $root "LittleChrome.lnk"))
$lnk.TargetPath = Join-Path $root "bin\littlechrome.exe"
$lnk.WorkingDirectory = $root
$lnk.Description = "LittleChrome — быстрый и лёгкий браузер с экономией памяти и встроенным E2E-менеджером паролей"
$icoPath = Join-Path $root "assets\littlechrome.ico"
if (Test-Path $icoPath) {
    $lnk.IconLocation = "$icoPath,0"
}
$lnk.Save()

Write-Host ""
Write-Host "=== Готово! ===" -ForegroundColor Green
Write-Host "Запустить без терминала:  двойной клик по LittleChrome.lnk или bin\littlechrome.exe" -ForegroundColor White
Write-Host "Веб-менеджер паролей:     http://127.0.0.1:8765" -ForegroundColor White
