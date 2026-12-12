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
import androidx.compose.material.icons.rounded.Eco
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.littlechrome.browser.BuildConfig
import com.littlechrome.browser.engine.BrowserSettingsState
import com.littlechrome.browser.engine.MemorySnapshot

@Composable
fun SettingsScreen(
    settings: BrowserSettingsState,
    memory: MemorySnapshot,
    isCleaningMemory: Boolean,
    lastCleanSummary: String?,
    onUpdateSettings: ((BrowserSettingsState) -> BrowserSettingsState) -> Unit,
    onCleanMemoryNow: () -> Unit,
    onBack: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme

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
            // 1. Memory Saver & Auto-Clean
            SettingsCard(title = "Очистка памяти (Gecko Memory Saver)") {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "Текущий расход: ${memory.displayMb} МБ (PSS ${memory.totalPssMb} МБ)",
                            color = colors.onSurface,
                            fontSize = 14.sp,
                            fontWeight = FontWeight.Medium,
                        )
                        Text(
                            text = "Активных процессов: ${memory.processCount}" +
                                (if (!lastCleanSummary.isNullOrBlank()) " · $lastCleanSummary" else ""),
                            color = colors.onSurfaceVariant,
                            fontSize = 12.sp,
                        )
                    }
                }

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
                        Icon(Icons.Rounded.Eco, contentDescription = null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(8.dp))
                        Text("Очистить память сейчас")
                    }
                }

                Spacer(Modifier.height(12.dp))

                SettingSwitchRow(
                    title = "Автоматическая очистка памяти",
                    subtitle = "Периодически усыпляет фоновые вкладки и сбрасывает кэш Gecko",
                    checked = settings.autoCleanEnabled,
                    onCheckedChange = { enabled ->
                        onUpdateSettings { it.copy(autoCleanEnabled = enabled) }
                    },
                )

                if (settings.autoCleanEnabled) {
                    Spacer(Modifier.height(8.dp))
                    Text(
                        text = "Интервал автоочистки (мин):",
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
                        for (min in BrowserSettingsState.AUTO_CLEAN_INTERVALS) {
                            FilterChip(
                                selected = settings.autoCleanIntervalMinutes == min,
                                onClick = {
                                    onUpdateSettings { it.copy(autoCleanIntervalMinutes = min) }
                                },
                                label = { Text("$min мин") },
                            )
                        }
                    }
                }

                Spacer(Modifier.height(8.dp))
                SettingSwitchRow(
                    title = "Автоусыпление фоновых вкладок",
                    subtitle = "Выгружает неактивные вкладки при переключении (состояние сохраняется)",
                    checked = settings.autoHibernateBackgroundTabs,
                    onCheckedChange = { enabled ->
                        onUpdateSettings { it.copy(autoHibernateBackgroundTabs = enabled) }
                    },
                )
            }

            // 2. Appearance & URL Bar Color
            SettingsCard(title = "Внешний вид") {
                Text("Тема оформления", color = colors.onSurfaceVariant, fontSize = 12.sp)
                Spacer(Modifier.height(6.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    val modes = listOf(
                        BrowserSettingsState.THEME_DARK to "Тёмная",
                        BrowserSettingsState.THEME_LIGHT to "Светлая",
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

            // 3. Privacy & Search
            SettingsCard(title = "Приватность и поиск") {
                SettingSwitchRow(
                    title = "Блокировщик рекламы и трекеров",
                    subtitle = "Strict Enhanced Tracking Protection + фильтр рекламы и телеметрии (DRM сохраняется)",
                    checked = settings.trackerBlockerEnabled,
                    onCheckedChange = { enabled ->
                        onUpdateSettings { it.copy(trackerBlockerEnabled = enabled) }
                    },
                )

                Spacer(Modifier.height(10.dp))
                Text("Поисковая система", color = colors.onSurfaceVariant, fontSize = 12.sp)
                Spacer(Modifier.height(6.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    val engines = listOf(
                        BrowserSettingsState.SEARCH_GOOGLE to "Google",
                        BrowserSettingsState.SEARCH_DUCKDUCKGO to "DuckDuckGo",
                        BrowserSettingsState.SEARCH_YANDEX to "Яндекс",
                    )
                    for ((value, label) in engines) {
                        FilterChip(
                            selected = settings.searchEngine == value,
                            onClick = { onUpdateSettings { it.copy(searchEngine = value) } },
                            label = { Text(label) },
                        )
                    }
                }
            }

            // 4. About
            SettingsCard(title = "О браузере") {
                Text(
                    text = "LittleChrome Android ${BuildConfig.VERSION_NAME}",
                    color = colors.onSurface,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Medium,
                )
                Spacer(Modifier.height(2.dp))
                Text(
                    text = "Движок Mozilla GeckoView 162 (Gecko + WebRender + Widevine DRM).\nБез ИИ-функций, без аккаунта Mozilla и без телеметрии.",
                    color = colors.onSurfaceVariant,
                    fontSize = 12.sp,
                )
            }

            Spacer(Modifier.height(16.dp))
        }
    }
}

@Composable
private fun SettingsCard(
    title: String,
    content: @Composable () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    Surface(
        shape = RoundedCornerShape(16.dp),
        color = colors.surface,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(16.dp)) {
            Text(
                text = title,
                color = colors.primary,
                fontSize = 13.sp,
                fontWeight = FontWeight.SemiBold,
            )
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
