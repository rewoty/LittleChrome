package com.littlechrome.browser.ui

import android.app.role.RoleManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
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
import androidx.compose.foundation.text.KeyboardOptions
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
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.littlechrome.browser.BuildConfig
import com.littlechrome.browser.engine.AppIconManager
import com.littlechrome.browser.engine.BrowserSettingsState
import com.littlechrome.browser.engine.MemorySnapshot
import com.littlechrome.browser.engine.TorEngine
import com.littlechrome.browser.engine.TorPhase
import com.littlechrome.browser.engine.TorStatus
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive

@Composable
fun SettingsScreen(
    settings: BrowserSettingsState,
    memory: MemorySnapshot,
    torStatus: TorStatus,
    isCleaningMemory: Boolean,
    lastCleanSummary: String?,
    autoCleanNextAtMs: Long,
    onUpdateSettings: ((BrowserSettingsState) -> BrowserSettingsState) -> Unit,
    onConnectTor: () -> Unit,
    onDisconnectTor: () -> Unit,
    onCleanMemoryNow: () -> Unit,
    onClearAllData: (wipeLocalVault: Boolean) -> Unit,
    onOpenVault: () -> Unit = {},
    onSelectAppIconPreset: (String) -> Unit = {},
    onPickCustomIcon: () -> Unit = {},
    onPinCustomIconShortcut: () -> Unit = {},
    onResetAppIcon: () -> Unit = {},
    onBack: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    var showClearDialog by remember { mutableStateOf(false) }
    var wipeVaultChecked by remember { mutableStateOf(false) }
    var nowMs by remember { mutableLongStateOf(System.currentTimeMillis()) }
    var defaultBrowserRefreshTick by remember { mutableIntStateOf(0) }
    val isDefaultBrowser = remember(defaultBrowserRefreshTick) {
        DefaultBrowserHelper.isDefaultBrowser(context)
    }
    val defaultBrowserLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.StartActivityForResult(),
    ) {
        defaultBrowserRefreshTick++
    }

    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                defaultBrowserRefreshTick++
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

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
                title = "Очистка памяти (LittleChrome Memory Saver)",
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
                    subtitle = "Усыпляет фоновые вкладки, сбрасывает кэш браузера и сжимает Rust/native heap",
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

                    Spacer(Modifier.height(10.dp))
                    Text(
                        text = "Свой интервал очистки (от 5 сек до 24 ч):",
                        color = colors.onSurfaceVariant,
                        fontSize = 12.sp,
                    )
                    Spacer(Modifier.height(6.dp))
                    val (initVal, initUnit) = remember(settings.autoCleanIntervalSeconds) {
                        BrowserSettingsState.splitIntervalToUnit(settings.autoCleanIntervalSeconds)
                    }
                    var customNumText by remember(settings.autoCleanIntervalSeconds) {
                        mutableStateOf(initVal.toString())
                    }
                    var customUnit by remember(settings.autoCleanIntervalSeconds) {
                        mutableStateOf(initUnit)
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        OutlinedTextField(
                            value = customNumText,
                            onValueChange = { raw -> customNumText = raw.filter { it.isDigit() }.take(5) },
                            placeholder = { Text("10", fontSize = 13.sp) },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                            modifier = Modifier.width(92.dp),
                        )
                        Row(
                            modifier = Modifier
                                .weight(1f)
                                .horizontalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            for ((uKey, uLabel) in listOf("sec" to "Сек", "min" to "Мин", "hour" to "Час")) {
                                FilterChip(
                                    selected = customUnit == uKey,
                                    onClick = { customUnit = uKey },
                                    label = { Text(uLabel) },
                                )
                            }
                        }
                    }
                    Spacer(Modifier.height(6.dp))
                    OutlinedButton(
                        onClick = {
                            val num = customNumText.toIntOrNull()?.coerceAtLeast(1) ?: 1
                            val mult = when (customUnit) {
                                "hour" -> 3600
                                "min" -> 60
                                else -> 1
                            }
                            val totalSec = (num.toLong() * mult.toLong()).coerceIn(5L, 86400L).toInt()
                            onUpdateSettings { it.copy(autoCleanIntervalSeconds = totalSec) }
                        },
                        shape = RoundedCornerShape(16.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("Применить свой интервал")
                    }
                }

                Spacer(Modifier.height(10.dp))
                SettingSwitchRow(
                    title = "Автоочистка ОЗУ при закрытии вкладки",
                    subtitle = "Сразу сжимает память после закрытия вкладки (как в Windows-версии)",
                    checked = settings.autoCleanOnTabClose,
                    onCheckedChange = { enabled ->
                        onUpdateSettings { it.copy(autoCleanOnTabClose = enabled) }
                    },
                )

                Spacer(Modifier.height(8.dp))
                SettingSwitchRow(
                    title = "Мягкая заморозка фоновых вкладок",
                    subtitle = "Экономит ОЗУ без перезагрузки и потери введённых данных",
                    checked = settings.autoHibernateBackgroundTabs,
                    onCheckedChange = { enabled ->
                        onUpdateSettings { it.copy(autoHibernateBackgroundTabs = enabled) }
                    },
                )

                if (settings.autoHibernateBackgroundTabs) {
                    Spacer(Modifier.height(6.dp))
                    Text(
                        text = "Таймер усыпления неактивных вкладок: ${BrowserSettingsState.formatIntervalRu(settings.tabSleepIdleSeconds)}",
                        color = colors.onSurfaceVariant,
                        fontSize = 12.sp,
                    )
                    Spacer(Modifier.height(4.dp))
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        for (sec in BrowserSettingsState.TAB_SLEEP_PRESETS_SEC) {
                            FilterChip(
                                selected = settings.tabSleepIdleSeconds == sec,
                                onClick = { onUpdateSettings { it.copy(tabSleepIdleSeconds = sec) } },
                                label = { Text(BrowserSettingsState.formatIntervalRu(sec)) },
                            )
                        }
                    }

                    Spacer(Modifier.height(8.dp))
                    Text(
                        text = "Свой таймер заморозки (от 5 сек до 24 ч):",
                        color = colors.onSurfaceVariant,
                        fontSize = 12.sp,
                    )
                    Spacer(Modifier.height(6.dp))
                    val (sleepInitVal, sleepInitUnit) = remember(settings.tabSleepIdleSeconds) {
                        BrowserSettingsState.splitIntervalToUnit(settings.tabSleepIdleSeconds)
                    }
                    var sleepNumText by remember(settings.tabSleepIdleSeconds) {
                        mutableStateOf(sleepInitVal.toString())
                    }
                    var sleepUnit by remember(settings.tabSleepIdleSeconds) {
                        mutableStateOf(sleepInitUnit)
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        OutlinedTextField(
                            value = sleepNumText,
                            onValueChange = { raw -> sleepNumText = raw.filter { it.isDigit() }.take(5) },
                            placeholder = { Text("2", fontSize = 13.sp) },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                            modifier = Modifier.width(92.dp),
                        )
                        Row(
                            modifier = Modifier
                                .weight(1f)
                                .horizontalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            for ((uKey, uLabel) in listOf("sec" to "Сек", "min" to "Мин", "hour" to "Час")) {
                                FilterChip(
                                    selected = sleepUnit == uKey,
                                    onClick = { sleepUnit = uKey },
                                    label = { Text(uLabel) },
                                )
                            }
                        }
                    }
                    Spacer(Modifier.height(6.dp))
                    OutlinedButton(
                        onClick = {
                            val num = sleepNumText.toIntOrNull()?.coerceAtLeast(1) ?: 1
                            val mult = when (sleepUnit) {
                                "hour" -> 3600
                                "min" -> 60
                                else -> 1
                            }
                            val totalSec = (num.toLong() * mult.toLong()).coerceIn(5L, 86400L).toInt()
                            onUpdateSettings { it.copy(tabSleepIdleSeconds = totalSec) }
                        },
                        shape = RoundedCornerShape(16.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("Применить")
                    }
                }

                Spacer(Modifier.height(8.dp))
                SettingSwitchRow(
                    title = "Показывать индикатор ОЗУ на верхней панели",
                    subtitle = "Если выключено, кнопка очистки памяти находится в меню «трёх точек»",
                    checked = settings.showMemoryPillInToolbar,
                    onCheckedChange = { enabled ->
                        onUpdateSettings { it.copy(showMemoryPillInToolbar = enabled) }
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
                        placeholder = { Text("example.com", fontSize = 13.sp) },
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

            // 2. In-App DNS-over-HTTPS (Cloudflare / Google / OpenDNS / Custom / System)
            SettingsCard(title = "DNS-сервер (DNS-over-HTTPS)") {
                val activeDns = BrowserSettingsState.resolveDns(settings.dnsProvider, settings.customDohUri)
                Text(
                    text = "Активный сервер: ${activeDns.label} (${activeDns.subtitle})",
                    color = colors.onSurfaceVariant,
                    fontSize = 12.sp,
                )
                Spacer(Modifier.height(4.dp))
                Text(
                    text = "Шифрование DNS работает внутри LittleChrome без изменения системных настроек устройства.",
                    color = colors.onSurfaceVariant,
                    fontSize = 11.sp,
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
                    FilterChip(
                        selected = settings.dnsProvider.equals(BrowserSettingsState.DNS_CUSTOM, ignoreCase = true),
                        onClick = { onUpdateSettings { it.copy(dnsProvider = BrowserSettingsState.DNS_CUSTOM) } },
                        label = { Text("Свой URL") },
                    )
                }
                if (settings.dnsProvider.equals(BrowserSettingsState.DNS_CUSTOM, ignoreCase = true)) {
                    Spacer(Modifier.height(8.dp))
                    var dohInput by remember(settings.customDohUri) { mutableStateOf(settings.customDohUri) }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        OutlinedTextField(
                            value = dohInput,
                            onValueChange = { dohInput = it },
                            placeholder = { Text("https://dns.quad9.net/dns-query", fontSize = 12.sp) },
                            singleLine = true,
                            modifier = Modifier.weight(1f),
                        )
                        Button(
                            onClick = {
                                val clean = dohInput.trim()
                                if (clean.startsWith("https://", ignoreCase = true)) {
                                    onUpdateSettings {
                                        it.copy(
                                            dnsProvider = BrowserSettingsState.DNS_CUSTOM,
                                            customDohUri = clean,
                                        )
                                    }
                                    Toast.makeText(context, "DoH-сервер применён", Toast.LENGTH_SHORT).show()
                                } else {
                                    Toast.makeText(context, "Введите URL вида https://...", Toast.LENGTH_SHORT).show()
                                }
                            },
                            shape = RoundedCornerShape(14.dp),
                        ) { Text("ОК") }
                    }
                }
            }

            // 2.5 Default Browser Role & External Links / Custom Tabs
            SettingsCard(
                title = "Браузер по умолчанию",
                icon = LittleChromeIcons.Public,
            ) {
                Text(
                    text = if (isDefaultBrowser) {
                        "LittleChrome выбран браузером по умолчанию"
                    } else {
                        "LittleChrome не выбран браузером по умолчанию"
                    },
                    color = if (isDefaultBrowser) colors.secondary else colors.onSurface,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Medium,
                )
                Spacer(Modifier.height(4.dp))
                Text(
                    text = "Внешние ссылки из Telegram и других приложений (включая встроенные окна Custom Tabs) будут открываться в LittleChrome.",
                    color = colors.onSurfaceVariant,
                    fontSize = 12.sp,
                )
                Spacer(Modifier.height(10.dp))
                if (isDefaultBrowser) {
                    OutlinedButton(
                        onClick = {
                            runCatching {
                                defaultBrowserLauncher.launch(
                                    Intent(Settings.ACTION_MANAGE_DEFAULT_APPS_SETTINGS)
                                )
                            }.onFailure {
                                Toast.makeText(context, "Не удалось открыть настройки приложений", Toast.LENGTH_SHORT).show()
                            }
                        },
                        shape = RoundedCornerShape(18.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("Настройки приложений по умолчанию")
                    }
                } else {
                    Button(
                        onClick = {
                            val reqIntent = DefaultBrowserHelper.createDefaultBrowserRequestIntent(context)
                            val launched = runCatching {
                                defaultBrowserLauncher.launch(reqIntent)
                            }.isSuccess
                            if (!launched) {
                                runCatching {
                                    defaultBrowserLauncher.launch(
                                        Intent(Settings.ACTION_MANAGE_DEFAULT_APPS_SETTINGS)
                                    )
                                }.onFailure {
                                    Toast.makeText(context, "Не удалось открыть выбор браузера", Toast.LENGTH_SHORT).show()
                                }
                            }
                        },
                        shape = RoundedCornerShape(18.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("Сделать браузером по умолчанию")
                    }
                }
            }

            // 3. Search Engines & Built-in On-Demand Tor
            SettingsCard(title = "Поисковые системы и сеть Tor") {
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

                Spacer(Modifier.height(14.dp))
                val torStatusText = when (torStatus.phase) {
                    TorPhase.IDLE -> if (torStatus.available) {
                        "Встроенный Tor готов к запуску по требованию (0 МБ ОЗУ в простое)"
                    } else {
                        "Встроенный Tor недоступен в этой сборке"
                    }
                    TorPhase.CONNECTING -> {
                        val tr = torStatus.transport.takeIf { it.isNotBlank() }?.let {
                            " · ${TorEngine.transportLabel(it)}"
                        }.orEmpty()
                        "Подключение: ${torStatus.bootstrapPct}%$tr"
                    }
                    TorPhase.CONNECTED -> {
                        val tr = torStatus.transport.takeIf { it.isNotBlank() }?.let {
                            " · ${TorEngine.transportLabel(it)}"
                        }.orEmpty()
                        "Подключён$tr (127.0.0.1:${torStatus.port})"
                    }
                    TorPhase.ERROR -> torStatus.message.ifBlank { "Не удалось подключиться к сети Tor" }
                }
                val torStatusColor = when (torStatus.phase) {
                    TorPhase.CONNECTED -> Color(0xFFB37CE8)
                    TorPhase.ERROR -> colors.error
                    else -> colors.onSurface
                }

                Text(
                    text = "Встроенная сеть Tor",
                    color = colors.onSurface,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Medium,
                )
                Spacer(Modifier.height(2.dp))
                Text(
                    text = torStatusText,
                    color = torStatusColor,
                    fontSize = 13.sp,
                    fontWeight = FontWeight.Medium,
                )
                Spacer(Modifier.height(4.dp))
                Text(
                    text = "В обычном режиме Tor полностью выключен (0 МБ ОЗУ, 0% ЦП) и запускается автоматически при поиске через Tor с обходом блокировок (obfs4 / Snowflake).",
                    color = colors.onSurfaceVariant,
                    fontSize = 12.sp,
                )

                if (torStatus.phase == TorPhase.CONNECTING) {
                    Spacer(Modifier.height(8.dp))
                    LinearProgressIndicator(
                        progress = { torStatus.bootstrapPct.coerceIn(5, 100) / 100f },
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(6.dp)
                            .clip(RoundedCornerShape(3.dp)),
                        color = Color(0xFF9C5EC2),
                        trackColor = colors.surfaceVariant,
                    )
                }

                Spacer(Modifier.height(10.dp))
                if (torStatus.isActive) {
                    OutlinedButton(
                        onClick = onDisconnectTor,
                        shape = RoundedCornerShape(18.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("Отключить Tor")
                    }
                } else {
                    Button(
                        onClick = onConnectTor,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = Color(0xFF7D4698),
                            contentColor = Color.White,
                        ),
                        shape = RoundedCornerShape(18.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("Подключить Tor")
                    }
                }

                Spacer(Modifier.height(12.dp))
                Text(
                    text = "Мосты Tor (обход блокировок)",
                    color = colors.onSurface,
                    fontSize = 13.sp,
                    fontWeight = FontWeight.Medium,
                )
                Spacer(Modifier.height(6.dp))
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    FilterChip(
                        selected = !settings.torUseCustomBridges,
                        onClick = {
                            onUpdateSettings { it.copy(torUseCustomBridges = false) }
                        },
                        label = { Text("Авто (obfs4 / Snowflake)") },
                    )
                    FilterChip(
                        selected = settings.torUseCustomBridges,
                        onClick = {
                            onUpdateSettings { it.copy(torUseCustomBridges = true) }
                        },
                        label = { Text("Свои мосты") },
                    )
                }

                Spacer(Modifier.height(6.dp))
                Text(
                    text = "Получить свежие мосты (obfs4 / snowflake) можно в Telegram-боте @GetBridgesBot",
                    color = colors.primary,
                    fontSize = 12.sp,
                )

                if (settings.torUseCustomBridges) {
                    Spacer(Modifier.height(8.dp))
                    var bridgesDraft by remember(settings.torCustomBridges) {
                        mutableStateOf(settings.torCustomBridges)
                    }
                    val parsedCount = remember(bridgesDraft) {
                        TorEngine.parseCustomBridges(bridgesDraft).size
                    }
                    OutlinedTextField(
                        value = bridgesDraft,
                        onValueChange = { bridgesDraft = it },
                        label = { Text("Строки мостов obfs4 / snowflake / webtunnel / meek_lite", fontSize = 12.sp) },
                        placeholder = { Text("obfs4 IP:PORT FINGERPRINT cert=... iat-mode=0", fontSize = 12.sp) },
                        minLines = 3,
                        maxLines = 6,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Spacer(Modifier.height(4.dp))
                    Text(
                        text = if (parsedCount > 0) {
                            "Распознано рабочих строк мостов: $parsedCount"
                        } else {
                            "Вставьте одну или несколько строк obfs4 / snowflake / webtunnel / meek_lite (при сбое сработает авто-откат на встроенные мосты)"
                        },
                        color = colors.onSurfaceVariant,
                        fontSize = 11.sp,
                    )
                    Spacer(Modifier.height(8.dp))
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Button(
                            onClick = {
                                val cleaned = bridgesDraft.trim()
                                onUpdateSettings {
                                    it.copy(
                                        torUseCustomBridges = true,
                                        torCustomBridges = cleaned,
                                    )
                                }
                            },
                            shape = RoundedCornerShape(16.dp),
                            modifier = Modifier.weight(1f),
                        ) {
                            Text("Сохранить мосты")
                        }
                        OutlinedButton(
                            onClick = {
                                bridgesDraft = ""
                                onUpdateSettings {
                                    it.copy(
                                        torUseCustomBridges = false,
                                        torCustomBridges = "",
                                    )
                                }
                            },
                            shape = RoundedCornerShape(16.dp),
                        ) {
                            Text("Сбросить")
                        }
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

                Spacer(Modifier.height(10.dp))
                var customHexText by remember(settings.urlBarColorHex) { mutableStateOf(settings.urlBarColorHex) }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    OutlinedTextField(
                        value = customHexText,
                        onValueChange = { customHexText = it.take(9) },
                        label = { Text("Свой HEX цвет адресной строки", fontSize = 11.sp) },
                        placeholder = { Text("#243447", fontSize = 12.sp) },
                        singleLine = true,
                        modifier = Modifier.weight(1f),
                    )
                    Button(
                        onClick = {
                            val clean = customHexText.trim()
                            if (clean.matches(Regex("^#[0-9A-Fa-f]{6}([0-9A-Fa-f]{2})?$"))) {
                                onUpdateSettings { it.copy(urlBarColorHex = clean) }
                            }
                        },
                        shape = RoundedCornerShape(14.dp),
                    ) { Text("ОК") }
                }
            }

            // 5.2 App Icon Switcher (matching Windows built-in presets + custom image)
            SettingsCard(title = "Иконка браузера") {
                val activeIconId = AppIconManager.sanitizeIconId(settings.appIconId)
                val activeIconLabel = AppIconManager.labelForIconId(activeIconId)
                val canPinCustom = remember(context) { AppIconManager.canPinShortcut(context) }

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    Box(
                        modifier = Modifier
                            .size(62.dp)
                            .clip(CircleShape)
                            .border(1.5.dp, colors.outline.copy(alpha = 0.7f), CircleShape),
                        contentAlignment = Alignment.Center,
                    ) {
                        ActiveBrowserIcon(
                            appIconId = activeIconId,
                            customIconUpdatedAt = settings.customIconUpdatedAt,
                            size = 56.dp,
                            useMinimalHomeDefault = false,
                        )
                    }
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "Текущая иконка: $activeIconLabel",
                            color = colors.onSurface,
                            fontSize = 14.sp,
                            fontWeight = FontWeight.Medium,
                        )
                        Spacer(Modifier.height(2.dp))
                        Text(
                            text = "Выберите готовый стиль (меняет значок на рабочем столе Android) или загрузите свою картинку PNG/JPG/WEBP.",
                            color = colors.onSurfaceVariant,
                            fontSize = 12.sp,
                            lineHeight = 16.sp,
                        )
                    }
                }

                Spacer(Modifier.height(12.dp))
                Text("Готовые стили (как на Windows)", color = colors.onSurfaceVariant, fontSize = 12.sp)
                Spacer(Modifier.height(8.dp))

                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    for (preset in AppIconManager.PRESETS) {
                        val selected = activeIconId == preset.id
                        Column(
                            horizontalAlignment = Alignment.CenterHorizontally,
                            modifier = Modifier
                                .width(76.dp)
                                .clickable { onSelectAppIconPreset(preset.id) },
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(52.dp)
                                    .clip(CircleShape)
                                    .border(
                                        width = if (selected) 2.5.dp else 1.dp,
                                        color = if (selected) colors.primary else colors.outline.copy(alpha = 0.6f),
                                        shape = CircleShape,
                                    ),
                                contentAlignment = Alignment.Center,
                            ) {
                                PresetIconBadge(preset = preset, size = 44.dp)
                                if (selected) {
                                    Box(
                                        modifier = Modifier
                                            .align(Alignment.BottomEnd)
                                            .size(18.dp)
                                            .clip(CircleShape)
                                            .background(colors.primary),
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        Icon(
                                            Icons.Rounded.Check,
                                            contentDescription = null,
                                            tint = colors.onPrimary,
                                            modifier = Modifier.size(12.dp),
                                        )
                                    }
                                }
                            }
                            Spacer(Modifier.height(5.dp))
                            Text(
                                text = preset.label,
                                fontSize = 11.sp,
                                lineHeight = 13.sp,
                                color = if (selected) colors.primary else colors.onSurfaceVariant,
                                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                                maxLines = 2,
                            )
                        }
                    }
                }

                Spacer(Modifier.height(12.dp))
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Button(
                        onClick = onPickCustomIcon,
                        shape = RoundedCornerShape(16.dp),
                        modifier = Modifier.weight(1f),
                    ) {
                        Text("Свой значок", maxLines = 1)
                    }
                    OutlinedButton(
                        onClick = onResetAppIcon,
                        enabled = activeIconId != AppIconManager.ICON_DEFAULT,
                        shape = RoundedCornerShape(16.dp),
                    ) {
                        Text("Сбросить", maxLines = 1)
                    }
                }

                if (activeIconId == AppIconManager.ICON_CUSTOM && canPinCustom) {
                    Spacer(Modifier.height(8.dp))
                    OutlinedButton(
                        onClick = onPinCustomIconShortcut,
                        shape = RoundedCornerShape(16.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("Закрепить ярлык со своим значком на рабочем столе")
                    }
                }

                Spacer(Modifier.height(6.dp))
                Text(
                    text = "Лаунчер Android обновляет значок на рабочем столе за 1–3 секунды. Для своего изображения можно также закрепить отдельный ярлык на экране.",
                    color = colors.onSurfaceVariant,
                    fontSize = 11.sp,
                    lineHeight = 15.sp,
                )
            }

            // 5.5 Password Manager & CSV Import Shortcut
            SettingsCard(title = "Пароли и импорт CSV", icon = LittleChromeIcons.Key) {
                Text(
                    text = "Хранилище AES-256-GCM с автозаполнением, синхронизацией с ПК и импортом/экспортом CSV (Chrome, Firefox, Bitwarden).",
                    color = colors.onSurfaceVariant,
                    fontSize = 12.sp,
                )
                Spacer(Modifier.height(8.dp))
                OutlinedButton(
                    onClick = onOpenVault,
                    shape = RoundedCornerShape(18.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Icon(LittleChromeIcons.Key, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text("Открыть менеджер паролей (Импорт CSV)")
                }
            }

            // 6. Privacy, Incognito Hardening & Delete All Data
            SettingsCard(title = "Приватность и удаление данных") {
                SettingSwitchRow(
                    title = "Блокировщик рекламы и трекеров (Rust)",
                    subtitle = "Enhanced Tracking Protection + нативный Rust-фильтр (DRM и видео сохраняются)",
                    checked = settings.trackerBlockerEnabled,
                    onCheckedChange = { enabled ->
                        onUpdateSettings { it.copy(trackerBlockerEnabled = enabled) }
                    },
                )

                Spacer(Modifier.height(8.dp))
                SettingSwitchRow(
                    title = "Режим «Только HTTPS» (HTTPS-Only)",
                    subtitle = "Автоматически переключает сайты на защищённое соединение HTTPS",
                    checked = settings.httpsOnlyMode,
                    onCheckedChange = { enabled ->
                        onUpdateSettings { it.copy(httpsOnlyMode = enabled) }
                    },
                )

                Spacer(Modifier.height(8.dp))
                SettingSwitchRow(
                    title = "Отправлять запрос «Не отслеживать» (DNT)",
                    subtitle = "Сообщает сайтам о запрете отслеживания вашей активности",
                    checked = settings.doNotTrackEnabled,
                    onCheckedChange = { enabled ->
                        onUpdateSettings { it.copy(doNotTrackEnabled = enabled) }
                    },
                )

                Spacer(Modifier.height(8.dp))
                Text(
                    text = "Режим инкогнито: изолированные куки хранятся только в ОЗУ (без следов на диске), геолокация, камера и микрофон автоматически блокируются.",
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
                    text = "Движок: System WebView + Rust Core\nБез ИИ-функций и телеметрии.",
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

object DefaultBrowserHelper {
    fun isDefaultBrowser(context: Context): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val rm = context.getSystemService(RoleManager::class.java)
            if (rm != null && rm.isRoleAvailable(RoleManager.ROLE_BROWSER)) {
                return rm.isRoleHeld(RoleManager.ROLE_BROWSER)
            }
        }
        val probe = Intent(Intent.ACTION_VIEW, Uri.parse("http://example.com")).apply {
            addCategory(Intent.CATEGORY_BROWSABLE)
        }
        val resolved = runCatching {
            context.packageManager.resolveActivity(probe, PackageManager.MATCH_DEFAULT_ONLY)
        }.getOrNull()
        return resolved?.activityInfo?.packageName == context.packageName
    }

    fun createDefaultBrowserRequestIntent(context: Context): Intent {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val rm = context.getSystemService(RoleManager::class.java)
            if (rm != null && rm.isRoleAvailable(RoleManager.ROLE_BROWSER)) {
                return rm.createRequestRoleIntent(RoleManager.ROLE_BROWSER)
            }
        }
        return Intent(Settings.ACTION_MANAGE_DEFAULT_APPS_SETTINGS)
    }
}
