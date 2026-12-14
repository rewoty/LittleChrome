package com.littlechrome.browser.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.littlechrome.browser.engine.BrowserSettingsState
import com.littlechrome.browser.vault.VaultCrypto
import com.littlechrome.browser.vault.VaultItem
import com.littlechrome.browser.vault.VaultManager
import com.littlechrome.browser.vault.VaultUiState
import kotlinx.coroutines.launch

@Composable
fun VaultScreen(
    vaultState: VaultUiState,
    settings: BrowserSettingsState,
    vaultManager: VaultManager,
    onUpdateSettings: ((BrowserSettingsState) -> BrowserSettingsState) -> Unit,
    onBack: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val context = LocalContext.current
    val scope = rememberCoroutineScope()

    var showAddDialog by remember { mutableStateOf(false) }

    val importCsvLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocument(),
    ) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch {
            val csvText = runCatching {
                context.contentResolver.openInputStream(uri)?.bufferedReader(Charsets.UTF_8)?.use { it.readText() }
            }.getOrNull()
            if (csvText.isNullOrBlank()) {
                Toast.makeText(context, "Не удалось прочитать CSV-файл", Toast.LENGTH_LONG).show()
                return@launch
            }
            val res = vaultManager.importCsv(csvText)
            res.onSuccess { count ->
                Toast.makeText(context, "Импортировано паролей: $count", Toast.LENGTH_LONG).show()
            }.onFailure { err ->
                Toast.makeText(context, err.message ?: "Ошибка импорта CSV", Toast.LENGTH_LONG).show()
            }
        }
    }

    val exportCsvLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.CreateDocument("text/csv"),
    ) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        val csv = vaultManager.exportCsv()
        val ok = runCatching {
            context.contentResolver.openOutputStream(uri)?.bufferedWriter(Charsets.UTF_8)?.use { it.write(csv) }
            true
        }.getOrDefault(false)
        Toast.makeText(
            context,
            if (ok) "Пароли экспортированы в CSV" else "Не удалось сохранить CSV",
            Toast.LENGTH_SHORT,
        ).show()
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
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Назад", tint = colors.onBackground)
            }
            Text(
                text = "Менеджер паролей",
                color = colors.onBackground,
                fontSize = 19.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.weight(1f),
            )
            if (vaultState.isUnlocked) {
                IconButton(onClick = { showAddDialog = true }) {
                    Icon(Icons.Rounded.Add, contentDescription = "Добавить", tint = colors.primary)
                }
                IconButton(onClick = { vaultManager.lock() }) {
                    Icon(Icons.Rounded.Lock, contentDescription = "Заблокировать", tint = colors.onSurfaceVariant)
                }
            }
        }

        if (!vaultState.isUnlocked) {
            VaultUnlockPane(
                vaultState = vaultState,
                defaultEmail = vaultState.email.ifEmpty { settings.vaultEmail },
                defaultServer = settings.vaultServerUrl,
                onSubmit = { email, password, server, isRegister ->
                    onUpdateSettings { it.copy(vaultEmail = email, vaultServerUrl = server) }
                    scope.launch {
                        vaultManager.unlockOrCreate(email, password, server, isRegister)
                    }
                },
            )
        } else {
            VaultUnlockedPane(
                items = vaultState.items,
                statusMessage = vaultState.statusMessage,
                onImportCsv = {
                    importCsvLauncher.launch(arrayOf("text/csv", "text/comma-separated-values", "text/plain", "*/*"))
                },
                onExportCsv = {
                    exportCsvLauncher.launch("littlechrome-passwords.csv")
                },
                onCopy = { label, value ->
                    val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                    cm.setPrimaryClip(ClipData.newPlainText(label, value))
                    Toast.makeText(context, "$label скопирован", Toast.LENGTH_SHORT).show()
                },
                onDelete = { id ->
                    scope.launch { vaultManager.deleteItem(id) }
                },
            )
        }
    }

    if (showAddDialog) {
        AddPasswordDialog(
            onDismiss = { showAddDialog = false },
            onSave = { name, url, username, password ->
                scope.launch {
                    vaultManager.saveItem(name = name, url = url, username = username, password = password)
                    showAddDialog = false
                }
            },
        )
    }
}

@Composable
private fun VaultUnlockPane(
    vaultState: VaultUiState,
    defaultEmail: String,
    defaultServer: String,
    onSubmit: (email: String, password: String, server: String, isRegister: Boolean) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    var email by remember { mutableStateOf(defaultEmail) }
    var password by remember { mutableStateOf("") }
    var serverUrl by remember { mutableStateOf(defaultServer) }
    var showPassword by remember { mutableStateOf(false) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Surface(
            shape = RoundedCornerShape(16.dp),
            color = colors.surface,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Icon(LittleChromeIcons.Key, contentDescription = null, tint = colors.primary)
                    Spacer(Modifier.width(8.dp))
                    Text(
                        text = "LittleChrome E2E Хранилище (AES-256-GCM)",
                        color = colors.onSurface,
                        fontWeight = FontWeight.SemiBold,
                        fontSize = 15.sp,
                    )
                }
                Text(
                    text = "Пароли шифруются локально на устройстве. При желании укажите адрес ПК-сервера vault-server в вашей Wi-Fi сети для синхронизации с LittleChrome на Windows.",
                    color = colors.onSurfaceVariant,
                    fontSize = 12.sp,
                )

                OutlinedTextField(
                    value = email,
                    onValueChange = { email = it },
                    label = { Text("Email") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )

                OutlinedTextField(
                    value = password,
                    onValueChange = { password = it },
                    label = { Text("Мастер-пароль") },
                    singleLine = true,
                    visualTransformation = if (showPassword) VisualTransformation.None else PasswordVisualTransformation(),
                    trailingIcon = {
                        IconButton(onClick = { showPassword = !showPassword }) {
                            Icon(
                                if (showPassword) LittleChromeIcons.VisibilityOff else LittleChromeIcons.Visibility,
                                contentDescription = null,
                            )
                        }
                    },
                    modifier = Modifier.fillMaxWidth(),
                )

                OutlinedTextField(
                    value = serverUrl,
                    onValueChange = { serverUrl = it },
                    label = { Text("Сервер ПК (необязательно, напр. http://192.168.1.10:8765)") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )

                if (!vaultState.statusMessage.isNullOrBlank()) {
                    Text(
                        text = vaultState.statusMessage,
                        color = colors.primary,
                        fontSize = 13.sp,
                    )
                }

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Button(
                        onClick = { onSubmit(email, password, serverUrl, false) },
                        enabled = !vaultState.isBusy,
                        modifier = Modifier.weight(1f),
                    ) {
                        if (vaultState.isBusy) {
                            CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                        } else {
                            Text("Войти")
                        }
                    }
                    OutlinedButton(
                        onClick = { onSubmit(email, password, serverUrl, true) },
                        enabled = !vaultState.isBusy,
                        modifier = Modifier.weight(1f),
                    ) {
                        Text("Создать")
                    }
                }
            }
        }
    }
}

@Composable
private fun VaultUnlockedPane(
    items: List<VaultItem>,
    statusMessage: String?,
    onImportCsv: () -> Unit,
    onExportCsv: () -> Unit,
    onCopy: (label: String, value: String) -> Unit,
    onDelete: (String) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    var search by remember { mutableStateOf("") }
    val filtered = remember(items, search) {
        if (search.isBlank()) items
        else {
            val q = search.trim().lowercase()
            items.filter {
                it.name.lowercase().contains(q) ||
                    it.url.lowercase().contains(q) ||
                    it.username.lowercase().contains(q)
            }
        }
    }

    Column(modifier = Modifier.fillMaxSize().padding(horizontal = 16.dp)) {
        if (!statusMessage.isNullOrBlank()) {
            Text(
                text = statusMessage,
                color = colors.secondary,
                fontSize = 12.sp,
                modifier = Modifier.padding(bottom = 8.dp),
            )
        }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            OutlinedButton(
                onClick = onImportCsv,
                shape = RoundedCornerShape(18.dp),
                modifier = Modifier.weight(1f),
            ) {
                Text("Импорт CSV", fontSize = 13.sp)
            }
            OutlinedButton(
                onClick = onExportCsv,
                enabled = items.isNotEmpty(),
                shape = RoundedCornerShape(18.dp),
                modifier = Modifier.weight(1f),
            ) {
                Text("Экспорт CSV", fontSize = 13.sp)
            }
        }
        OutlinedTextField(
            value = search,
            onValueChange = { search = it },
            placeholder = { Text("Поиск по сайтам и логинам…") },
            singleLine = true,
            shape = RoundedCornerShape(24.dp),
            modifier = Modifier.fillMaxWidth().padding(bottom = 12.dp),
        )

        if (filtered.isEmpty()) {
            Text(
                text = "Сохранённых паролей пока нет. Нажмите «+» сверху или войдите на любой сайт для автосохранения.",
                color = colors.onSurfaceVariant,
                fontSize = 14.sp,
                modifier = Modifier.padding(top = 24.dp),
            )
        } else {
            LazyColumn(
                verticalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier.weight(1f),
            ) {
                items(filtered, key = { it.id }) { item ->
                    var revealed by remember(item.id) { mutableStateOf(false) }
                    Surface(
                        shape = RoundedCornerShape(14.dp),
                        color = colors.surface,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(modifier = Modifier.padding(14.dp)) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = item.name.ifBlank { item.url },
                                        color = colors.onSurface,
                                        fontWeight = FontWeight.SemiBold,
                                        fontSize = 15.sp,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                    Text(
                                        text = item.username,
                                        color = colors.onSurfaceVariant,
                                        fontSize = 13.sp,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                                IconButton(onClick = { onCopy("Логин", item.username) }) {
                                    Icon(LittleChromeIcons.ContentCopy, contentDescription = "Копировать логин", tint = colors.onSurfaceVariant)
                                }
                                IconButton(onClick = { onDelete(item.id) }) {
                                    Icon(Icons.Rounded.Delete, contentDescription = "Удалить", tint = colors.onSurfaceVariant)
                                }
                            }
                            Spacer(Modifier.height(6.dp))
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = if (revealed) item.password else "••••••••••••",
                                    color = colors.onSurface,
                                    fontSize = 13.sp,
                                    modifier = Modifier.weight(1f),
                                )
                                IconButton(onClick = { revealed = !revealed }) {
                                    Icon(
                                        if (revealed) LittleChromeIcons.VisibilityOff else LittleChromeIcons.Visibility,
                                        contentDescription = "Показать",
                                        tint = colors.onSurfaceVariant,
                                    )
                                }
                                TextButton(onClick = { onCopy("Пароль", item.password) }) {
                                    Text("Копировать")
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AddPasswordDialog(
    onDismiss: () -> Unit,
    onSave: (name: String, url: String, username: String, password: String) -> Unit,
) {
    var name by remember { mutableStateOf("") }
    var url by remember { mutableStateOf("https://") }
    var username by remember { mutableStateOf("") }
    var password by remember { mutableStateOf(VaultCrypto.generatePassword(18)) }
    val strength = remember(password) { VaultCrypto.evaluateStrength(password) }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Новый пароль") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = name,
                    onValueChange = { name = it },
                    label = { Text("Название (напр. Spotify)") },
                    singleLine = true,
                )
                OutlinedTextField(
                    value = url,
                    onValueChange = { url = it },
                    label = { Text("Адрес сайта") },
                    singleLine = true,
                )
                OutlinedTextField(
                    value = username,
                    onValueChange = { username = it },
                    label = { Text("Логин / Email") },
                    singleLine = true,
                )
                OutlinedTextField(
                    value = password,
                    onValueChange = { password = it },
                    label = { Text("Пароль (${strength.label})") },
                    singleLine = true,
                    trailingIcon = {
                        IconButton(onClick = { password = VaultCrypto.generatePassword(18) }) {
                            Icon(LittleChromeIcons.AutoFixHigh, contentDescription = "Сгенерировать")
                        }
                    },
                )
            }
        },
        confirmButton = {
            Button(
                onClick = {
                    if (username.isNotBlank() && password.isNotBlank()) {
                        onSave(name, url, username, password)
                    }
                }
            ) { Text("Сохранить") }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Отмена") }
        },
    )
}
