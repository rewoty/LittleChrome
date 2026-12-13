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
};

async function initStorage() {
  const saved = await browser.storage.local.get(["serverUrl", "email", "token"]);
  if (saved.serverUrl) state.serverUrl = saved.serverUrl.replace(/\/+$/, "");
  if (saved.email) state.email = saved.email;
  if (saved.token) state.token = saved.token;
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
    const decrypted = await VaultCrypto.decryptVault(
      state.encryptionKey,
      res.data.iv,
      res.data.ciphertext
    );
    state.version = res.data.version;
    state.vault = decrypted;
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
    state.vault = VaultCrypto.mergeVaults(state.vault, remote);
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
    const { encryptionKey, authHash } = await VaultCrypto.deriveKeys(normEmail, password);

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

function setTabBadgeIfChanged(tabId, text, color) {
  const prev = tabBadgeCache.get(tabId);
  if (prev === text) return;
  tabBadgeCache.set(tabId, text);
  if (text && color) {
    browser.browserAction.setBadgeBackgroundColor({ tabId, color }).catch(() => {});
  }
  browser.browserAction.setBadgeText({ tabId, text }).catch(() => {});
}

function updateBadgeForTab(tabId, url) {
  if (!tabId) return;
  if (!state.encryptionKey || !state.token) {
    setTabBadgeIfChanged(tabId, "", null);
    return;
  }
  if (!url || !/^https?:\/\//i.test(url) || VaultDomain.isVaultServerUrl(url, state.serverUrl)) {
    setTabBadgeIfChanged(tabId, "", null);
    return;
  }
  const matches = VaultDomain.matchItems(state.vault.items, url);
  if (matches.length > 0) {
    setTabBadgeIfChanged(tabId, String(matches.length), "#1a73e8");
  } else {
    setTabBadgeIfChanged(tabId, "", null);
  }
}

async function updateAllTabBadges() {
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

browser.tabs.onUpdated.addListener((tabId, changeInfo, tab) => {
  if (changeInfo.url || changeInfo.status === "complete") {
    updateBadgeForTab(tabId, tab.url);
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
});

browser.tabs.onRemoved.addListener((tabId) => {
  state.pendingSaves.delete(tabId);
  tabBadgeCache.delete(tabId);
});

browser.runtime.onMessage.addListener((msg, sender) => {
  const tabId = sender.tab ? sender.tab.id : null;

  switch (msg.type) {
    case "GET_STATUS":
      return Promise.resolve(getPublicStatus());

    case "LOGIN":
      return handleLogin({ ...msg, isRegister: false });

    case "REGISTER":
      return handleLogin({ ...msg, isRegister: true });

    case "LOCK":
      state.encryptionKey = null;
      state.vault = { schema: 1, items: [], neverSave: [] };
      stopVaultSyncInterval();
      updateAllTabBadges();
      return Promise.resolve({ ok: true, status: getPublicStatus() });

    case "LOGOUT":
      return (async () => {
        if (state.token) {
          await apiFetch("/api/auth/logout", { method: "POST" }).catch(() => {});
        }
        state.token = null;
        state.encryptionKey = null;
        state.vault = { schema: 1, items: [], neverSave: [] };
        stopVaultSyncInterval();
        await browser.storage.local.remove(["token", "cachedVault"]);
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
      const unlocked = Boolean(state.encryptionKey && state.token);
      const items = unlocked ? VaultDomain.matchItems(state.vault.items, url) : [];
      return Promise.resolve({ isVaultPage: false, unlocked, items });
    }

    case "SEARCH_ITEMS": {
      if (!state.encryptionKey || !state.token) {
        return Promise.resolve({ items: [] });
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
      return Promise.resolve({ items: filtered });
    }

    case "RECORD_USERNAME": {
      const origin = msg.origin;
      const username = String(msg.username || "").trim();
      if (origin && username) {
        state.recentUsernames.set(origin, { username, ts: Date.now() });
      }
      return Promise.resolve({ ok: true });
    }

    case "CAPTURE_CREDENTIALS":
      return Promise.resolve(handleCaptureCredentials(msg, sender));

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
      return Promise.resolve({
        password: VaultCrypto.generatePassword(msg.length || 18),
      });

    case "OPEN_WEB_VAULT":
      return browser.tabs.create({ url: state.serverUrl }).then(() => ({ ok: true }));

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
        if (typeof msg.autoTranslate === "boolean") translateConfig.autoTranslate = msg.autoTranslate;
        if (typeof msg.targetLang === "string" && msg.targetLang) translateConfig.targetLang = msg.targetLang;
        await browser.storage.local.set({ translateConfig });
        return { ...translateConfig };
      })();

    case "TRANSLATE_BATCH":
      return translateBatchFast(msg.texts || [], msg.targetLang || translateConfig.targetLang)
        .then((translated) => ({ translated }));

    case "TRANSLATE_ACTIVE_TAB":
      return (async () => {
        const tabs = await browser.tabs.query({ active: true, currentWindow: true });
        if (tabs[0] && tabs[0].id != null) {
          await browser.tabs.sendMessage(tabs[0].id, {
            type: "LC_TRANSLATE_NOW",
            targetLang: msg.targetLang || translateConfig.targetLang,
          }).catch(() => {});
        }
        return { ok: true };
      })();

    default:
      return undefined;
  }
});

// ==================== БЫСТРЫЙ ПЕРЕВОДЧИК СТРАНИЦ (GOOGLE-SPEED BATCH + LRU) ====================
const TRANSLATE_CACHE_MAX = 4000;
const translateCache = new Map();
const translateConfig = { autoTranslate: true, targetLang: "ru" };

browser.storage.local.get("translateConfig").then((res) => {
  if (res && res.translateConfig) {
    if (typeof res.translateConfig.autoTranslate === "boolean") {
      translateConfig.autoTranslate = res.translateConfig.autoTranslate;
    }
    if (res.translateConfig.targetLang) {
      translateConfig.targetLang = res.translateConfig.targetLang;
    }
  }
}).catch(() => {});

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

async function translateBatchFast(texts, targetLang) {
  const tl = targetLang || "ru";
  const result = new Array(texts.length);
  const miss = [];
  for (let i = 0; i < texts.length; i++) {
    const hit = tCacheGet(`${tl}|${texts[i]}`);
    if (hit !== undefined) result[i] = hit;
    else miss.push({ idx: i, text: texts[i] });
  }
  if (!miss.length) return result;

  const chunks = [];
  let cur = [], curLen = 0;
  for (const item of miss) {
    if (cur.length >= 28 || (cur.length > 0 && curLen + item.text.length > 1800)) {
      chunks.push(cur); cur = []; curLen = 0;
    }
    cur.push(item); curLen += item.text.length;
  }
  if (cur.length) chunks.push(cur);

  let cursor = 0;
  async function worker() {
    while (cursor < chunks.length) {
      const chunk = chunks[cursor++];
      const params = new URLSearchParams();
      params.set("client", "dict-chrome-ex");
      params.set("sl", "auto");
      params.set("tl", tl);
      for (const item of chunk) params.append("q", item.text);
      try {
        const resp = await fetch(`https://clients5.google.com/translate_a/t?${params.toString()}`, {
          method: "GET",
          credentials: "omit",
        });
        if (!resp.ok) continue;
        const data = await resp.json();
        if (Array.isArray(data)) {
          for (let j = 0; j < chunk.length; j++) {
            const entry = data[j];
            const tr = Array.isArray(entry) ? entry[0] : (typeof entry === "string" ? entry : null);
            if (tr) {
              result[chunk[j].idx] = tr;
              tCacheSet(`${tl}|${chunk[j].text}`, tr);
            }
          }
        }
      } catch {}
    }
  }
  const lanes = Math.min(4, chunks.length);
  await Promise.all(Array.from({ length: lanes }, () => worker()));
  for (let i = 0; i < result.length; i++) {
    if (result[i] === undefined) result[i] = texts[i];
  }
  return result;
}

// Фоновая синхронизация каждые 30 секунд работает ТОЛЬКО пока хранилище разблокировано
let vaultSyncTimer = null;

function startVaultSyncInterval() {
  if (vaultSyncTimer !== null) return;
  if (!state.encryptionKey || !state.token) return;
  vaultSyncTimer = setInterval(() => {
    if (!state.encryptionKey || !state.token) {
      stopVaultSyncInterval();
      return;
    }
    pullVault().catch(() => {});
  }, 30000);
}

function stopVaultSyncInterval() {
  if (vaultSyncTimer !== null) {
    clearInterval(vaultSyncTimer);
    vaultSyncTimer = null;
  }
}

initStorage();
LiteBlocker.init();
