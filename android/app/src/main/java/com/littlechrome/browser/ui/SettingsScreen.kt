package com.littlechrome.browser.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.littlechrome.browser.BuildConfig
import com.littlechrome.browser.engine.BrowserSettingsState
import com.littlechrome.browser.engine.LittleChromeNative
import com.littlechrome.browser.engine.MemorySnapshot
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive

@Composable
fun SettingsScreen(
    settings: BrowserSettingsState,
    memory: MemorySnapshot,
    isCleaningMemory: Boolean,
    lastCleanSummary: String?,
    autoCleanNextAtMs: Long,
    onUpdateSettings: ((BrowserSettingsState) -> BrowserSettingsState) -> Unit,
    onCleanMemoryNow: () -> Unit,
    onClearAllData: (wipeLocalVault: Boolean) -> Unit,
    onBack: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    var showClearDialog by remember { mutableStateOf(false) }
    var wipeVaultChecked by remember { mutableStateOf(false) }
    var nowMs by remember { mutableLongStateOf(System.currentTimeMillis()) }

    LaunchedEffect(settings.autoCleanEnabled, autoCleanNextAtMs) {
        if (!settings.autoCleanEnabled) return@LaunchedEffect
        while (isActive) {
            nowMs = System.currentTimeMillis()
            delay(1_000L)
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.background)
            .statusBarsPadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onBack) {
                Icon(
                    Icons.AutoMirrored.Rounded.ArrowBack,
                    contentDescription = "Назад",
                    tint = colors.onBackground,
                )
            }
            Text(
                text = "Настройки LittleChrome",
                color = colors.onBackground,
                fontSize = 19.sp,
                fontWeight = FontWeight.SemiBold,
            )
        }

        Column(
            modifier = Modifier
                .weight(1f)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            // 1. Memory Saver & Auto-Clean (with Broom icon + sec/min/hr intervals & live countdown)
            SettingsCard(
                title = "Очистка памяти (Rust + Gecko Memory Saver)",
                icon = LittleChromeIcons.Broom,
            ) {
                Text(
                    text = "Текущий расход: ${memory.displayMb} МБ (PSS ${memory.totalPssMb} МБ)",
                    color = colors.onSurface,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Medium,
                )
                Text(
                    text = "Процессов: ${memory.processCount}" +
                        (if (!lastCleanSummary.isNullOrBlank()) " · $lastCleanSummary" else ""),
                    color = colors.onSurfaceVariant,
                    fontSize = 12.sp,
                )

                Spacer(Modifier.height(10.dp))

                Button(
                    onClick = onCleanMemoryNow,
                    enabled = !isCleaningMemory,
                    shape = RoundedCornerShape(20.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    if (isCleaningMemory) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(16.dp),
                            strokeWidth = 2.dp,
                            color = colors.onPrimary,
                        )
                        Spacer(Modifier.width(8.dp))
                        Text("Очистка памяти…")
                    } else {
                        Icon(LittleChromeIcons.Broom, contentDescription = null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(8.dp))
                        Text("Очистить память сейчас")
                    }
                }

                Spacer(Modifier.height(12.dp))

                SettingSwitchRow(
                    title = "Автоматическая очистка памяти",
                    subtitle = "Усыпляет фоновые вкладки, сбрасывает кэш Gecko и сжимает Rust/native heap",
                    checked = settings.autoCleanEnabled,
                    onCheckedChange = { enabled ->
                        onUpdateSettings { it.copy(autoCleanEnabled = enabled) }
                    },
                )

                if (settings.autoCleanEnabled) {
                    Spacer(Modifier.height(8.dp))
                    val remainSec = if (autoCleanNextAtMs > nowMs) {
                        ((autoCleanNextAtMs - nowMs + 999L) / 1000L).toInt().coerceAtLeast(1)
                    } else {
                        settings.autoCleanIntervalSeconds
                    }
                    Text(
                        text = "Интервал (сек / мин / ч) · Следующая через ${BrowserSettingsState.formatIntervalRu(remainSec)}:",
                        color = colors.onSurfaceVariant,
                        fontSize = 12.sp,
                    )
                    Spacer(Modifier.height(6.dp))
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        for (sec in BrowserSettingsState.AUTO_CLEAN_INTERVALS_SEC) {
                            FilterChip(
                                selected = settings.autoCleanIntervalSeconds == sec,
                                onClick = {
                                    onUpdateSettings { it.copy(autoCleanIntervalSeconds = sec) }
                                },
                                label = { Text(BrowserSettingsState.formatIntervalRu(sec)) },
                            )
                        }
                    }
                }

                Spacer(Modifier.height(8.dp))
                SettingSwitchRow(
                    title = "Мягкая заморозка фоновых вкладок",
                    subtitle = "Экономит ОЗУ без перезагрузки и потери введённых данных",
                    checked = settings.autoHibernateBackgroundTabs,
                    onCheckedChange = { enabled ->
                        onUpdateSettings { it.copy(autoHibernateBackgroundTabs = enabled) }
                    },
                )

                Spacer(Modifier.height(10.dp))
                Text(
                    text = "⚡ Всегда активные сайты (не засыпают по таймеру):",
                    color = colors.onSurfaceVariant,
                    fontSize = 12.sp,
                )
                Spacer(Modifier.height(6.dp))
                var newAlwaysHost by remember { mutableStateOf("") }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    OutlinedTextField(
                        value = newAlwaysHost,
                        onValueChange = { newAlwaysHost = it },
                        placeholder = { Text("open.spotify.com", fontSize = 13.sp) },
                        singleLine = true,
                        modifier = Modifier.weight(1f),
                    )
                    Button(
                        onClick = {
                            val clean = newAlwaysHost.trim().lowercase()
                                .removePrefix("https://").removePrefix("http://")
                                .substringBefore("/").substringBefore(":")
                                .removePrefix("www.")
                            if (clean.isNotEmpty()) {
                                onUpdateSettings { it.copy(alwaysActiveHosts = it.alwaysActiveHosts + clean) }
                                newAlwaysHost = ""
                            }
                        },
                        shape = RoundedCornerShape(14.dp),
                    ) {
                        Text("+")
                    }
                }
                if (settings.alwaysActiveHosts.isNotEmpty()) {
                    Spacer(Modifier.height(6.dp))
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        for (host in settings.alwaysActiveHosts.sorted()) {
                            FilterChip(
                                selected = true,
                                onClick = {
                                    onUpdateSettings { it.copy(alwaysActiveHosts = it.alwaysActiveHosts - host) }
                                },
                                label = { Text("⚡ $host  ×") },
                            )
                        }
                    }
                }
            }

            // 2. DNS-over-HTTPS (Cloudflare / Google / OpenDNS / System)
            SettingsCard(title = "DNS-сервер (DNS-over-HTTPS)") {
                val activeDns = BrowserSettingsState.resolveDns(settings.dnsProvider)
                Text(
                    text = "Активный сервер: ${activeDns.label} (${activeDns.subtitle})",
                    color = colors.onSurfaceVariant,
                    fontSize = 12.sp,
                )
                Spacer(Modifier.height(8.dp))
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    for (preset in BrowserSettingsState.DNS_PRESETS) {
                        FilterChip(
                            selected = settings.dnsProvider.equals(preset.id, ignoreCase = true),
                            onClick = { onUpdateSettings { it.copy(dnsProvider = preset.id) } },
                            label = { Text(preset.label) },
                        )
                    }
                }
            }

            // 3. Search Engines (Normal: Google / DuckDuckGo / Tor; Incognito: ONLY DuckDuckGo / Tor)
            SettingsCard(title = "Поисковые системы") {
                Text("Обычный режим", color = colors.onSurfaceVariant, fontSize = 12.sp)
                Spacer(Modifier.height(6.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    val normalEngines = listOf(
                        BrowserSettingsState.SEARCH_GOOGLE to "Google",
                        BrowserSettingsState.SEARCH_DUCKDUCKGO to "DuckDuckGo",
                        BrowserSettingsState.SEARCH_TOR to "Tor",
                    )
                    for ((value, label) in normalEngines) {
                        FilterChip(
                            selected = settings.searchEngine == value,
                            onClick = { onUpdateSettings { it.copy(searchEngine = value) } },
                            label = { Text(label) },
                        )
                    }
                }

                Spacer(Modifier.height(12.dp))
                Text("Режим инкогнито (только DuckDuckGo или Tor)", color = colors.onSurfaceVariant, fontSize = 12.sp)
                Spacer(Modifier.height(6.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    val privateEngines = listOf(
                        BrowserSettingsState.SEARCH_DUCKDUCKGO to "DuckDuckGo",
                        BrowserSettingsState.SEARCH_TOR to "Tor",
                    )
                    for ((value, label) in privateEngines) {
                        FilterChip(
                            selected = settings.privateSearchEngine == value,
                            onClick = { onUpdateSettings { it.copy(privateSearchEngine = value) } },
                            label = { Text(label) },
                        )
                    }
                }
            }

            // 4. Fast Automatic Page Translation
            SettingsCard(title = "Автоматический перевод страниц") {
                SettingSwitchRow(
                    title = "Автоматически переводить иностранные сайты",
                    subtitle = "Мгновенный пакетный перевод видимой области на скорости Google Translate (без 80 МБ WASM-моделей)",
                    checked = settings.autoTranslateEnabled,
                    onCheckedChange = { enabled ->
                        onUpdateSettings { it.copy(autoTranslateEnabled = enabled) }
                    },
                )
                Spacer(Modifier.height(8.dp))
                Text("Целевой язык перевода:", color = colors.onSurfaceVariant, fontSize = 12.sp)
                Spacer(Modifier.height(6.dp))
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    for ((code, label) in BrowserSettingsState.TRANSLATE_LANGS) {
                        FilterChip(
                            selected = settings.translateTargetLang == code,
                            onClick = { onUpdateSettings { it.copy(translateTargetLang = code) } },
                            label = { Text(label) },
                        )
                    }
                }
            }

            // 5. Appearance (Whole Browser Theme + URL Bar Color)
            SettingsCard(title = "Тема всего браузера и адресная строка") {
                Text("Тема оформления всего браузера", color = colors.onSurfaceVariant, fontSize = 12.sp)
                Spacer(Modifier.height(6.dp))
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    val modes = listOf(
                        BrowserSettingsState.THEME_DARK to "Тёмная",
                        BrowserSettingsState.THEME_LIGHT to "Светлая",
                        BrowserSettingsState.THEME_AMOLED to "AMOLED",
                        BrowserSettingsState.THEME_MIDNIGHT to "Полночь",
                        BrowserSettingsState.THEME_EMERALD to "Изумруд",
                        BrowserSettingsState.THEME_SYSTEM to "Системная",
                    )
                    for ((value, label) in modes) {
                        FilterChip(
                            selected = settings.themeMode == value,
                            onClick = { onUpdateSettings { it.copy(themeMode = value) } },
                            label = { Text(label) },
                        )
                    }
                }

                Spacer(Modifier.height(12.dp))
                Text("Цвет адресной строки", color = colors.onSurfaceVariant, fontSize = 12.sp)
                Spacer(Modifier.height(8.dp))
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    for (preset in BrowserSettingsState.URL_BAR_PRESETS) {
                        val swatchColor = parseHexColor(preset.hex, colors.surfaceVariant)
                        val selected = settings.urlBarColorHex.equals(preset.hex, ignoreCase = true)
                        Column(
                            horizontalAlignment = Alignment.CenterHorizontally,
                            modifier = Modifier.clickable {
                                onUpdateSettings { it.copy(urlBarColorHex = preset.hex) }
                            },
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(38.dp)
                                    .clip(CircleShape)
                                    .background(swatchColor)
                                    .border(
                                        width = if (selected) 2.5.dp else 1.dp,
                                        color = if (selected) colors.primary else colors.outline,
                                        shape = CircleShape,
                                    ),
                                contentAlignment = Alignment.Center,
                            ) {
                                if (selected) {
                                    Icon(
                                        Icons.Rounded.Check,
                                        contentDescription = null,
                                        tint = Color.White,
                                        modifier = Modifier.size(18.dp),
                                    )
                                }
                            }
                            Spacer(Modifier.height(4.dp))
                            Text(preset.label, fontSize = 11.sp, color = colors.onSurfaceVariant)
                        }
                    }
                }
            }

            // 6. Privacy, Incognito Hardening & Delete All Data
            SettingsCard(title = "Приватность и удаление данных") {
                SettingSwitchRow(
                    title = "Блокировщик рекламы и трекеров (Rust)",
                    subtitle = "Strict Enhanced Tracking Protection + нативный Rust-фильтр (DRM сохраняется)",
                    checked = settings.trackerBlockerEnabled,
                    onCheckedChange = { enabled ->
                        onUpdateSettings { it.copy(trackerBlockerEnabled = enabled) }
                    },
                )

                Spacer(Modifier.height(8.dp))
                Text(
                    text = "Режим инкогнито усилен: сохранение файлов куки полностью отключено, все разрешения вкладок автоматически блокируются.",
                    color = colors.onSurfaceVariant,
                    fontSize = 12.sp,
                )

                Spacer(Modifier.height(12.dp))
                Button(
                    onClick = { showClearDialog = true },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = Color(0xFFB3261E),
                        contentColor = Color.White,
                    ),
                    shape = RoundedCornerShape(20.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Icon(LittleChromeIcons.DeleteForever, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text("Удалить все данные браузера")
                }
            }

            // 7. About
            SettingsCard(title = "О браузере") {
                Text(
                    text = "LittleChrome Android ${BuildConfig.VERSION_NAME}",
                    color = colors.onSurface,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Medium,
                )
                Spacer(Modifier.height(2.dp))
                Text(
                    text = "Движок: Mozilla GeckoView 162 + ${LittleChromeNative.engineVersion()}\nБез ИИ-функций и телеметрии.",
                    color = colors.onSurfaceVariant,
                    fontSize = 12.sp,
                )
            }

            Spacer(Modifier.height(16.dp))
        }
    }

    if (showClearDialog) {
        AlertDialog(
            onDismissRequest = { showClearDialog = false },
            title = { Text("Удалить все данные браузера?") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("Будут закрыты все вкладки и полностью удалены история, куки, кэш, хранилища сайтов, разрешения и активные сессии.")
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { wipeVaultChecked = !wipeVaultChecked },
                    ) {
                        Checkbox(checked = wipeVaultChecked, onCheckedChange = { wipeVaultChecked = it })
                        Spacer(Modifier.width(6.dp))
                        Text("Также удалить локальный менеджер паролей", fontSize = 13.sp)
                    }
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        showClearDialog = false
                        val wipeVault = wipeVaultChecked
                        wipeVaultChecked = false
                        onClearAllData(wipeVault)
                    },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = Color(0xFFB3261E),
                        contentColor = Color.White,
                    ),
                ) { Text("Удалить всё") }
            },
            dismissButton = {
                TextButton(onClick = { showClearDialog = false }) { Text("Отмена") }
            },
        )
    }
}

@Composable
private fun SettingsCard(
    title: String,
    icon: ImageVector? = null,
    content: @Composable () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    Surface(
        shape = RoundedCornerShape(16.dp),
        color = colors.surface,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (icon != null) {
                    Icon(
                        imageVector = icon,
                        contentDescription = null,
                        tint = colors.primary,
                        modifier = Modifier.size(18.dp),
                    )
                    Spacer(Modifier.width(6.dp))
                }
                Text(
                    text = title,
                    color = colors.primary,
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                )
            }
            Spacer(Modifier.height(10.dp))
            content()
        }
    }
}

@Composable
private fun SettingSwitchRow(
    title: String,
    subtitle: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f).padding(end = 12.dp)) {
            Text(title, color = colors.onSurface, fontSize = 14.sp, fontWeight = FontWeight.Medium)
            Text(subtitle, color = colors.onSurfaceVariant, fontSize = 12.sp)
        }
        Switch(checked = checked, onCheckedChange = onCheckedChange)
    }
}
