// ============================================================================
// LittleChrome Vault Web Application (Google Password Manager Style)
// ============================================================================

(() => {
  const state = {
    mode: "login", // "login" | "register"
    token: null,
    email: null,
    encryptionKey: null,
    authHash: null,
    version: 1,
    vault: { schema: 1, items: [], neverSave: [] },
    search: "",
    activeView: "passwords",
  };

  const $ = (id) => document.getElementById(id);

  let toastTimer = null;
  function showToast(message) {
    const el = $("toast");
    el.textContent = message;
    el.classList.remove("hidden");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.add("hidden"), 2800);
  }

  function avatarColor(str) {
    const palette = [
      "#1a73e8", "#34a853", "#ea4335", "#fbbc04",
      "#9334e6", "#e52592", "#00897b", "#f4511e",
    ];
    let hash = 0;
    for (let i = 0; i < str.length; i++) {
      hash = (hash * 31 + str.charCodeAt(i)) | 0;
    }
    return palette[Math.abs(hash) % palette.length];
  }

  function displayHost(url) {
    if (!url) return "";
    try {
      const u = /^https?:\/\//i.test(url) ? url : `https://${url}`;
      return new URL(u).hostname.replace(/^www\./, "");
    } catch {
      return url;
    }
  }

  async function api(path, options = {}) {
    const headers = { ...(options.headers || {}) };
    if (options.body && !headers["Content-Type"]) {
      headers["Content-Type"] = "application/json";
    }
    if (state.token) {
      headers["Authorization"] = `Bearer ${state.token}`;
    }
    const resp = await fetch(path, { ...options, headers });
    const data = await resp.json().catch(() => ({}));
    return { ok: resp.ok, status: resp.status, data };
  }

  // ==================== AUTH FLOW ====================
  function setAuthMode(mode) {
    state.mode = mode;
    $("tab-login").classList.toggle("active", mode === "login");
    $("tab-register").classList.toggle("active", mode === "register");
    $("auth-confirm-wrap").classList.toggle("hidden", mode !== "register");
    $("auth-submit").textContent =
      mode === "register" ? "Создать зашифрованное хранилище" : "Войти в хранилище";
    $("auth-error").classList.add("hidden");
  }

  function showAuthError(msg) {
    const el = $("auth-error");
    el.textContent = msg;
    el.classList.remove("hidden");
  }

  async function handleAuthSubmit(ev) {
    ev.preventDefault();
    const email = $("auth-email").value.trim().toLowerCase();
    const password = $("auth-password").value;
    const confirm = $("auth-confirm").value;

    $("auth-error").classList.add("hidden");
    if (state.mode === "register") {
      if (password.length < 8) {
        showAuthError("Мастер-пароль должен содержать минимум 8 символов.");
        return;
      }
      if (password !== confirm) {
        showAuthError("Пароли не совпадают.");
        return;
      }
    }

    const submitBtn = $("auth-submit");
    submitBtn.disabled = true;
    const prevLabel = submitBtn.textContent;
    submitBtn.textContent = "Вычисление ключа (PBKDF2)...";

    try {
      const { encryptionKey, authHash } = await VaultCrypto.deriveKeys(email, password);

      if (state.mode === "register") {
        const emptyVault = { schema: 1, items: [], neverSave: [] };
        const encrypted = await VaultCrypto.encryptVault(encryptionKey, emptyVault);
        const res = await api("/api/auth/register", {
          method: "POST",
          body: JSON.stringify({
            email,
            auth_hash: authHash,
            initial_iv: encrypted.iv,
            initial_ciphertext: encrypted.ciphertext,
          }),
        });
        if (!res.ok) {
          showAuthError(res.data.message || "Ошибка регистрации");
          return;
        }
        state.token = res.data.token;
        state.email = res.data.email;
        state.encryptionKey = encryptionKey;
        state.authHash = authHash;
        state.version = 1;
        state.vault = emptyVault;
        await savePersistentLocalSession();
        enterApp();
        showToast("Хранилище создано и зашифровано!");
      } else {
        const res = await api("/api/auth/login", {
          method: "POST",
          body: JSON.stringify({ email, auth_hash: authHash }),
        });
        if (!res.ok) {
          showAuthError(res.data.message || "Неверный email или мастер-пароль");
          return;
        }
        state.token = res.data.token;
        state.email = res.data.email;
        state.encryptionKey = encryptionKey;
        state.authHash = authHash;
        await pullVault();
        await savePersistentLocalSession();
        enterApp();
      }
    } catch (err) {
      showAuthError(err.message || "Не удалось подключиться к серверу");
    } finally {
      submitBtn.disabled = false;
      submitBtn.textContent = prevLabel;
    }
  }

  function enterApp() {
    $("auth-screen").classList.add("hidden");
    $("app-screen").classList.remove("hidden");
    $("user-email-badge").textContent = state.email;
    $("auth-password").value = "";
    $("auth-confirm").value = "";
    renderAll();
    updateGenerator();
    notifyExtensionVaultChanged();
  }

  async function savePersistentLocalSession() {
    if (!state.token || !state.email || !state.encryptionKey) return;
    try {
      const key_b64 = await VaultCrypto.exportKeyBase64(state.encryptionKey);
      await fetch("/api/auth/local-session", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          email: state.email,
          token: state.token,
          key_b64,
          server_url: window.location.origin,
        }),
      }).catch(() => {});
    } catch {}
  }

  async function tryRestorePersistentSession() {
    try {
      const resp = await fetch("/api/auth/local-session", { cache: "no-store" });
      if (!resp.ok) return;
      const data = await resp.json().catch(() => null);
      if (!data || !data.active || !data.token || !data.email || !data.key_b64) return;
      state.token = data.token;
      state.email = data.email;
      state.encryptionKey = await VaultCrypto.importKeyBase64(data.key_b64);
      await pullVault();
      enterApp();
    } catch {}
  }

  async function logout() {
    if (state.token) {
      await api("/api/auth/logout", { method: "POST" }).catch(() => {});
    }
    await fetch("/api/auth/local-session", { method: "DELETE" }).catch(() => {});
    state.token = null;
    state.encryptionKey = null;
    state.authHash = null;
    state.vault = { schema: 1, items: [], neverSave: [] };
    $("app-screen").classList.add("hidden");
    $("auth-screen").classList.remove("hidden");
    showToast("Вы вышли из хранилища");
  }

  // ==================== VAULT SYNC ====================
  function setSyncStatus(text, ok = true) {
    const badge = $("sync-badge");
    badge.textContent = text;
    badge.style.color = ok ? "var(--ok)" : "var(--warn)";
  }

  function notifyExtensionVaultChanged() {
    window.postMessage(
      { source: "littlechrome-vault-web", type: "VAULT_UPDATED" },
      window.location.origin
    );
  }

  async function pullVault() {
    setSyncStatus("● Синхронизация...", false);
    const res = await api("/api/vault", { method: "GET" });
    if (!res.ok) {
      throw new Error(res.data.message || "Не удалось загрузить хранилище");
    }
    const decrypted = await VaultCrypto.decryptVault(
      state.encryptionKey,
      res.data.iv,
      res.data.ciphertext
    );
    state.version = res.data.version;
    state.vault = decrypted;
    setSyncStatus(`● Синхронизировано (v${state.version})`, true);
    renderAll();
  }

  async function pushVault(retries = 2) {
    setSyncStatus("● Сохранение...", false);
    const encrypted = await VaultCrypto.encryptVault(state.encryptionKey, state.vault);
    const res = await api("/api/vault", {
      method: "PUT",
      body: JSON.stringify({
        expected_version: state.version,
        iv: encrypted.iv,
        ciphertext: encrypted.ciphertext,
      }),
    });

    if (res.ok) {
      state.version = res.data.version;
      setSyncStatus(`● Синхронизировано (v${state.version})`, true);
      renderAll();
      notifyExtensionVaultChanged();
      return;
    }

    if (res.status === 409 && res.data.latest && retries > 0) {
      const remoteVault = await VaultCrypto.decryptVault(
        state.encryptionKey,
        res.data.latest.iv,
        res.data.latest.ciphertext
      );
      state.vault = await VaultCrypto.mergeVaultsAsync(state.vault, remoteVault);
      state.version = res.data.latest.version;
      return pushVault(retries - 1);
    }

    setSyncStatus("● Ошибка синхронизации", false);
    showToast(res.data.message || "Ошибка сохранения на сервер");
  }

  // ==================== RENDERING ====================
  function activeItems() {
    return (state.vault.items || [])
      .filter((it) => !it.deleted)
      .sort((a, b) => (a.name || a.url || "").localeCompare(b.name || b.url || ""));
  }

  function renderAll() {
    renderPasswords();
    renderCheckup();
    renderSettings();
  }

  function renderPasswords() {
    const all = activeItems();
    $("nav-count").textContent = String(all.length);

    const q = state.search.trim().toLowerCase();
    const filtered = q
      ? all.filter(
          (it) =>
            (it.name || "").toLowerCase().includes(q) ||
            (it.url || "").toLowerCase().includes(q) ||
            (it.username || "").toLowerCase().includes(q) ||
            (it.note || "").toLowerCase().includes(q)
        )
      : all;

    const listEl = $("passwords-list");
    const emptyEl = $("passwords-empty");
    listEl.innerHTML = "";

    if (filtered.length === 0) {
      emptyEl.classList.remove("hidden");
      return;
    }
    emptyEl.classList.add("hidden");

    for (const item of filtered) {
      const host = displayHost(item.url);
      const title = item.name || host || "Без названия";
      const letter = (title[0] || "?").toUpperCase();

      const row = document.createElement("div");
      row.className = "pw-row";

      const avatar = document.createElement("div");
      avatar.className = "site-avatar";
      avatar.style.background = avatarColor(host || title);
      avatar.textContent = letter;

      const meta = document.createElement("div");
      meta.className = "pw-meta";
      meta.addEventListener("click", () => openItemModal(item));

      const titleEl = document.createElement("div");
      titleEl.className = "pw-title";
      titleEl.textContent = title;
      if (host && host !== title) {
        const dom = document.createElement("span");
        dom.className = "pw-domain";
        dom.textContent = host;
        titleEl.appendChild(dom);
      }

      const userEl = document.createElement("div");
      userEl.className = "pw-user";
      userEl.textContent = item.username || "(без логина)";

      meta.appendChild(titleEl);
      meta.appendChild(userEl);

      const actions = document.createElement("div");
      actions.className = "pw-actions";

      const btnCopyUser = document.createElement("button");
      btnCopyUser.className = "mini-btn";
      btnCopyUser.textContent = "Логин";
      btnCopyUser.addEventListener("click", (e) => {
        e.stopPropagation();
        navigator.clipboard.writeText(item.username || "");
        showToast("Логин скопирован");
      });

      const btnCopyPass = document.createElement("button");
      btnCopyPass.className = "mini-btn";
      btnCopyPass.textContent = "Пароль";
      btnCopyPass.addEventListener("click", (e) => {
        e.stopPropagation();
        navigator.clipboard.writeText(item.password || "");
        showToast("Пароль скопирован");
      });

      const btnEdit = document.createElement("button");
      btnEdit.className = "mini-btn";
      btnEdit.textContent = "Изменить";
      btnEdit.addEventListener("click", (e) => {
        e.stopPropagation();
        openItemModal(item);
      });

      actions.append(btnCopyUser, btnCopyPass, btnEdit);
      row.append(avatar, meta, actions);
      listEl.appendChild(row);
    }
  }

  function renderCheckup() {
    const items = activeItems();
    const passCount = new Map();
    for (const it of items) {
      if (it.password) {
        passCount.set(it.password, (passCount.get(it.password) || 0) + 1);
      }
    }

    const issues = [];
    let weakCount = 0;
    let reusedCount = 0;

    for (const it of items) {
      const strength = VaultCrypto.evaluateStrength(it.password);
      const isWeak = strength.level === "weak";
      const isReused = it.password && (passCount.get(it.password) || 0) > 1;
      if (isWeak) weakCount++;
      if (isReused) reusedCount++;
      if (isWeak || isReused) {
        issues.push({ item: it, isWeak, isReused });
      }
    }

    const badge = $("nav-issues");
    badge.textContent = String(issues.length);
    badge.classList.toggle("hidden", issues.length === 0);

    $("checkup-summary").innerHTML = `
      <div class="stat-card">
        <div class="stat-value ok">${items.length}</div>
        <div class="stat-label">Всего проверено паролей</div>
      </div>
      <div class="stat-card">
        <div class="stat-value ${weakCount > 0 ? "danger" : "ok"}">${weakCount}</div>
        <div class="stat-label">Слабых или коротких</div>
      </div>
      <div class="stat-card">
        <div class="stat-value ${reusedCount > 0 ? "warn" : "ok"}">${reusedCount}</div>
        <div class="stat-label">Повторяющихся на разных сайтах</div>
      </div>
    `;

    const list = $("checkup-list");
    list.innerHTML = "";
    if (issues.length === 0) {
      list.innerHTML = `
        <div class="empty-state">
          <div class="empty-icon">✅</div>
          <h3>Отличный результат!</h3>
          <p>Слабых и повторяющихся паролей не обнаружено.</p>
        </div>
      `;
      return;
    }

    for (const { item, isWeak, isReused } of issues) {
      const row = document.createElement("div");
      row.className = "pw-row";

      const meta = document.createElement("div");
      meta.className = "pw-meta";
      meta.addEventListener("click", () => openItemModal(item));

      const title = document.createElement("div");
      title.className = "pw-title";
      title.textContent = item.name || displayHost(item.url);
      if (isWeak) {
        const tag = document.createElement("span");
        tag.className = "issue-tag weak";
        tag.textContent = "Слабый";
        title.appendChild(tag);
      }
      if (isReused) {
        const tag = document.createElement("span");
        tag.className = "issue-tag reused";
        tag.textContent = "Повторяется";
        title.appendChild(tag);
      }

      const user = document.createElement("div");
      user.className = "pw-user";
      user.textContent = item.username;
      meta.append(title, user);

      const fixBtn = document.createElement("button");
      fixBtn.className = "btn-secondary";
      fixBtn.textContent = "Заменить пароль";
      fixBtn.addEventListener("click", () => openItemModal(item));

      row.append(meta, fixBtn);
      list.appendChild(row);
    }
  }

  function renderSettings() {
    const never = state.vault.neverSave || [];
    $("never-save-summary").textContent =
      never.length === 0
        ? "Нет исключённых сайтов"
        : `Исключено сайтов (${never.length}): ${never.join(", ")}`;
  }

  // ==================== MODAL CRUD ====================
  function openItemModal(item = null) {
    $("item-id").value = item ? item.id : "";
    $("item-url").value = item ? item.url || "" : "";
    $("item-name").value = item ? item.name || "" : "";
    $("item-username").value = item ? item.username || "" : "";
    $("item-password").value = item ? item.password || "" : "";
    $("item-password").type = "password";
    $("item-note").value = item ? item.note || "" : "";
    $("modal-title").textContent = item ? "Редактировать пароль" : "Добавить пароль";
    $("item-delete").classList.toggle("hidden", !item);
    $("item-modal").classList.remove("hidden");
  }

  function closeItemModal() {
    $("item-modal").classList.add("hidden");
  }

  async function handleSaveItem(ev) {
    ev.preventDefault();
    const id = $("item-id").value;
    let url = $("item-url").value.trim();
    if (url && !/^https?:\/\//i.test(url)) {
      url = `https://${url}`;
    }
    const name = $("item-name").value.trim() || displayHost(url);
    const username = $("item-username").value.trim();
    const password = $("item-password").value;
    const note = $("item-note").value.trim();
    const now = Date.now();

    if (id) {
      const existing = state.vault.items.find((x) => x.id === id);
      if (existing) {
        Object.assign(existing, { url, name, username, password, note, updatedAt: now });
      }
    } else {
      state.vault.items.push({
        id: VaultCrypto.randomId(),
        url,
        name,
        username,
        password,
        note,
        createdAt: now,
        updatedAt: now,
      });
    }

    closeItemModal();
    await pushVault();
    showToast(id ? "Пароль обновлён" : "Пароль сохранён");
  }

  async function handleDeleteItem() {
    const id = $("item-id").value;
    if (!id) return;
    if (!confirm("Удалить этот пароль из хранилища?")) return;
    const existing = state.vault.items.find((x) => x.id === id);
    if (existing) {
      existing.deleted = true;
      existing.updatedAt = Date.now();
    }
    closeItemModal();
    await pushVault();
    showToast("Пароль удалён");
  }

  // ==================== GENERATOR ====================
  let generatorSeq = 0;
  async function updateGenerator() {
    const seq = ++generatorSeq;
    const length = Number($("gen-len").value);
    $("gen-len-val").textContent = String(length);
    const opts = {
      length,
      upper: $("gen-upper").checked,
      lower: $("gen-lower").checked,
      digits: $("gen-digits").checked,
      symbols: $("gen-symbols").checked,
    };
    const pw = await VaultCrypto.generatePasswordAsync(opts);
    if (seq !== generatorSeq) return;
    $("gen-output").textContent = pw;
    const st = await VaultCrypto.evaluateStrengthAsync(pw);
    if (seq !== generatorSeq) return;
    const color =
      st.level === "strong" ? "var(--ok)" : st.level === "medium" ? "var(--warn)" : "var(--danger)";
    $("gen-strength").innerHTML = `<span style="color:${color}">Надёжность: ${st.label}</span>`;
  }

  // ==================== CSV IMPORT / EXPORT & PASSWORD CHANGE ====================
  async function handleCsvImport(ev) {
    const file = ev.target.files[0];
    ev.target.value = "";
    if (!file) return;

    try {
      const text = await file.text();
      const parsed = await VaultCsv.parseChromePasswordsCsvAsync(text);
      if (parsed.length === 0) {
        showToast("В CSV-файле не найдено записей");
        return;
      }

      const existingKeys = new Set(
        activeItems().map((it) => `${displayHost(it.url)}|${it.username}|${it.password}`)
      );

      let added = 0;
      let skipped = 0;
      for (const item of parsed) {
        const key = `${displayHost(item.url)}|${item.username}|${item.password}`;
        if (existingKeys.has(key)) {
          skipped++;
        } else {
          existingKeys.add(key);
          state.vault.items.push(item);
          added++;
        }
      }

      if (added > 0) {
        await pushVault();
      }
      showToast(`Импортировано: ${added}, пропущено дубликатов: ${skipped}`);
      switchView("passwords");
    } catch (err) {
      showToast(err.message || "Ошибка чтения CSV");
    }
  }

  async function handleCsvExport() {
    const csv = await VaultCsv.exportChromePasswordsCsvAsync(state.vault.items);
    const blob = new Blob([csv], { type: "text/csv;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `littlechrome-passwords-${new Date().toISOString().slice(0, 10)}.csv`;
    a.click();
    URL.revokeObjectURL(url);
    showToast("CSV-файл скачан");
  }

  async function handleChangeMasterPassword(ev) {
    ev.preventDefault();
    const curPw = $("cp-current").value;
    const newPw = $("cp-new").value;
    const confirmPw = $("cp-confirm").value;

    if (newPw.length < 8) {
      showToast("Новый мастер-пароль должен быть не короче 8 символов");
      return;
    }
    if (newPw !== confirmPw) {
      showToast("Новые пароли не совпадают");
      return;
    }

    try {
      const curKeys = await VaultCrypto.deriveKeys(state.email, curPw);
      const newKeys = await VaultCrypto.deriveKeys(state.email, newPw);
      const encrypted = await VaultCrypto.encryptVault(newKeys.encryptionKey, state.vault);

      const res = await api("/api/auth/change-password", {
        method: "POST",
        body: JSON.stringify({
          current_auth_hash: curKeys.authHash,
          new_auth_hash: newKeys.authHash,
          expected_version: state.version,
          iv: encrypted.iv,
          ciphertext: encrypted.ciphertext,
        }),
      });

      if (!res.ok) {
        showToast(res.data.message || "Ошибка смены мастер-пароля");
        return;
      }

      state.encryptionKey = newKeys.encryptionKey;
      state.authHash = newKeys.authHash;
      state.version = res.data.version;
      await savePersistentLocalSession();
      $("cp-current").value = "";
      $("cp-new").value = "";
      $("cp-confirm").value = "";
      showToast("Мастер-пароль успешно обновлён!");
    } catch (err) {
      showToast(err.message || "Ошибка смены мастер-пароля");
    }
  }

  function switchView(name) {
    state.activeView = name;
    document.querySelectorAll(".nav-item").forEach((btn) => {
      btn.classList.toggle("active", btn.dataset.view === name);
    });
    document.querySelectorAll(".view").forEach((v) => {
      v.classList.toggle("hidden", v.id !== `view-${name}`);
    });
  }

  // ==================== INIT EVENTS ====================
  $("tab-login").addEventListener("click", () => setAuthMode("login"));
  $("tab-register").addEventListener("click", () => setAuthMode("register"));
  $("auth-form").addEventListener("submit", handleAuthSubmit);

  document.querySelectorAll(".toggle-pw").forEach((btn) => {
    btn.addEventListener("click", () => {
      const target = $(btn.dataset.target);
      target.type = target.type === "password" ? "text" : "password";
    });
  });

  document.querySelectorAll(".nav-item").forEach((btn) => {
    btn.addEventListener("click", () => switchView(btn.dataset.view));
  });

  $("search-input").addEventListener("input", (e) => {
    state.search = e.target.value;
    if (state.activeView !== "passwords") switchView("passwords");
    renderPasswords();
  });

  $("btn-sync").addEventListener("click", async () => {
    try {
      await pullVault();
      showToast("Хранилище синхронизировано");
    } catch (e) {
      showToast(e.message || "Ошибка синхронизации");
    }
  });
  $("btn-logout").addEventListener("click", logout);

  $("btn-add-password").addEventListener("click", () => openItemModal(null));
  $("btn-empty-add").addEventListener("click", () => openItemModal(null));
  $("btn-empty-import").addEventListener("click", () => switchView("settings"));

  $("modal-close").addEventListener("click", closeItemModal);
  $("modal-cancel").addEventListener("click", closeItemModal);
  $("item-modal").addEventListener("click", (e) => {
    if (e.target === $("item-modal")) closeItemModal();
  });
  $("item-form").addEventListener("submit", handleSaveItem);
  $("item-delete").addEventListener("click", handleDeleteItem);
  $("item-gen-btn").addEventListener("click", async () => {
    const pw = await VaultCrypto.generatePasswordAsync({ length: 18 });
    $("item-password").value = pw;
    $("item-password").type = "text";
  });

  ["gen-len", "gen-upper", "gen-lower", "gen-digits", "gen-symbols"].forEach((id) => {
    $(id).addEventListener("input", updateGenerator);
  });
  $("gen-refresh").addEventListener("click", updateGenerator);
  $("gen-copy").addEventListener("click", () => {
    navigator.clipboard.writeText($("gen-output").textContent);
    showToast("Пароль скопирован");
  });

  $("import-csv-file").addEventListener("change", handleCsvImport);
  $("btn-export-csv").addEventListener("click", handleCsvExport);
  $("btn-clear-never").addEventListener("click", async () => {
    state.vault.neverSave = [];
    await pushVault();
    showToast("Список исключений очищен");
  });
  $("change-pw-form").addEventListener("submit", handleChangeMasterPassword);

  // Автовосстановление локальной сессии после перезапуска браузера
  tryRestorePersistentSession();

  // Периодическая автосинхронизация (подхватывает пароли, сохранённые расширением!)
  setInterval(() => {
    if (state.token && state.encryptionKey && !document.hidden) {
      pullVault().catch(() => {});
    }
  }, 15000);
})();
