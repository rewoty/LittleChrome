package com.littlechrome.browser.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.littlechrome.browser.engine.BrowserTab
import com.littlechrome.browser.engine.UrlHelper

@Composable
fun TabSwitcherScreen(
    tabs: List<BrowserTab>,
    activeTabId: String,
    ramDisplayMb: Int,
    onSelectTab: (String) -> Unit,
    onCloseTab: (String) -> Unit,
    onHibernateTab: (String) -> Unit,
    onToggleAlwaysActive: (String) -> Unit = {},
    onHibernateAll: () -> Unit,
    onNewTab: (Boolean) -> Unit,
    onDismiss: () -> Unit,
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
                .padding(horizontal = 14.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "Вкладки (${tabs.size})",
                color = colors.onBackground,
                fontSize = 18.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.weight(1f),
            )

            FilledTonalButton(
                onClick = { onNewTab(true) },
                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 6.dp),
                shape = RoundedCornerShape(18.dp),
            ) {
                Icon(LittleChromeIcons.Shield, contentDescription = null, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(4.dp))
                Text("Инкогнито", fontSize = 12.sp)
            }

            Spacer(Modifier.width(8.dp))

            FilledTonalButton(
                onClick = { onNewTab(false) },
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
                shape = RoundedCornerShape(18.dp),
            ) {
                Icon(Icons.Rounded.Add, contentDescription = null, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(4.dp))
                Text("Новая", fontSize = 12.sp)
            }

            IconButton(onClick = onDismiss) {
                Icon(Icons.Rounded.Close, contentDescription = "Закрыть", tint = colors.onBackground)
            }
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(
                    imageVector = LittleChromeIcons.Eco,
                    contentDescription = null,
                    tint = colors.secondary,
                    modifier = Modifier.size(16.dp),
                )
                Spacer(Modifier.width(6.dp))
                Text(
                    text = "Память браузера: $ramDisplayMb МБ",
                    color = colors.onSurfaceVariant,
                    fontSize = 13.sp,
                )
            }
            if (tabs.size > 1) {
                Surface(
                    onClick = onHibernateAll,
                    shape = RoundedCornerShape(14.dp),
                    color = colors.surfaceVariant,
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(
                            LittleChromeIcons.Bedtime,
                            contentDescription = null,
                            tint = colors.secondary,
                            modifier = Modifier.size(14.dp),
                        )
                        Spacer(Modifier.width(5.dp))
                        Text("Усыпить фоновые", fontSize = 12.sp, color = colors.onSurface)
                    }
                }
            }
        }

        LazyVerticalGrid(
            columns = GridCells.Fixed(2),
            contentPadding = PaddingValues(14.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            modifier = Modifier.weight(1f),
        ) {
            items(tabs, key = { it.id }) { tab ->
                val isActive = tab.id == activeTabId
                val border = if (isActive) {
                    BorderStroke(2.dp, colors.primary)
                } else {
                    BorderStroke(1.dp, colors.outline.copy(alpha = 0.5f))
                }
                Surface(
                    shape = RoundedCornerShape(16.dp),
                    color = colors.surface,
                    border = border,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(148.dp)
                        .clip(RoundedCornerShape(16.dp))
                        .clickable { onSelectTab(tab.id) },
                ) {
                    Column(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(12.dp),
                        verticalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                imageVector = if (tab.isPrivate) LittleChromeIcons.Shield else LittleChromeIcons.Public,
                                contentDescription = null,
                                tint = if (tab.isPrivate) colors.primary else colors.onSurfaceVariant,
                                modifier = Modifier.size(16.dp),
                            )
                            Spacer(Modifier.width(6.dp))
                            Text(
                                text = tab.title,
                                color = colors.onSurface,
                                fontSize = 13.sp,
                                fontWeight = FontWeight.Medium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            IconButton(
                                onClick = { onCloseTab(tab.id) },
                                modifier = Modifier.size(26.dp),
                            ) {
                                Icon(
                                    Icons.Rounded.Close,
                                    contentDescription = "Закрыть вкладку",
                                    tint = colors.onSurfaceVariant,
                                    modifier = Modifier.size(16.dp),
                                )
                            }
                        }

                        Text(
                            text = if (tab.isHome) "Домашняя страница" else UrlHelper.extractHost(tab.url).ifEmpty { tab.url },
                            color = colors.onSurfaceVariant,
                            fontSize = 12.sp,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )

                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            val badgeText = when {
                                tab.isAlwaysActive -> "⚡ Всегда активна"
                                isActive -> "Активна"
                                tab.isSoftFrozen -> "Заморожена"
                                tab.isHibernated -> "Спит (0 МБ)"
                                tab.isHome -> "Пустая"
                                else -> "В памяти"
                            }
                            Box(
                                modifier = Modifier
                                    .clip(RoundedCornerShape(8.dp))
                                    .background(
                                        if (tab.isAlwaysActive || tab.isHibernated || tab.isSoftFrozen) {
                                            colors.secondary.copy(alpha = 0.16f)
                                        } else {
                                            colors.surfaceVariant
                                        }
                                    )
                                    .padding(horizontal = 8.dp, vertical = 3.dp)
                            ) {
                                Text(
                                    text = badgeText,
                                    fontSize = 11.sp,
                                    color = if (tab.isAlwaysActive || tab.isHibernated || tab.isSoftFrozen) {
                                        colors.secondary
                                    } else {
                                        colors.onSurfaceVariant
                                    },
                                )
                            }

                            Row(verticalAlignment = Alignment.CenterVertically) {
                                if (!tab.isHome) {
                                    Surface(
                                        onClick = { onToggleAlwaysActive(tab.id) },
                                        shape = RoundedCornerShape(8.dp),
                                        color = if (tab.isAlwaysActive) {
                                            colors.primary.copy(alpha = 0.22f)
                                        } else {
                                            colors.surfaceVariant
                                        },
                                    ) {
                                        Text(
                                            text = "⚡",
                                            fontSize = 12.sp,
                                            color = if (tab.isAlwaysActive) colors.primary else colors.onSurfaceVariant,
                                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                                        )
                                    }
                                }
                                if (!isActive && !tab.isHibernated && !tab.isSoftFrozen && !tab.isAlwaysActive && !tab.isHome) {
                                    IconButton(
                                        onClick = { onHibernateTab(tab.id) },
                                        modifier = Modifier.size(26.dp),
                                    ) {
                                        Icon(
                                            LittleChromeIcons.Bedtime,
                                            contentDescription = "Усыпить",
                                            tint = colors.secondary,
                                            modifier = Modifier.size(16.dp),
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
