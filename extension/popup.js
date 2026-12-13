// ============================================================================
// GeckoChrome Extension — Popup UI Controller
// ============================================================================

(() => {
  const $ = (id) => document.getElementById(id);
  let isRegister = false;
  let activeTab = null;

  function showToast(text) {
    const t = $("gen-toast");
    t.textContent = text;
    t.classList.remove("hidden");
    setTimeout(() => t.classList.add("hidden"), 2500);
  }

  function setAuthTab(reg) {
    isRegister = reg;
    $("p-tab-login").classList.toggle("active", !reg);
    $("p-tab-reg").classList.toggle("active", reg);
    $("p-submit").textContent = reg ? "Создать хранилище" : "Разблокировать";
    $("p-error").classList.add("hidden");
  }

  function renderItemRow(item, allowFill) {
    const card = document.createElement("div");
    card.className = "item-card";

    const info = document.createElement("div");
    info.className = "item-info";

    const name = document.createElement("div");
    name.className = "item-name";
    name.textContent = item.name || item.url || "Сайт";

    const user = document.createElement("div");
    user.className = "item-user";
    user.textContent = item.username || "(без логина)";

    info.append(name, user);

    if (allowFill && activeTab) {
      info.title = "Нажмите для автозаполнения на странице";
      info.addEventListener("click", async () => {
        await browser.tabs
          .sendMessage(activeTab.id, { type: "FILL_CREDENTIALS", item })
          .catch(() => {});
        window.close();
      });
    }

    const btnCopyU = document.createElement("button");
    btnCopyU.className = "mini-btn";
    btnCopyU.textContent = "Логин";
    btnCopyU.addEventListener("click", () => {
      navigator.clipboard.writeText(item.username || "");
      showToast("Логин скопирован");
    });

    const btnCopyP = document.createElement("button");
    btnCopyP.className = "mini-btn";
    btnCopyP.textContent = "Пароль";
    btnCopyP.addEventListener("click", () => {
      navigator.clipboard.writeText(item.password || "");
      showToast("Пароль скопирован");
    });

    card.append(info, btnCopyU, btnCopyP);
    return card;
  }

  async function refreshVaultView(status) {
    $("login-view").classList.add("hidden");
    $("vault-view").classList.remove("hidden");
    $("p-user-info").textContent = `${status.email} (${status.count})`;

    const tabs = await browser.tabs.query({ active: true, currentWindow: true });
    activeTab = tabs[0] || null;

    const siteList = $("site-list");
    siteList.innerHTML = "";

    if (activeTab && activeTab.url) {
      const res = await browser.runtime.sendMessage({
        type: "GET_MATCHES_FOR_URL",
        url: activeTab.url,
      });
      const items = (res && res.items) || [];
      if (items.length === 0) {
        siteList.innerHTML = `<div class="empty-msg">Для этой страницы нет сохранённых паролей</div>`;
      } else {
        for (const it of items) {
          siteList.appendChild(renderItemRow(it, true));
        }
      }
    }
  }

  async function initGoogleCard() {
    const g = await browser.runtime.sendMessage({ type: "GET_GOOGLE_STATUS" }).catch(() => ({ signedIn: false }));
    const statusEl = $("google-status");
    const btn = $("btn-google-login");
    const links = $("google-links");

    if (g && g.signedIn) {
      statusEl.textContent = "● Вы вошли в Google";
      statusEl.classList.add("ok");
      btn.textContent = "Сменить";
      links.classList.remove("hidden");
    } else {
      statusEl.textContent = "Не выполнен вход";
      statusEl.classList.remove("ok");
      btn.textContent = "Войти";
      links.classList.add("hidden");
    }
  }

  async function initBlockerBar() {
    const st = await browser.runtime
      .sendMessage({ type: "GET_BLOCKER_STATS" })
      .catch(() => ({ enabled: true, blockedTotal: 0 }));
    const lbl = $("blocker-label");
    const tog = $("blocker-toggle");
    if (tog) tog.checked = Boolean(st.enabled);
    if (lbl) {
      lbl.textContent = st.enabled
        ? `🛡️ Трекеры заблокированы: ${st.blockedTotal}`
        : "🛡️ Блокировщик трекеров выкл.";
    }
  }

  $("blocker-toggle")?.addEventListener("change", async (e) => {
    const st = await browser.runtime.sendMessage({
      type: "SET_BLOCKER_ENABLED",
      enabled: e.target.checked,
    });
    const lbl = $("blocker-label");
    if (lbl && st) {
      lbl.textContent = st.enabled
        ? `🛡️ Трекеры заблокированы: ${st.blockedTotal}`
        : "🛡️ Блокировщик трекеров выкл.";
    }
  });

  async function init() {
    initGoogleCard();
    initBlockerBar();
    const status = await browser.runtime.sendMessage({ type: "GET_STATUS" });
    $("p-server").value = status.serverUrl || "http://127.0.0.1:8765";
    if (status.email) $("p-email").value = status.email;

    if (status.unlocked) {
      await refreshVaultView(status);
    } else {
      $("login-view").classList.remove("hidden");
      $("vault-view").classList.add("hidden");
    }
  }

  $("btn-google-login").addEventListener("click", async () => {
    await browser.runtime.sendMessage({
      type: "OPEN_URL",
      url: "https://accounts.google.com/",
    });
    window.close();
  });

  document.querySelectorAll(".g-chip").forEach((chip) => {
    chip.addEventListener("click", async () => {
      await browser.runtime.sendMessage({
        type: "OPEN_URL",
        url: chip.dataset.url,
      });
      window.close();
    });
  });

  $("p-tab-login").addEventListener("click", () => setAuthTab(false));
  $("p-tab-reg").addEventListener("click", () => setAuthTab(true));

  $("p-auth-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const errEl = $("p-error");
    errEl.classList.add("hidden");
    const btn = $("p-submit");
    btn.disabled = true;
    const prev = btn.textContent;
    btn.textContent = "Расшифровка...";

    const res = await browser.runtime.sendMessage({
      type: isRegister ? "REGISTER" : "LOGIN",
      email: $("p-email").value.trim(),
      password: $("p-password").value,
      serverUrl: $("p-server").value.trim(),
    });

    btn.disabled = false;
    btn.textContent = prev;

    if (!res || !res.ok) {
      errEl.textContent = (res && res.error) || "Ошибка входа";
      errEl.classList.remove("hidden");
      return;
    }

    $("p-password").value = "";
    await refreshVaultView(res.status);
  });

  $("p-search").addEventListener("input", async (e) => {
    const q = e.target.value.trim();
    if (!q) {
      $("site-section").classList.remove("hidden");
      $("all-section").classList.add("hidden");
      return;
    }
    $("site-section").classList.add("hidden");
    $("all-section").classList.remove("hidden");

    const res = await browser.runtime.sendMessage({
      type: "SEARCH_ITEMS",
      query: q,
    });
    const list = $("all-list");
    list.innerHTML = "";
    const items = (res && res.items) || [];
    if (items.length === 0) {
      list.innerHTML = `<div class="empty-msg">Ничего не найдено</div>`;
    } else {
      for (const it of items) {
        list.appendChild(renderItemRow(it, true));
      }
    }
  });

  $("btn-gen").addEventListener("click", async () => {
    const res = await browser.runtime.sendMessage({
      type: "GENERATE_PASSWORD",
      length: 18,
    });
    if (res && res.password) {
      await navigator.clipboard.writeText(res.password);
      showToast(`Скопирован: ${res.password}`);
    }
  });

  $("btn-sync").addEventListener("click", async () => {
    const res = await browser.runtime.sendMessage({ type: "SYNC_NOW" });
    if (res && res.ok) {
      await refreshVaultView(res.status);
      showToast("Синхронизировано!");
    } else {
      showToast("Ошибка синхронизации");
    }
  });

  $("btn-lock").addEventListener("click", async () => {
    await browser.runtime.sendMessage({ type: "LOCK" });
    $("vault-view").classList.add("hidden");
    $("login-view").classList.remove("hidden");
  });

  $("btn-open-web").addEventListener("click", async () => {
    await browser.runtime.sendMessage({ type: "OPEN_WEB_VAULT" });
    window.close();
  });

  // Быстрый переводчик страниц (Google-speed)
  (() => {
    const tToggle = $("translate-toggle");
    const tLang = $("translate-lang");
    const tBtn = $("btn-translate-now");
    if (!tToggle || !tLang) return;

    browser.runtime.sendMessage({ type: "GET_TRANSLATE_CONFIG" }).then((cfg) => {
      if (!cfg) return;
      tToggle.checked = cfg.autoTranslate !== false;
      if (cfg.targetLang) tLang.value = cfg.targetLang;
    }).catch(() => {});

    const saveTranslate = () => {
      browser.runtime.sendMessage({
        type: "SET_TRANSLATE_CONFIG",
        autoTranslate: Boolean(tToggle.checked),
        targetLang: tLang.value || "ru",
      }).catch(() => {});
    };

    tToggle.addEventListener("change", saveTranslate);
    tLang.addEventListener("change", saveTranslate);
    if (tBtn) {
      tBtn.addEventListener("click", async () => {
        await browser.runtime.sendMessage({
          type: "TRANSLATE_ACTIVE_TAB",
          targetLang: tLang.value || "ru",
        }).catch(() => {});
        window.close();
      });
    }
  })();

  // Тема всего браузера и кастомизация цвета адресной строки через локальный vault-server
  (() => {
    const THEME_API = "http://127.0.0.1:8765/api/system/theme";
    const themeBox = $("theme-box");
    const pickBg = $("pick-bg");
    const pickBorder = $("pick-border");
    const browserThemeSel = $("select-browser-theme");
    const resetBtn = $("btn-reset-theme");
    const savedHint = $("theme-saved");
    if (!themeBox || !pickBg || !pickBorder) return;

    const contrastTextForHex = (hex) => {
      if (!hex || hex.length !== 7 || !hex.startsWith("#")) return "";
      const r = parseInt(hex.slice(1, 3), 16);
      const g = parseInt(hex.slice(3, 5), 16);
      const b = parseInt(hex.slice(5, 7), 16);
      return (0.299 * r + 0.587 * g + 0.114 * b) / 255 > 0.58 ? "#1f1f1f" : "#e8eaed";
    };

    let hintTimer = null;
    const postThemePatch = async (patch) => {
      try {
        const resp = await fetch(THEME_API, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(patch),
        });
        if (resp.ok && savedHint) {
          savedHint.textContent = "Применено ✓";
          clearTimeout(hintTimer);
          hintTimer = setTimeout(() => {
            savedHint.textContent = "";
          }, 1500);
        }
      } catch {
        if (savedHint) savedHint.textContent = "Нет связи";
      }
    };

    const applyTheme = (bg, border) =>
      postThemePatch({
        urlbar_bg: bg || "",
        urlbar_border: border || "",
        urlbar_text: bg ? contrastTextForHex(bg) : "",
      });

    themeBox.addEventListener("toggle", async () => {
      if (!themeBox.open) return;
      try {
        const resp = await fetch(THEME_API);
        if (!resp.ok) return;
        const t = await resp.json();
        if (t.urlbar_bg) pickBg.value = t.urlbar_bg;
        if (t.urlbar_border) pickBorder.value = t.urlbar_border;
        if (browserThemeSel) browserThemeSel.value = t.browser_theme || "system";
      } catch {}
    });

    if (browserThemeSel) {
      browserThemeSel.addEventListener("change", () => {
        postThemePatch({ browser_theme: browserThemeSel.value || "system" });
      });
    }

    themeBox.querySelectorAll(".swatch").forEach((sw) => {
      sw.addEventListener("click", () => {
        const bg = sw.dataset.bg || "";
        const border = sw.dataset.border || "";
        if (bg) pickBg.value = bg;
        if (border) pickBorder.value = border;
        applyTheme(bg, border);
      });
    });

    pickBg.addEventListener("input", () => applyTheme(pickBg.value, pickBorder.value));
    pickBorder.addEventListener("input", () => applyTheme(pickBg.value, pickBorder.value));
    if (resetBtn) {
      resetBtn.addEventListener("click", () => {
        if (browserThemeSel) browserThemeSel.value = "system";
        postThemePatch({ urlbar_bg: "", urlbar_border: "", urlbar_text: "", browser_theme: "system" });
      });
    }
  })();

  init();
})();
