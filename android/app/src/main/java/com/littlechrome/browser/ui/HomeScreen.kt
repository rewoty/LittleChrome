package com.littlechrome.browser.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.littlechrome.browser.R
import com.littlechrome.browser.engine.BrowserSettingsState
import com.littlechrome.browser.engine.UpdatePhase
import com.littlechrome.browser.engine.UpdateUiState

/**
 * Clean minimal LittleChrome Home Page: logo + title + search pill ONLY (zero widgets).
 * In Incognito mode, shows a strict DuckDuckGo / Tor selector + zero-cookie/zero-permission badge.
 */
@Composable
fun HomeScreen(
    searchEngine: String,
    privateSearchEngine: String,
    isPrivate: Boolean,
    onSelectPrivateSearch: (String) -> Unit,
    onSearchSubmit: (String) -> Unit,
    onLensClick: () -> Unit = {},
    updateState: UpdateUiState = UpdateUiState(),
    onClickUpdate: () -> Unit = {},
    modifier: Modifier = Modifier,
) {
    var query by remember { mutableStateOf("") }
    val focusManager = LocalFocusManager.current
    val colors = MaterialTheme.colorScheme
    val activeEngine = if (isPrivate) {
        BrowserSettingsState.sanitizePrivateSearch(privateSearchEngine)
    } else {
        BrowserSettingsState.sanitizeNormalSearch(searchEngine)
    }
    val placeholder = when (activeEngine) {
        BrowserSettingsState.SEARCH_DUCKDUCKGO -> "Найдите в DuckDuckGo или введите адрес"
        BrowserSettingsState.SEARCH_TOR -> "Найдите в Tor или введите адрес"
        else -> "Найдите в Google или введите адрес"
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.background)
            .padding(horizontal = 24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = 84.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            Image(
                painter = painterResource(id = R.drawable.ic_littlechrome_logo),
                contentDescription = "LittleChrome",
                modifier = Modifier.size(84.dp),
                colorFilter = ColorFilter.tint(colors.onBackground),
            )

            Spacer(modifier = Modifier.height(14.dp))

            Text(
                text = if (isPrivate) "LittleChrome · Инкогнито" else "LittleChrome",
                color = colors.onBackground,
                fontSize = 26.sp,
                fontWeight = FontWeight.Medium,
                letterSpacing = (-0.4).sp,
            )

            if (isPrivate) {
                Spacer(modifier = Modifier.height(8.dp))
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.Center,
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Lock,
                        contentDescription = null,
                        tint = colors.secondary,
                        modifier = Modifier.size(14.dp),
                    )
                    Spacer(Modifier.width(5.dp))
                    Text(
                        text = "Куки только в ОЗУ · история и следы на диске отключены",
                        color = colors.onSurfaceVariant,
                        fontSize = 12.sp,
                    )
                }
            }

            Spacer(modifier = Modifier.height(24.dp))

            val showLensIcon = !isPrivate && activeEngine == BrowserSettingsState.SEARCH_GOOGLE

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(52.dp)
                    .clip(RoundedCornerShape(26.dp))
                    .background(colors.surfaceVariant)
                    .border(1.dp, colors.outline.copy(alpha = 0.6f), RoundedCornerShape(26.dp))
                    .padding(start = 18.dp, end = if (showLensIcon) 10.dp else 18.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Rounded.Search,
                    contentDescription = null,
                    tint = colors.onSurfaceVariant,
                    modifier = Modifier.size(20.dp),
                )
                Spacer(modifier = Modifier.width(12.dp))
                Box(modifier = Modifier.weight(1f)) {
                    if (query.isEmpty()) {
                        Text(
                            text = placeholder,
                            color = colors.onSurfaceVariant,
                            fontSize = 15.sp,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    BasicTextField(
                        value = query,
                        onValueChange = { query = it },
                        singleLine = true,
                        textStyle = TextStyle(
                            color = colors.onSurface,
                            fontSize = 15.sp,
                        ),
                        cursorBrush = SolidColor(colors.primary),
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Go),
                        keyboardActions = KeyboardActions(
                            onGo = {
                                val submitted = query.trim()
                                if (submitted.isNotEmpty()) {
                                    focusManager.clearFocus()
                                    query = ""
                                    onSearchSubmit(submitted)
                                }
                            }
                        ),
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                if (showLensIcon) {
                    Spacer(modifier = Modifier.width(6.dp))
                    IconButton(
                        onClick = onLensClick,
                        modifier = Modifier.size(36.dp),
                    ) {
                        Icon(
                            imageVector = LittleChromeIcons.GoogleLens,
                            contentDescription = "Google Объектив",
                            tint = colors.onSurfaceVariant,
                            modifier = Modifier.size(20.dp),
                        )
                    }
                }
            }

            // In Incognito mode, strictly allow switching only between DuckDuckGo and Tor
            if (isPrivate) {
                Spacer(modifier = Modifier.height(14.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    FilterChip(
                        selected = activeEngine == BrowserSettingsState.SEARCH_DUCKDUCKGO,
                        onClick = { onSelectPrivateSearch(BrowserSettingsState.SEARCH_DUCKDUCKGO) },
                        label = { Text("DuckDuckGo") },
                    )
                    FilterChip(
                        selected = activeEngine == BrowserSettingsState.SEARCH_TOR,
                        onClick = { onSelectPrivateSearch(BrowserSettingsState.SEARCH_TOR) },
                        label = { Text("Tor") },
                    )
                }
            }

            if (updateState.updateAvailable) {
                Spacer(modifier = Modifier.height(18.dp))
                val isDownloading = updateState.phase == UpdatePhase.DOWNLOADING
                Button(
                    onClick = onClickUpdate,
                    enabled = !isDownloading,
                    shape = RoundedCornerShape(22.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                    ),
                ) {
                    if (isDownloading) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(16.dp),
                            strokeWidth = 2.dp,
                            color = colors.onPrimary,
                        )
                        Spacer(modifier = Modifier.width(8.dp))
                        Text(
                            text = "Загрузка… ${updateState.progressPct}%",
                            fontSize = 14.sp,
                            fontWeight = FontWeight.Medium,
                        )
                    } else {
                        Icon(
                            imageVector = LittleChromeIcons.Download,
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                        )
                        Spacer(modifier = Modifier.width(8.dp))
                        Text(
                            text = when (updateState.phase) {
                                UpdatePhase.NEEDS_PERMISSION -> "Разрешите установку и нажмите снова"
                                UpdatePhase.ERROR -> "Доступно обновление v${updateState.latestVersion} · Повторить"
                                else -> "Доступно обновление · v${updateState.latestVersion}"
                            },
                            fontSize = 14.sp,
                            fontWeight = FontWeight.Medium,
                        )
                    }
                }
                if (updateState.phase == UpdatePhase.ERROR && updateState.errorMessage.isNotBlank()) {
                    Spacer(modifier = Modifier.height(6.dp))
                    Text(
                        text = updateState.errorMessage,
                        color = colors.error,
                        fontSize = 12.sp,
                    )
                }
            }
        }
    }
}
