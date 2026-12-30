// ============================================================================
// LittleChrome Extension — Background Script (Google Account + Пароли + Бейдж)
// ============================================================================

const DEFAULT_SERVER_URL = "http://127.0.0.1:8765";

const state = {
  serverUrl: DEFAULT_SERVER_URL,
  email: null,
  token: null,
  encryptionKey: null, // Хранится ТОЛЬКО в оперативной памяти
  version: 0,
  vault: { schema: 1, items: [], neverSave: [] },
  lastSyncAt: 0,
  pendingSaves: new Map(), // tabId -> { action, itemId, url, host, name, username, password, ts }
  recentUsernames: new Map(), // origin -> { username, ts } (для 2-шагового входа)
  knownHosts: new Set(), // RAM-only кэш доменов с сохранёнными паролями (для подсказки при заблокированном Vault)
};

function refreshKnownHosts() {
  state.knownHosts.clear();
  const items = (state.vault && Array.isArray(state.vault.items)) ? state.vault.items : [];
  for (const it of items) {
    if (!it || it.deleted || !it.url) continue;
    const h = VaultDomain.getHost(it.url);
    if (h) state.knownHosts.add(h);
  }
}

async function persistLocalSession() {
  if (!state.encryptionKey || !state.token || !state.email) return;
  try {
    const keyB64 = await VaultCrypto.exportKeyBase64(state.encryptionKey);
    await browser.storage.local.set({
      serverUrl: state.serverUrl,
      email: state.email,
      token: state.token,
      savedKeyB64: keyB64,
    });
    await fetch(`${state.serverUrl}/api/auth/local-session`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        email: state.email,
        token: state.token,
        key_b64: keyB64,
        server_url: state.serverUrl,
      }),
    }).catch(() => {});
  } catch {}
}

async function clearPersistedLocalSession() {
  await browser.storage.local.remove(["savedKeyB64"]).catch(() => {});
  await fetch(`${state.serverUrl}/api/auth/local-session`, {
    method: "DELETE",
  }).catch(() => {});
}

let ensureVaultPromise = null;
let defaultVaultChecked = false;
let localSessionServerReachable = false;

async function tryRestoreLocalSessionOnce() {
  if (state.encryptionKey && state.token) return true;
  try {
    const resp = await fetch(`${state.serverUrl}/api/auth/local-session`, { cache: "no-store" });
    localSessionServerReachable = true;
    if (!resp.ok) return false;
    const data = await resp.json().catch(() => ({}));
    if (data && data.active && data.token && data.email && data.key_b64) {
      if (data.server_url) state.serverUrl = data.server_url.replace(/\/+$/, "");
      state.email = data.email;
      state.token = data.token;
      state.encryptionKey = await VaultCrypto.importKeyBase64(data.key_b64);
      await browser.storage.local.set({
        serverUrl: state.serverUrl,
        email: state.email,
        token: state.token,
        savedKeyB64: data.key_b64,
      }).catch(() => {});
      await pullVault();
      startVaultSyncInterval();
      return true;
    }
  } catch {
    // Immediate graceful bailout if server is not ready or unreachable
  }
  return false;
}

function isNonVaultHttpUrl(url) {
  return Boolean(
    url &&
    /^https?:\/\//i.test(url) &&
    !VaultDomain.isVaultServerUrl(url, state.serverUrl)
  );
}

async function ensureDefaultLocalVaultIfEmpty() {
  try {
    const resp = await fetch(`${state.serverUrl}/api/auth/has-users`, { cache: "no-store" });
    if (!resp.ok) return false;
    const data = await resp.json().catch(() => ({}));
    if (data.has_users) {
      defaultVaultChecked = true;
      return false;
    }

    const autoEmail = "local@littlechrome.local";
    const autoPass = await VaultCrypto.generatePasswordAsync(32, state.serverUrl);
    const res = await handleLogin({
      email: autoEmail,
      password: autoPass,
      serverUrl: state.serverUrl,
      isRegister: true,
    });
    const ok = Boolean(res && res.ok);
    if (ok) defaultVaultChecked = true;
    return ok;
  } catch {
    return false;
  }
}

async function ensureDefaultLocalVaultLazy() {
  if (state.encryptionKey && state.token) return true;
  if (defaultVaultChecked) return false;
  if (ensureVaultPromise) return ensureVaultPromise;
  ensureVaultPromise = (async () => {
    try {
      await initStoragePromise;
      if (state.encryptionKey && state.token) {
        defaultVaultChecked = true;
        return true;
      }
      if (defaultVaultChecked) return false;
      if (!localSessionServerReachable) {
        const restored = await tryRestoreLocalSessionOnce();
        if (restored) {
          defaultVaultChecked = true;
          updateAllTabBadges();
          return true;
        }
      }
      const ok = await ensureDefaultLocalVaultIfEmpty();
      if (ok) {
        updateAllTabBadges();
      }
      return ok;
    } finally {
      ensureVaultPromise = null;
    }
  })();
  return ensureVaultPromise;
}

const translateConfig = { autoTranslate: false, targetLang: "ru" };
let translateConfigExplicitlySet = false;
let translatorScriptHandle = null;
let translatorSyncQueue = Promise.resolve();

function syncTranslatorRegistration() {
  translatorSyncQueue = translatorSyncQueue.then(async () => {
    const want = Boolean(translateConfig.autoTranslate);
    if (want) {
      if (
        !translatorScriptHandle &&
        typeof browser !== "undefined" &&
        browser.contentScripts &&
        browser.contentScripts.register
      ) {
        try {
          translatorScriptHandle = await browser.contentScripts.register({
            matches: ["http://*/*", "https://*/*"],
            js: [{ file: "lib/translator.js" }],
            runAt: "document_idle",
            allFrames: false,
          });
        } catch {
          translatorScriptHandle = null;
        }
      }
    } else if (translatorScriptHandle) {
      const handle = translatorScriptHandle;
      translatorScriptHandle = null;
      await handle.unregister().catch(() => {});
    }
  });
  return translatorSyncQueue;
}

let resolveStorageConfigLoaded;
const storageConfigLoadedPromise = new Promise((resolve) => {
  resolveStorageConfigLoaded = resolve;
});

async function initStorage() {
  const saved = (await browser.storage.local
    .get([
      "serverUrl",
      "email",
      "token",
      "savedKeyB64",
      "translateConfig",
      "blockerEnabled",
    ])
    .catch(() => ({}))) || {};
  if (saved.serverUrl) state.serverUrl = saved.serverUrl.replace(/\/+$/, "");
  if (saved.email) state.email = saved.email;
  if (saved.token) state.token = saved.token;

  if (!translateConfigExplicitlySet && saved.translateConfig) {
    if (typeof saved.translateConfig.autoTranslate === "boolean") {
      translateConfig.autoTranslate = saved.translateConfig.autoTranslate;
    }
    if (saved.translateConfig.targetLang) {
      translateConfig.targetLang = saved.translateConfig.targetLang;
    }
  }
  resolveStorageConfigLoaded();

  if (translateConfig.autoTranslate) {
    syncTranslatorRegistration();
  }
  LiteBlocker.init(typeof saved.blockerEnabled === "boolean" ? saved.blockerEnabled : true);

  let restored = false;
  if (saved.savedKeyB64 && state.token && state.email) {
    try {
      state.encryptionKey = await VaultCrypto.importKeyBase64(saved.savedKeyB64);
      await pullVault();
      startVaultSyncInterval();
      restored = true;
    } catch {
      state.encryptionKey = null;
    }
  }

  // Если Firefox сбросил временное storage.local при перезапуске — пробуем однократно восстановить DPAPI-сессию без retry-поллинга.
  if (!restored) {
    restored = await tryRestoreLocalSessionOnce();
  }

  updateAllTabBadges();
}

async function apiFetch(path, options = {}) {
  const url = `${state.serverUrl}${path}`;
  const headers = { ...(options.headers || {}) };
  if (options.body && !headers["Content-Type"]) {
    headers["Content-Type"] = "application/json";
  }
  if (state.token) {
    headers["Authorization"] = `Bearer ${state.token}`;
  }
  const resp = await fetch(url, { ...options, headers });
  const data = await resp.json().catch(() => ({}));
  return { ok: resp.ok, status: resp.status, data };
}

async function pullVault() {
  if (!state.encryptionKey) throw new Error("Хранилище заблокировано");
  try {
    const res = await apiFetch("/api/vault", { method: "GET" });
    if (res.status === 401) {
      state.token = null;
      stopVaultSyncInterval();
      await browser.storage.local.remove("token");
      throw new Error("Сессия истекла — войдите снова");
    }
    if (!res.ok) {
      throw new Error(res.data.message || "Ошибка загрузки с сервера");
    }
    if (state.lastSyncAt > 0 && res.data.version === state.version) {
      state.lastSyncAt = Date.now();
      return state.vault;
    }
    const decrypted = await VaultCrypto.decryptVault(
      state.encryptionKey,
      res.data.iv,
      res.data.ciphertext
    );
    state.version = res.data.version;
    state.vault = decrypted;
    refreshKnownHosts();
    state.lastSyncAt = Date.now();
    await browser.storage.local.set({
      cachedVault: {
        email: state.email,
        version: res.data.version,
        iv: res.data.iv,
        ciphertext: res.data.ciphertext,
      },
    });
    updateAllTabBadges();
    return state.vault;
  } catch (err) {
    // Офлайн-фоллбэк на локальный зашифрованный кэш
    const { cachedVault } = await browser.storage.local.get("cachedVault");
    if (cachedVault && cachedVault.email === state.email) {
      state.vault = await VaultCrypto.decryptVault(
        state.encryptionKey,
        cachedVault.iv,
        cachedVault.ciphertext
      );
      refreshKnownHosts();
      state.version = cachedVault.version || 1;
      updateAllTabBadges();
      return state.vault;
    }
    throw err;
  }
}

async function pushVault(retries = 2) {
  if (!state.encryptionKey || !state.token) {
    throw new Error("Хранилище заблокировано");
  }
  const encrypted = await VaultCrypto.encryptVault(state.encryptionKey, state.vault);
  const res = await apiFetch("/api/vault", {
    method: "PUT",
    body: JSON.stringify({
      expected_version: state.version,
      iv: encrypted.iv,
      ciphertext: encrypted.ciphertext,
    }),
  });

  if (res.ok) {
    state.version = res.data.version;
    state.lastSyncAt = Date.now();
    refreshKnownHosts();
    await browser.storage.local.set({
      cachedVault: {
        email: state.email,
        version: state.version,
        iv: encrypted.iv,
        ciphertext: encrypted.ciphertext,
      },
    });
    updateAllTabBadges();
    return;
  }

  if (res.status === 409 && res.data.latest && retries > 0) {
    const remote = await VaultCrypto.decryptVault(
      state.encryptionKey,
      res.data.latest.iv,
      res.data.latest.ciphertext
    );
    state.vault = await VaultCrypto.mergeVaultsAsync(state.vault, remote, state.serverUrl);
    state.version = res.data.latest.version;
    return pushVault(retries - 1);
  }

  throw new Error(res.data.message || "Не удалось синхронизировать хранилище");
}

async function handleLogin({ email, password, serverUrl, isRegister }) {
  if (serverUrl) {
    state.serverUrl = serverUrl.trim().replace(/\/+$/, "") || DEFAULT_SERVER_URL;
  }
  const normEmail = String(email || "").trim().toLowerCase();
  if (!normEmail || !password) {
    return { ok: false, error: "Введите email и мастер-пароль" };
  }

  try {
    const { encryptionKey, authHash } = await VaultCrypto.deriveKeys(
      normEmail,
      password,
      state.serverUrl
    );

    if (isRegister) {
      if (password.length < 8) {
        return { ok: false, error: "Мастер-пароль должен быть не короче 8 символов" };
      }
      const emptyVault = { schema: 1, items: [], neverSave: [] };
      const enc = await VaultCrypto.encryptVault(encryptionKey, emptyVault);
      const res = await apiFetch("/api/auth/register", {
        method: "POST",
        body: JSON.stringify({
          email: normEmail,
          auth_hash: authHash,
          initial_iv: enc.iv,
          initial_ciphertext: enc.ciphertext,
        }),
      });
      if (!res.ok) {
        return { ok: false, error: res.data.message || "Ошибка регистрации" };
      }
      state.token = res.data.token;
      state.email = res.data.email;
      state.encryptionKey = encryptionKey;
      state.version = 1;
      state.vault = emptyVault;
    } else {
      const res = await apiFetch("/api/auth/login", {
        method: "POST",
        body: JSON.stringify({ email: normEmail, auth_hash: authHash }),
      });
      if (!res.ok) {
        return { ok: false, error: res.data.message || "Неверный email или мастер-пароль" };
      }
      state.token = res.data.token;
      state.email = res.data.email;
      state.encryptionKey = encryptionKey;
      await pullVault();
    }

    await browser.storage.local.set({
      serverUrl: state.serverUrl,
      email: state.email,
      token: state.token,
    });
    await persistLocalSession();
    startVaultSyncInterval();
    updateAllTabBadges();
    return { ok: true, status: getPublicStatus() };
  } catch (err) {
    return {
      ok: false,
      error: `Нет связи с сервером (${state.serverUrl}): ${err.message || err}`,
    };
  }
}

function getPublicStatus() {
  const activeCount = (state.vault.items || []).filter((i) => !i.deleted).length;
  return {
    unlocked: Boolean(state.encryptionKey && state.token),
    hasAccount: Boolean(state.email),
    email: state.email,
    serverUrl: state.serverUrl,
    count: activeCount,
    version: state.version,
    lastSyncAt: state.lastSyncAt,
  };
}

const tabBadgeCache = new Map();
const tabBadgeUrlCache = new Map();

function setTabBadgeIfChanged(tabId, text, color) {
  const next = text || "";
  const prev = tabBadgeCache.get(tabId) || "";
  if (prev === next) return;
  if (next) {
    tabBadgeCache.set(tabId, next);
    if (color) {
      browser.browserAction.setBadgeBackgroundColor({ tabId, color }).catch(() => {});
    }
  } else {
    tabBadgeCache.delete(tabId);
  }
  browser.browserAction.setBadgeText({ tabId, text: next }).catch(() => {});
}

function getBadgeOriginKey(url) {
  if (!url || typeof url !== "string" || !/^https?:\/\//i.test(url)) return "";
  try {
    return new URL(url).origin;
  } catch {
    return url;
  }
}

function updateBadgeForTab(tabId, url) {
  if (!tabId) return;
  if (
    !state.encryptionKey ||
    !state.token ||
    !Array.isArray(state.vault.items) ||
    state.vault.items.length === 0
  ) {
    tabBadgeUrlCache.delete(tabId);
    setTabBadgeIfChanged(tabId, "", null);
    return;
  }
  const originKey = getBadgeOriginKey(url);
  if (!originKey) {
    tabBadgeUrlCache.set(tabId, "");
    setTabBadgeIfChanged(tabId, "", null);
    return;
  }
  if (tabBadgeUrlCache.get(tabId) === originKey) return;
  tabBadgeUrlCache.set(tabId, originKey);
  if (VaultDomain.isVaultServerUrl(originKey, state.serverUrl)) {
    setTabBadgeIfChanged(tabId, "", null);
    return;
  }
  const matches = VaultDomain.matchItems(state.vault.items, originKey);
  if (matches.length > 0) {
    setTabBadgeIfChanged(tabId, String(matches.length), "#1a73e8");
  } else {
    setTabBadgeIfChanged(tabId, "", null);
  }
}

async function updateAllTabBadges() {
  tabBadgeUrlCache.clear();
  if (
    !state.encryptionKey ||
    !state.token ||
    !Array.isArray(state.vault.items) ||
    state.vault.items.length === 0
  ) {
    for (const tabId of Array.from(tabBadgeCache.keys())) {
      setTabBadgeIfChanged(tabId, "", null);
    }
    return;
  }
  try {
    const tabs = await browser.tabs.query({});
    for (const tab of tabs) {
      updateBadgeForTab(tab.id, tab.url);
    }
  } catch {
    // ignore
  }
}

function handleCaptureCredentials(msg, sender) {
  const tabId = sender.tab ? sender.tab.id : null;
  const pageUrl = msg.url || (sender.tab ? sender.tab.url : "");
  if (!pageUrl || VaultDomain.isVaultServerUrl(pageUrl, state.serverUrl)) {
    return { pending: null };
  }
  if (!state.encryptionKey || !state.token) {
    return { pending: null };
  }

  const host = VaultDomain.getHost(pageUrl);
  if (!host) return { pending: null };
  if ((state.vault.neverSave || []).includes(host)) {
    return { pending: null };
  }

  let username = String(msg.username || "").trim();
  const password = String(msg.password || "");
  if (!password) return { pending: null };

  // Поддержка 2-шагового входа (если логин был на предыдущей странице)
  if (!username) {
    const origin = (() => {
      try { return new URL(pageUrl).origin; } catch { return host; }
    })();
    const recent = state.recentUsernames.get(origin);
    if (recent && Date.now() - recent.ts < 5 * 60 * 1000) {
      username = recent.username;
    }
  }

  const matches = VaultDomain.matchItems(state.vault.items, pageUrl);
  const exact = matches.find(
    (it) => it.username === username && it.password === password
  );
  if (exact) {
    return { pending: null };
  }

  const sameUser = matches.find(
    (it) => username && it.username.toLowerCase() === username.toLowerCase()
  );

  const pending = {
    action: sameUser ? "update" : "save",
    itemId: sameUser ? sameUser.id : null,
    url: pageUrl,
    host,
    name: msg.title || host,
    username,
    password,
    ts: Date.now(),
  };

  if (tabId != null) {
    state.pendingSaves.set(tabId, pending);
  }
  return { pending };
}

async function commitPendingSave(payload, tabId) {
  if (!state.encryptionKey || !state.token) {
    return { ok: false, error: "Хранилище заблокировано" };
  }
  const now = Date.now();
  const username = String(payload.username || "").trim();
  const password = String(payload.password || "");
  const url = String(payload.url || "");
  const host = VaultDomain.getHost(url) || payload.host || "site";

  if (!password) return { ok: false, error: "Пустой пароль" };

  if (payload.action === "update" && payload.itemId) {
    const item = state.vault.items.find((x) => x.id === payload.itemId);
    if (item) {
      item.username = username || item.username;
      item.password = password;
      item.updatedAt = now;
    }
  } else {
    state.vault.items.push({
      id: VaultCrypto.randomId(),
      name: payload.name || host,
      url,
      username,
      password,
      note: "",
      createdAt: now,
      updatedAt: now,
    });
  }

  if (tabId != null) state.pendingSaves.delete(tabId);
  await pushVault();
  return { ok: true };
}

const onTabUpdated = (tabId, changeInfo, tab) => {
  if ((!state.encryptionKey || !state.token) && !defaultVaultChecked) {
    const navUrl = changeInfo.url || (tab && tab.url) || "";
    if (
      (changeInfo.url || changeInfo.status === "loading" || changeInfo.status === "complete") &&
      isNonVaultHttpUrl(navUrl)
    ) {
      ensureDefaultLocalVaultLazy();
    }
  }
  if (changeInfo.url || changeInfo.status === "complete") {
    updateBadgeForTab(tabId, tab && tab.url);
  }
  if (changeInfo.status === "complete" && state.pendingSaves.size > 0) {
    const pending = state.pendingSaves.get(tabId);
    if (pending) {
      if (Date.now() - pending.ts > 2 * 60 * 1000) {
        state.pendingSaves.delete(tabId);
      } else {
        browser.tabs
          .sendMessage(tabId, { type: "SHOW_PENDING_SAVE", pending })
          .catch(() => {});
      }
    }
  }
};
try {
  browser.tabs.onUpdated.addListener(onTabUpdated, { properties: ["status", "url"] });
} catch {
  browser.tabs.onUpdated.addListener(onTabUpdated);
}

browser.tabs.onRemoved.addListener((tabId) => {
  state.pendingSaves.delete(tabId);
  tabBadgeCache.delete(tabId);
  tabBadgeUrlCache.delete(tabId);
});

browser.runtime.onMessage.addListener((msg, sender) => {
  const tabId = sender.tab ? sender.tab.id : null;

  switch (msg.type) {
    case "GET_STATUS":
      return (async () => {
        await ensureDefaultLocalVaultLazy();
        return getPublicStatus();
      })();

    case "LOGIN":
      return handleLogin({ ...msg, isRegister: false });

    case "REGISTER":
      return handleLogin({ ...msg, isRegister: true });

    case "LOCK":
      return (async () => {
        state.encryptionKey = null;
        state.version = 0;
        state.lastSyncAt = 0;
        state.vault = { schema: 1, items: [], neverSave: [] };
        stopVaultSyncInterval();
        await clearPersistedLocalSession();
        updateAllTabBadges();
        return { ok: true, status: getPublicStatus() };
      })();

    case "LOGOUT":
      return (async () => {
        if (state.token) {
          await apiFetch("/api/auth/logout", { method: "POST" }).catch(() => {});
        }
        state.token = null;
        state.encryptionKey = null;
        state.version = 0;
        state.lastSyncAt = 0;
        state.vault = { schema: 1, items: [], neverSave: [] };
        state.knownHosts.clear();
        stopVaultSyncInterval();
        await clearPersistedLocalSession();
        await browser.storage.local.remove(["token", "cachedVault", "savedKeyB64"]);
        updateAllTabBadges();
        return { ok: true, status: getPublicStatus() };
      })();

    case "SYNC_NOW":
      return (async () => {
        if (!state.encryptionKey || !state.token) return { ok: false };
        try {
          await pullVault();
          return { ok: true, status: getPublicStatus() };
        } catch (err) {
          return { ok: false, error: err.message };
        }
      })();

    case "GET_MATCHES_FOR_URL": {
      const url = msg.url || (sender.tab ? sender.tab.url : "");
      if (VaultDomain.isVaultServerUrl(url, state.serverUrl)) {
        return Promise.resolve({
          isVaultPage: true,
          unlocked: Boolean(state.encryptionKey && state.token),
          items: [],
        });
      }
      return (async () => {
        if (/^https?:\/\//i.test(url)) {
          await ensureDefaultLocalVaultLazy();
        }
        const unlocked = Boolean(state.encryptionKey && state.token);
        const items = unlocked
          ? await VaultDomain.matchItemsAsync(state.vault.items, url, state.serverUrl)
          : [];
        const host = VaultDomain.getHost(url);
        const hasDomainHint = Boolean(
          (unlocked && items.length > 0) ||
          (host && state.knownHosts.has(host))
        );
        return { isVaultPage: false, unlocked, items, hasDomainHint };
      })();
    }

    case "SEARCH_ITEMS":
      return (async () => {
        await ensureDefaultLocalVaultLazy();
        if (!state.encryptionKey || !state.token) {
          return { items: [] };
        }
        const q = String(msg.query || "").trim().toLowerCase();
        const active = (state.vault.items || []).filter((it) => !it.deleted);
        const filtered = q
          ? active.filter(
              (it) =>
                (it.name || "").toLowerCase().includes(q) ||
                (it.url || "").toLowerCase().includes(q) ||
                (it.username || "").toLowerCase().includes(q)
            )
          : active.slice(0, 30);
        return { items: filtered };
      })();

    case "RECORD_USERNAME": {
      const origin = msg.origin;
      const username = String(msg.username || "").trim();
      if (origin && username) {
        const now = Date.now();
        if (state.recentUsernames.size > 50) {
          for (const [k, v] of state.recentUsernames.entries()) {
            if (!v || now - v.ts >= 5 * 60 * 1000) {
              state.recentUsernames.delete(k);
            }
          }
        }
        state.recentUsernames.set(origin, { username, ts: now });
      }
      return Promise.resolve({ ok: true });
    }

    case "CAPTURE_CREDENTIALS":
      return (async () => {
        await ensureDefaultLocalVaultLazy();
        return handleCaptureCredentials(msg, sender);
      })();

    case "GET_PENDING_SAVE": {
      if (tabId == null) return Promise.resolve({ pending: null });
      const pending = state.pendingSaves.get(tabId);
      if (!pending || Date.now() - pending.ts > 2 * 60 * 1000) {
        state.pendingSaves.delete(tabId);
        return Promise.resolve({ pending: null });
      }
      return Promise.resolve({ pending });
    }

    case "COMMIT_PENDING_SAVE":
      return commitPendingSave(msg.payload, tabId).catch((err) => ({
        ok: false,
        error: err.message,
      }));

    case "DISMISS_PENDING_SAVE":
      return (async () => {
        if (tabId != null) state.pendingSaves.delete(tabId);
        if (msg.neverSaveHost && state.encryptionKey && state.token) {
          if (!state.vault.neverSave.includes(msg.neverSaveHost)) {
            state.vault.neverSave.push(msg.neverSaveHost);
            await pushVault().catch(() => {});
          }
        }
        return { ok: true };
      })();

    case "GENERATE_PASSWORD":
      return (async () => {
        await ensureDefaultLocalVaultLazy();
        return {
          password: await VaultCrypto.generatePasswordAsync(msg.length || 18, state.serverUrl),
        };
      })();

    case "OPEN_WEB_VAULT":
      return (async () => {
        await ensureDefaultLocalVaultLazy();
        await browser.tabs.create({ url: state.serverUrl });
        return { ok: true };
      })();

    case "GET_GOOGLE_STATUS":
      return (async () => {
        try {
          const c1 = await browser.cookies.get({
            url: "https://accounts.google.com",
            name: "__Secure-1PSID",
          });
          const c2 = await browser.cookies.get({
            url: "https://google.com",
            name: "SID",
          });
          return { signedIn: Boolean((c1 && c1.value) || (c2 && c2.value)) };
        } catch {
          return { signedIn: false };
        }
      })();

    case "OPEN_URL":
      if (msg.url && /^https?:\/\//i.test(msg.url)) {
        return browser.tabs.create({ url: msg.url }).then(() => ({ ok: true }));
      }
      return Promise.resolve({ ok: false });

    case "GET_BLOCKER_STATS":
      return Promise.resolve(LiteBlocker.getStats());

    case "SET_BLOCKER_ENABLED":
      return LiteBlocker.setEnabled(msg.enabled);

    case "GET_TRANSLATE_CONFIG":
      return Promise.resolve({ ...translateConfig });

    case "SET_TRANSLATE_CONFIG":
      return (async () => {
        translateConfigExplicitlySet = true;
        if (typeof msg.autoTranslate === "boolean") translateConfig.autoTranslate = msg.autoTranslate;
        if (typeof msg.targetLang === "string" && msg.targetLang) translateConfig.targetLang = msg.targetLang;
        await browser.storage.local.set({ translateConfig });
        await syncTranslatorRegistration();
        return { ...translateConfig };
      })();

    case "TRANSLATE_BATCH":
      return translateBatchFast(msg.texts || [], msg.targetLang || translateConfig.targetLang)
        .then((translated) => ({ translated }));

    case "TRANSLATE_ACTIVE_TAB":
      return translateActiveTab(msg.targetLang);

    default:
      return undefined;
  }
});

// ==================== БЫСТРЫЙ ПОЛНОСТРАНИЧНЫЙ ПЕРЕВОДЧИК (POST BATCH + LRU + RETRY) ====================
const TRANSLATE_CACHE_MAX = 6000;
const translateCache = new Map();

function isTranslatableTabUrl(url) {
  if (!url || typeof url !== "string") return false;
  if (!/^https?:\/\//i.test(url)) return false;
  try {
    const u = new URL(url);
    const h = (u.hostname || "").toLowerCase();
    if (!h || h === "127.0.0.1" || h === "localhost" || h === "::1" || h === "[::1]") {
      return false;
    }
    if (VaultDomain.isVaultServerUrl(url, state.serverUrl)) {
      return false;
    }
    return true;
  } catch {
    return false;
  }
}

async function translateActiveTab(targetLang) {
  const tabs = await browser.tabs.query({ active: true, currentWindow: true });
  const tab = tabs && tabs[0];
  if (!tab || tab.id == null || !isTranslatableTabUrl(tab.url)) {
    return { ok: false };
  }
  const lang = targetLang || translateConfig.targetLang || "ru";
  try {
    await browser.tabs.executeScript(tab.id, { file: "lib/translator.js" });
  } catch {
    // Already injected or restricted page
  }
  await browser.tabs
    .sendMessage(tab.id, {
      type: "LC_TRANSLATE_NOW",
      targetLang: lang,
    })
    .catch(() => {});
  return { ok: true };
}

function tCacheGet(key) {
  if (!translateCache.has(key)) return undefined;
  const v = translateCache.get(key);
  translateCache.delete(key);
  translateCache.set(key, v);
  return v;
}

function tCacheSet(key, val) {
  if (translateCache.size >= TRANSLATE_CACHE_MAX) {
    const oldest = translateCache.keys().next().value;
    if (oldest !== undefined) translateCache.delete(oldest);
  }
  translateCache.set(key, val);
}

function parseClients5Response(data, expectedLen) {
  if (!Array.isArray(data)) return null;
  // Когда в батче 1 элемент и sl=auto, clients5 может вернуть ["Перевод", "en"] или [["Перевод", "en"]]
  if (expectedLen === 1) {
    if (typeof data[0] === "string") return [data[0]];
    if (Array.isArray(data[0]) && typeof data[0][0] === "string") return [data[0][0]];
    return null;
  }
  const out = new Array(expectedLen).fill(null);
  for (let j = 0; j < expectedLen; j++) {
    const entry = data[j];
    if (Array.isArray(entry) && typeof entry[0] === "string") {
      out[j] = entry[0];
    } else if (typeof entry === "string") {
      out[j] = entry;
    }
  }
  return out;
}

async function fetchTranslateChunk(chunk, tl) {
  const params = new URLSearchParams();
  for (const item of chunk) params.append("q", item.text);
  const url = `https://clients5.google.com/translate_a/t?client=dict-chrome-ex&sl=auto&tl=${encodeURIComponent(tl)}`;
  try {
    const resp = await fetch(url, {
      method: "POST",
      headers: { "Content-Type": "application/x-www-form-urlencoded; charset=utf-8" },
      body: params.toString(),
      credentials: "omit",
    });
    if (resp.ok) {
      const data = await resp.json();
      const parsed = parseClients5Response(data, chunk.length);
      if (parsed) return parsed;
    }
  } catch {}
  return null;
}

async function translateBatchFast(texts, targetLang) {
  const tl = targetLang || "ru";
  let result = null;
  let chunks = null;
  let usedRustPlan = false;

  if (state.serverUrl) {
    try {
      const controller = typeof AbortController !== "undefined" ? new AbortController() : null;
      const timer = controller ? setTimeout(() => controller.abort(), 1500) : null;
      try {
        const resp = await fetch(`${state.serverUrl}/api/translate/plan`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            texts,
            target_lang: tl,
            max_items: 25,
            max_chars: 2400,
          }),
          signal: controller ? controller.signal : undefined,
        });
        if (resp.ok) {
          const data = await resp.json().catch(() => null);
          if (data && data.ok && Array.isArray(data.resolved) && Array.isArray(data.chunks)) {
            result = data.resolved;
            chunks = data.chunks;
            usedRustPlan = true;
          }
        }
      } finally {
        if (timer !== null) clearTimeout(timer);
      }
    } catch {
      // Transparent fallback to local JS LRU cache
    }
  }

  if (!usedRustPlan) {
    result = new Array(texts.length).fill(null);
    const miss = [];
    const missByText = new Map();
    for (let i = 0; i < texts.length; i++) {
      const hit = tCacheGet(`${tl}|${texts[i]}`);
      if (hit !== undefined) {
        result[i] = hit;
      } else if (missByText.has(texts[i])) {
        missByText.get(texts[i]).indices.push(i);
      } else {
        const entry = { indices: [i], text: texts[i] };
        missByText.set(texts[i], entry);
        miss.push(entry);
      }
    }
    if (!miss.length) return result;

    // POST не ограничен длиной GET-URL (нет HTTP 414) — пакуем до 25 сегментов / 2400 символов
    chunks = [];
    let cur = [], curLen = 0;
    for (const item of miss) {
      if (cur.length >= 25 || (cur.length > 0 && curLen + item.text.length > 2400)) {
        chunks.push(cur);
        cur = [];
        curLen = 0;
      }
      cur.push(item);
      curLen += item.text.length;
    }
    if (cur.length) chunks.push(cur);
  }

  if (!chunks || !chunks.length) return result;

  const newlyTranslated = [];
  let cursor = 0;
  async function worker() {
    while (cursor < chunks.length) {
      const chunk = chunks[cursor++];
      let parsed = await fetchTranslateChunk(chunk, tl);
      if (!parsed && chunk.length > 1) {
        // Повторная попытка с разбиением пополам, если отдельный чанк получил временный сбой/429
        await new Promise((r) => setTimeout(r, 220));
        const mid = Math.ceil(chunk.length / 2);
        const left = await fetchTranslateChunk(chunk.slice(0, mid), tl);
        const right = await fetchTranslateChunk(chunk.slice(mid), tl);
        parsed = [
          ...(left || new Array(mid).fill(null)),
          ...(right || new Array(chunk.length - mid).fill(null)),
        ];
      } else if (!parsed) {
        await new Promise((r) => setTimeout(r, 220));
        parsed = await fetchTranslateChunk(chunk, tl);
      }
      if (parsed) {
        for (let j = 0; j < chunk.length; j++) {
          const tr = parsed[j];
          if (typeof tr === "string" && tr.length > 0) {
            const item = chunk[j];
            const indices = Array.isArray(item.indices) ? item.indices : [item.idx];
            for (const idx of indices) {
              if (idx >= 0 && idx < result.length) {
                result[idx] = tr;
              }
            }
            tCacheSet(`${tl}|${item.text}`, tr);
            newlyTranslated.push([item.text, tr]);
          }
        }
      }
    }
  }

  const lanes = Math.min(4, chunks.length);
  await Promise.all(Array.from({ length: lanes }, () => worker()));

  if (usedRustPlan && newlyTranslated.length > 0 && state.serverUrl) {
    await fetch(`${state.serverUrl}/api/translate/commit`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        target_lang: tl,
        pairs: newlyTranslated,
      }),
    }).catch(() => {});
  }

  return result;
}

function isLocalVaultServerUrl(url) {
  try {
    const h = new URL(url || DEFAULT_SERVER_URL).hostname.toLowerCase();
    return h === "127.0.0.1" || h === "localhost" || h === "::1" || h === "[::1]";
  } catch {
    return /127\.0\.0\.1|localhost/i.test(String(url || ""));
  }
}

// Фоновая синхронизация работает ТОЛЬКО пока хранилище разблокировано
// (120с для локального сервера, 60с для удалённого)
let vaultSyncTimer = null;

function startVaultSyncInterval() {
  if (vaultSyncTimer !== null) return;
  if (!state.encryptionKey || !state.token) return;
  const intervalMs = isLocalVaultServerUrl(state.serverUrl) ? 120000 : 60000;
  vaultSyncTimer = setInterval(() => {
    if (!state.encryptionKey || !state.token) {
      stopVaultSyncInterval();
      return;
    }
    pullVault().catch(() => {});
  }, intervalMs);
}

function stopVaultSyncInterval() {
  if (vaultSyncTimer !== null) {
    clearInterval(vaultSyncTimer);
    vaultSyncTimer = null;
  }
}

// Мост команд от меню «трёх точек» LittleChrome (кнопка «Перевести страницу») — 0% CPU long-poll
async function startCommandSyncLoop() {
  await storageConfigLoadedPromise;
  let seq = 0;
  try {
    const initResp = await fetch(`${state.serverUrl}/api/system/command/wait`, { cache: "no-store" });
    if (initResp.ok) {
      const initCmd = await initResp.json().catch(() => null);
      if (initCmd && typeof initCmd.seq === "number") seq = initCmd.seq;
    }
  } catch {}
  while (true) {
    try {
      const resp = await fetch(`${state.serverUrl}/api/system/command/wait?seq=${seq}`, { cache: "no-store" });
      if (resp.ok) {
        const cmd = await resp.json().catch(() => null);
        if (cmd && typeof cmd.seq === "number" && cmd.seq > seq) {
          seq = cmd.seq;
          if (cmd.action === "translate_active_tab") {
            await translateActiveTab(cmd.arg);
          }
        }
      } else {
        await new Promise((r) => setTimeout(r, 3000));
      }
    } catch {
      await new Promise((r) => setTimeout(r, 3000));
    }
  }
}

const initStoragePromise = initStorage();
startCommandSyncLoop();

// ==================== МАРШРУТИЗАЦИЯ ВКЛАДОК ПОИСКА TOR ЧЕРЕЗ TOR SOCKS5 (proxyDNS: true) ====================
const torProxyState = {
  port: 9150,
  ready: false,
  lastCheckAt: 0,
  ensurePromise: null,
};

const torTabIds = new Set();
let torAutoStopTimer = null;
let broadTorProxyActive = false;

function isLocalhostHost(host) {
  return host === "127.0.0.1" || host === "localhost" || host === "::1" || host === "[::1]";
}

function isNonTorInternalUrl(url) {
  if (!url || typeof url !== "string") return false;
  const lower = url.toLowerCase();
  return (
    lower.startsWith("about:home") ||
    lower.startsWith("about:newtab") ||
    lower.startsWith("about:preferences") ||
    lower.startsWith("about:settings")
  );
}

function cancelTorAutoStop() {
  if (torAutoStopTimer != null) {
    clearTimeout(torAutoStopTimer);
    torAutoStopTimer = null;
  }
}

function syncTorBroadProxyListener() {
  if (typeof browser === "undefined" || !browser.proxy || !browser.proxy.onRequest) return;
  if (torTabIds.size > 0) {
    if (!broadTorProxyActive) {
      broadTorProxyActive = true;
      try {
        browser.proxy.onRequest.addListener(onBroadTorProxyRequest, { urls: ["<all_urls>"] });
      } catch {
        broadTorProxyActive = false;
      }
    }
  } else if (broadTorProxyActive) {
    broadTorProxyActive = false;
    try {
      browser.proxy.onRequest.removeListener(onBroadTorProxyRequest);
    } catch {}
  }
}

function addTorTab(tabId) {
  if (typeof tabId !== "number" || tabId < 0) return;
  torTabIds.add(tabId);
  cancelTorAutoStop();
  syncTorBroadProxyListener();
}

function removeTorTab(tabId) {
  if (!torTabIds.delete(tabId)) return false;
  syncTorBroadProxyListener();
  scheduleTorAutoStopIfIdle();
  return true;
}

function scheduleTorAutoStopIfIdle() {
  cancelTorAutoStop();
  if (torTabIds.size > 0) return;
  torAutoStopTimer = setTimeout(() => {
    torAutoStopTimer = null;
    if (torTabIds.size > 0) return;
    torProxyState.ready = false;
    torProxyState.lastCheckAt = 0;
    fetch(`${state.serverUrl}/api/system/tor/stop`, {
      method: "POST",
      cache: "no-store",
    }).catch(() => {});
  }, 15000);
}

async function ensureTorSocksReady() {
  const now = Date.now();
  if (torProxyState.ready && now - torProxyState.lastCheckAt < 15000) {
    return torProxyState.port;
  }
  if (torProxyState.ensurePromise) {
    return torProxyState.ensurePromise;
  }
  torProxyState.ensurePromise = (async () => {
    try {
      const resp = await fetch(`${state.serverUrl}/api/system/tor/ensure`, {
        method: "POST",
        cache: "no-store",
      });
      if (resp.ok) {
        const st = await resp.json().catch(() => null);
        if (st && st.port) torProxyState.port = Number(st.port) || 9150;
        if (st && st.ready) {
          torProxyState.ready = true;
          torProxyState.lastCheckAt = Date.now();
          return torProxyState.port;
        }
        // Ждём до 60с готовности цепочки Tor (включая автопереход obfs4 <-> snowflake (только через мосты))
        if (st && st.running) {
          for (let i = 0; i < 120; i++) {
            await new Promise((r) => setTimeout(r, 500));
            const pr = await fetch(`${state.serverUrl}/api/system/tor/status`, { cache: "no-store" });
            if (pr.ok) {
              const cur = await pr.json().catch(() => null);
              if (cur && cur.port) torProxyState.port = Number(cur.port) || 9150;
              if (cur && cur.ready) {
                torProxyState.ready = true;
                torProxyState.lastCheckAt = Date.now();
                return torProxyState.port;
              }
              if (cur && !cur.running) break;
            }
          }
        }
      }
    } catch {}
    torProxyState.ready = false;
    torProxyState.lastCheckAt = Date.now();
    return null;
  })().finally(() => {
    torProxyState.ensurePromise = null;
  });
  return torProxyState.ensurePromise;
}

if (typeof browser !== "undefined" && browser.tabs) {
  if (browser.tabs.onCreated) {
    browser.tabs.onCreated.addListener((tab) => {
      if (
        tab &&
        tab.id != null &&
        tab.openerTabId != null &&
        torTabIds.has(tab.openerTabId) &&
        !isNonTorInternalUrl(tab.url)
      ) {
        addTorTab(tab.id);
      }
    });
  }
  if (browser.tabs.onRemoved) {
    browser.tabs.onRemoved.addListener((tabId) => {
      removeTorTab(tabId);
    });
  }
  if (browser.tabs.onUpdated) {
    const onTorTabUpdated = (tabId, changeInfo) => {
      if (changeInfo && typeof changeInfo.url === "string" && torTabIds.has(tabId)) {
        if (isNonTorInternalUrl(changeInfo.url)) {
          removeTorTab(tabId);
        }
      }
    };
    try {
      browser.tabs.onUpdated.addListener(onTorTabUpdated, { properties: ["url"] });
    } catch {
      browser.tabs.onUpdated.addListener(onTorTabUpdated);
    }
  }
}

async function handleTorProxyRequest(requestInfo, isBroadListener) {
  try {
    const u = new URL(requestInfo.url);
    const host = (u.hostname || "").toLowerCase();
    const tabId = typeof requestInfo.tabId === "number" ? requestInfo.tabId : -1;
    const isOnion = host.endsWith(".onion");
    const isLocalhostTorPage =
      isLocalhostHost(host) && (u.pathname === "/tor" || u.pathname.startsWith("/tor/"));

    // Узкий постоянный слушатель уже обработал .onion и localhost /tor* — не дублируем работу!
    if (isBroadListener && (isOnion || isLocalhostTorPage)) {
      return undefined;
    }

    if (isLocalhostHost(host)) {
      if (tabId >= 0) {
        if (isLocalhostTorPage) {
          addTorTab(tabId);
        } else if (
          u.pathname === "/api/system/tor/stop" ||
          (u.pathname === "/api/system/tor/status" && u.searchParams.get("direct") === "1")
        ) {
          if (u.pathname === "/api/system/tor/stop") {
            torProxyState.ready = false;
            torProxyState.lastCheckAt = 0;
          }
          removeTorTab(tabId);
        }
      }
      return { type: "direct" };
    }

    const isTorTab = tabId >= 0 && torTabIds.has(tabId);
    if (isTorTab || isOnion) {
      if (tabId >= 0 && isOnion) {
        addTorTab(tabId);
      }
      const port = await ensureTorSocksReady();
      if (port) {
        return {
          type: "socks",
          host: "127.0.0.1",
          port,
          proxyDNS: true,
        };
      }
      if (isOnion) {
        return {
          type: "socks",
          host: "127.0.0.1",
          port: torProxyState.port,
          proxyDNS: true,
        };
      }
    }
  } catch {}
  return { type: "direct" };
}

function onNarrowTorProxyRequest(requestInfo) {
  return handleTorProxyRequest(requestInfo, false);
}

function onBroadTorProxyRequest(requestInfo) {
  return handleTorProxyRequest(requestInfo, true);
}

if (typeof browser !== "undefined" && browser.proxy && browser.proxy.onRequest) {
  // Постоянный узкий слушатель ТОЛЬКО для стартовой страницы Tor (0% накладных расходов на обычные сайты)
  // Широкий слушатель <all_urls> подключается динамически, только пока открыта хотя бы одна вкладка Tor.
  browser.proxy.onRequest.addListener(onNarrowTorProxyRequest, {
    urls: [
      "*://*.onion/*",
      "http://127.0.0.1:8765/tor*",
      "http://localhost:8765/tor*",
    ],
  });
}
