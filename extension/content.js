// ============================================================================
// LittleChrome Extension — Content Script
// Автозаполнение в стиле Chrome (Shadow DOM dropdown), генератор в полях
// нового пароля и всплывающее окно «Сохранить / Обновить пароль?».
// ============================================================================

(() => {
  if (window.__geckochromeVaultInjected) return;
  window.__geckochromeVaultInjected = true;

  let activeInput = null;
  let dropdownHost = null;
  let dropdownShadow = null;
  let bubbleHost = null;
  let lastFilledPair = null;

  // ==================== СОВМЕСТИМОЕ ЗАПОЛНЕНИЕ (React / Vue / Angular) ====================
  function setInputValue(input, value) {
    if (!input) return;
    const proto = Object.getPrototypeOf(input);
    const desc =
      Object.getOwnPropertyDescriptor(proto, "value") ||
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
    if (desc && desc.set) {
      desc.set.call(input, value);
    } else {
      input.value = value;
    }
    input.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
    input.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
  }

  function isVisible(el) {
    if (!el || el.disabled || el.readOnly) return false;
    const style = window.getComputedStyle(el);
    if (style.display === "none" || style.visibility === "hidden" || style.opacity === "0") {
      return false;
    }
    const rect = el.getBoundingClientRect();
    return rect.width > 10 && rect.height > 10;
  }

  function isUsernameInput(el) {
    if (!el || el.tagName !== "INPUT") return false;
    const type = (el.type || "text").toLowerCase();
    if (!["text", "email", "tel", "username"].includes(type)) return false;
    const ac = (el.getAttribute("autocomplete") || "").toLowerCase();
    if (ac.includes("username") || ac === "email") return true;
    const hint = `${el.name || ""} ${el.id || ""} ${el.placeholder || ""} ${el.getAttribute("aria-label") || ""}`.toLowerCase();
    return /(user|login|email|mail|phone|account|логин|почт|телефон|аккаунт)/i.test(hint);
  }

  function isPasswordInput(el) {
    return el && el.tagName === "INPUT" && (el.type || "").toLowerCase() === "password";
  }

  function isNewPasswordInput(el) {
    if (!isPasswordInput(el)) return false;
    const ac = (el.getAttribute("autocomplete") || "").toLowerCase();
    if (ac.includes("new-password")) return true;
    const scope = el.form || el.closest("form") || document;
    const pwInputs = Array.from(scope.querySelectorAll('input[type="password"]')).filter(isVisible);
    if (pwInputs.length >= 2) return true;
    const hint = `${el.name || ""} ${el.id || ""} ${el.placeholder || ""}`.toLowerCase();
    return /(new|register|signup|create|confirm|repeat|новый|придумайте)/i.test(hint);
  }

  function findFormPair(targetInput) {
    const scope = targetInput.form || targetInput.closest("form") || document;
    const allInputs = Array.from(scope.querySelectorAll("input")).filter(isVisible);
    const pwInputs = allInputs.filter(isPasswordInput);

    let passwordEl = isPasswordInput(targetInput) ? targetInput : pwInputs[0] || null;
    let usernameEl = isUsernameInput(targetInput) ? targetInput : null;

    if (!usernameEl && passwordEl) {
      const idx = allInputs.indexOf(passwordEl);
      for (let i = idx - 1; i >= 0; i--) {
        const cand = allInputs[i];
        const t = (cand.type || "text").toLowerCase();
        if (["email", "text", "tel"].includes(t)) {
          usernameEl = cand;
          break;
        }
      }
    }

    return { usernameEl, passwordEl, pwInputs };
  }

  let dropdownPositionListenersBound = false;
  const onDropdownReposition = () => positionDropdown(activeInput);

  function bindDropdownPositionListeners() {
    if (dropdownPositionListenersBound) return;
    dropdownPositionListenersBound = true;
    window.addEventListener("scroll", onDropdownReposition, true);
    window.addEventListener("resize", onDropdownReposition);
  }

  function unbindDropdownPositionListeners() {
    if (!dropdownPositionListenersBound) return;
    dropdownPositionListenersBound = false;
    window.removeEventListener("scroll", onDropdownReposition, true);
    window.removeEventListener("resize", onDropdownReposition);
  }

  // ==================== DROPDOWN АВТОЗАПОЛНЕНИЯ (CHROME STYLE, CLOSED SHADOW DOM) ====================
  function removeDropdown() {
    unbindDropdownPositionListeners();
    if (dropdownHost) {
      dropdownHost.remove();
      dropdownHost = null;
      dropdownShadow = null;
    }
  }

  function positionDropdown(input) {
    if (!dropdownHost || !input) return;
    const rect = input.getBoundingClientRect();
    const width = Math.max(270, Math.min(380, rect.width));
    const left = Math.max(8, Math.min(window.innerWidth - width - 8, rect.left));
    const top = rect.bottom + 4;
    dropdownHost.style.left = `${left}px`;
    dropdownHost.style.top = `${top}px`;
    dropdownHost.style.width = `${width}px`;
  }

  function showDropdown(input, { unlocked, items, isNewPw }) {
    removeDropdown();
    if (!unlocked && !isNewPw) {
      // Показываем компактную подсказку разблокировки только в полях пароля/логина
      if (!isPasswordInput(input) && !isUsernameInput(input)) return;
    }
    if (unlocked && items.length === 0 && !isNewPw) return;

    activeInput = input;
    dropdownHost = document.createElement("div");
    dropdownHost.style.cssText =
      "position:fixed;z-index:2147483647;font-family:'Segoe UI',Roboto,system-ui,sans-serif;";
    positionDropdown(input);

    dropdownShadow = dropdownHost.attachShadow({ mode: "closed" });
    const style = document.createElement("style");
    style.textContent = `
      :host { all: initial; }
      .box {
        background: #ffffff;
        color: #1f1f1f;
        border: 1px solid #dadce0;
        border-radius: 12px;
        box-shadow: 0 6px 20px rgba(32, 33, 36, 0.24);
        overflow: hidden;
        font-family: "Segoe UI", Roboto, system-ui, sans-serif;
        font-size: 13px;
      }
      @media (prefers-color-scheme: dark) {
        .box { background: #292a2d; color: #e8eaed; border-color: #3c4043; box-shadow: 0 8px 24px rgba(0,0,0,0.55); }
        .row:hover { background: #35363a; }
        .sub { color: #9aa0a6; }
        .footer { border-color: #3c4043; color: #8ab4f8; }
      }
      .row {
        display: flex;
        align-items: center;
        gap: 10px;
        padding: 9px 12px;
        cursor: pointer;
        user-select: none;
      }
      .row:hover { background: #edf2fa; }
      .ic {
        width: 24px; height: 24px; border-radius: 50%;
        background: #e8f0fe; color: #1a73e8;
        display: flex; align-items: center; justify-content: center;
        font-size: 13px; flex-shrink: 0;
      }
      .meta { min-width: 0; flex: 1; }
      .main { font-weight: 500; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
      .sub { font-size: 11.5px; color: #5f6368; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
      .footer {
        border-top: 1px solid #e8eaed;
        padding: 7px 12px;
        font-size: 11.5px;
        color: #1a73e8;
        display: flex;
        align-items: center;
        justify-content: space-between;
        cursor: pointer;
      }
      .footer:hover { background: rgba(26, 115, 232, 0.08); }
    `;

    const box = document.createElement("div");
    box.className = "box";

    if (!unlocked) {
      const row = document.createElement("div");
      row.className = "row";
      row.innerHTML = `<div class="ic">🔒</div><div class="meta"><div class="main">LittleChrome Vault заблокирован</div><div class="sub">Нажмите иконку ключа на панели браузера</div></div>`;
      row.addEventListener("mousedown", (e) => {
        e.preventDefault();
        removeDropdown();
      });
      box.appendChild(row);
    } else {
      for (const item of items.slice(0, 6)) {
        const row = document.createElement("div");
        row.className = "row";

        const ic = document.createElement("div");
        ic.className = "ic";
        ic.textContent = "🔑";

        const meta = document.createElement("div");
        meta.className = "meta";

        const main = document.createElement("div");
        main.className = "main";
        main.textContent = item.username || "(без логина)";

        const sub = document.createElement("div");
        sub.className = "sub";
        sub.textContent = `••••••••  ·  ${item.name || item.url}`;

        meta.append(main, sub);
        row.append(ic, meta);

        row.addEventListener("mousedown", (e) => {
          e.preventDefault();
          fillCredentials(input, item);
          removeDropdown();
        });
        box.appendChild(row);
      }

      if (isNewPw) {
        const genRow = document.createElement("div");
        genRow.className = "row";
        genRow.innerHTML = `<div class="ic">✨</div><div class="meta"><div class="main">Предложить надёжный пароль</div><div class="sub">Сгенерировать и подставить (18 символов)</div></div>`;
        genRow.addEventListener("mousedown", async (e) => {
          e.preventDefault();
          const resp = await browser.runtime.sendMessage({
            type: "GENERATE_PASSWORD",
            length: 18,
          });
          if (resp && resp.password) {
            const { pwInputs } = findFormPair(input);
            for (const pwEl of pwInputs.length ? pwInputs : [input]) {
              setInputValue(pwEl, resp.password);
            }
          }
          removeDropdown();
        });
        box.appendChild(genRow);
      }

      const footer = document.createElement("div");
      footer.className = "footer";
      footer.textContent = "Управление паролями ↗";
      footer.addEventListener("mousedown", (e) => {
        e.preventDefault();
        browser.runtime.sendMessage({ type: "OPEN_WEB_VAULT" });
        removeDropdown();
      });
      box.appendChild(footer);
    }

    dropdownShadow.append(style, box);
    document.documentElement.appendChild(dropdownHost);
    bindDropdownPositionListeners();
  }

  function fillCredentials(targetInput, item) {
    const { usernameEl, passwordEl } = findFormPair(targetInput);
    if (usernameEl && item.username) {
      setInputValue(usernameEl, item.username);
    }
    if (passwordEl && item.password) {
      setInputValue(passwordEl, item.password);
    } else if (!passwordEl && targetInput && isUsernameInput(targetInput) && item.username) {
      setInputValue(targetInput, item.username);
    }
    lastFilledPair = { username: item.username, password: item.password };
  }

  // ==================== ВСПЛЫВАШКА «СОХРАНИТЬ / ОБНОВИТЬ ПАРОЛЬ?» (CHROME BUBBLE) ====================
  function removeBubble() {
    if (bubbleHost) {
      bubbleHost.remove();
      bubbleHost = null;
    }
  }

  function showSaveBubble(pending) {
    if (!pending || window.top !== window) return;
    removeBubble();

    bubbleHost = document.createElement("div");
    bubbleHost.style.cssText =
      "position:fixed;top:14px;right:16px;z-index:2147483647;width:340px;";
    const shadow = bubbleHost.attachShadow({ mode: "closed" });

    const style = document.createElement("style");
    style.textContent = `
      :host { all: initial; }
      .card {
        background: #ffffff;
        color: #1f1f1f;
        border: 1px solid #dadce0;
        border-radius: 16px;
        box-shadow: 0 8px 28px rgba(32, 33, 36, 0.28);
        padding: 16px 18px;
        font-family: "Segoe UI", Roboto, system-ui, sans-serif;
        font-size: 13.5px;
        animation: slideIn 180ms ease-out;
      }
      @keyframes slideIn {
        from { opacity: 0; transform: translateY(-8px); }
        to { opacity: 1; transform: translateY(0); }
      }
      @media (prefers-color-scheme: dark) {
        .card { background: #292a2d; color: #e8eaed; border-color: #3c4043; }
        input { background: #202124 !important; color: #e8eaed !important; border-color: #3c4043 !important; }
        .btn-sec { color: #8ab4f8 !important; border-color: #3c4043 !important; }
        .sub { color: #9aa0a6 !important; }
      }
      .head { display: flex; align-items: center; gap: 10px; margin-bottom: 12px; }
      .title { font-size: 15px; font-weight: 600; flex: 1; }
      .close { background: none; border: none; color: #5f6368; font-size: 16px; cursor: pointer; padding: 2px 6px; border-radius: 50%; }
      .close:hover { background: rgba(128,128,128,0.16); }
      .sub { font-size: 12px; color: #5f6368; margin-bottom: 10px; }
      .field { margin-bottom: 10px; }
      .field label { display: block; font-size: 11.5px; color: #5f6368; margin-bottom: 4px; }
      .pw-wrap { display: flex; gap: 6px; }
      input {
        width: 100%; box-sizing: border-box;
        padding: 8px 10px; border: 1px solid #dadce0; border-radius: 8px;
        font-size: 13px; background: #f8f9fa; color: #1f1f1f; outline: none;
      }
      input:focus { border-color: #1a73e8; }
      .eye {
        border: 1px solid #dadce0; background: transparent; border-radius: 8px;
        padding: 0 9px; cursor: pointer; font-size: 13px; color: inherit;
      }
      .actions { display: flex; justify-content: flex-end; gap: 8px; margin-top: 14px; }
      .btn-pri {
        background: #1a73e8; color: #fff; border: none; border-radius: 9999px;
        padding: 8px 18px; font-size: 13px; font-weight: 500; cursor: pointer;
      }
      .btn-pri:hover { background: #1765cc; }
      .btn-sec {
        background: transparent; color: #1a73e8; border: 1px solid #dadce0;
        border-radius: 9999px; padding: 7px 14px; font-size: 13px; cursor: pointer;
      }
      .btn-sec:hover { background: rgba(26, 115, 232, 0.08); }
    `;

    const card = document.createElement("div");
    card.className = "card";

    const isUpdate = pending.action === "update";
    card.innerHTML = `
      <div class="head">
        <svg viewBox="0 0 48 48" width="22" height="22">
          <circle cx="17" cy="24" r="10" fill="none" stroke="#4285F4" stroke-width="5"/>
          <path d="M27 24h16" stroke="#34A853" stroke-width="5" stroke-linecap="round"/>
          <path d="M37 24v7" stroke="#FBBC05" stroke-width="5" stroke-linecap="round"/>
          <path d="M43 24v5" stroke="#EA4335" stroke-width="5" stroke-linecap="round"/>
        </svg>
        <div class="title">${isUpdate ? "Обновить пароль?" : "Сохранить пароль?"}</div>
        <button class="close" id="gc-close" title="Закрыть">✕</button>
      </div>
      <div class="sub" id="gc-host"></div>
      <div class="field">
        <label>Имя пользователя</label>
        <input id="gc-user" type="text" />
      </div>
      <div class="field">
        <label>Пароль</label>
        <div class="pw-wrap">
          <input id="gc-pass" type="password" />
          <button class="eye" id="gc-eye" type="button" title="Показать">👁</button>
        </div>
      </div>
      <div class="actions">
        <button class="btn-sec" id="gc-never" type="button">Никогда</button>
        <button class="btn-pri" id="gc-save" type="button">${isUpdate ? "Обновить" : "Сохранить"}</button>
      </div>
    `;

    shadow.append(style, card);
    shadow.getElementById("gc-host").textContent = pending.host || pending.url;
    const userInput = shadow.getElementById("gc-user");
    const passInput = shadow.getElementById("gc-pass");
    userInput.value = pending.username || "";
    passInput.value = pending.password || "";

    shadow.getElementById("gc-eye").addEventListener("click", () => {
      passInput.type = passInput.type === "password" ? "text" : "password";
    });

    shadow.getElementById("gc-close").addEventListener("click", () => {
      browser.runtime.sendMessage({ type: "DISMISS_PENDING_SAVE" });
      removeBubble();
    });

    shadow.getElementById("gc-never").addEventListener("click", () => {
      browser.runtime.sendMessage({
        type: "DISMISS_PENDING_SAVE",
        neverSaveHost: pending.host,
      });
      removeBubble();
    });

    shadow.getElementById("gc-save").addEventListener("click", async () => {
      const saveBtn = shadow.getElementById("gc-save");
      saveBtn.disabled = true;
      saveBtn.textContent = "Сохранение...";
      await browser.runtime.sendMessage({
        type: "COMMIT_PENDING_SAVE",
        payload: {
          ...pending,
          username: userInput.value.trim(),
          password: passInput.value,
        },
      });
      removeBubble();
    });

    document.documentElement.appendChild(bubbleHost);
  }

  // ==================== ОБРАБОТЧИКИ ФОРМ И СОБЫТИЙ ====================
  async function handleInputFocus(ev) {
    const el = ev.target;
    if (!el || el.tagName !== "INPUT" || !isVisible(el)) return;
    if (!isPasswordInput(el) && !isUsernameInput(el)) return;

    try {
      const res = await browser.runtime.sendMessage({
        type: "GET_MATCHES_FOR_URL",
        url: window.location.href,
      });
      if (!res || res.isVaultPage) return;
      showDropdown(el, {
        unlocked: res.unlocked,
        items: res.items || [],
        isNewPw: isNewPasswordInput(el),
      });
    } catch {
      // background unavailable
    }
  }

  function tryCaptureFromScope(scope) {
    const root = scope || document;
    const pwInputs = root.querySelectorAll('input[type="password"]');
    if (!pwInputs || pwInputs.length === 0) return;
    let pwEl = null;
    for (let i = 0; i < pwInputs.length; i++) {
      if (pwInputs[i].value && pwInputs[i].value.length > 0) {
        pwEl = pwInputs[i];
        break;
      }
    }
    if (!pwEl) return;

    const { usernameEl } = findFormPair(pwEl);
    const username = usernameEl ? usernameEl.value.trim() : "";
    const password = pwEl.value;

    if (
      lastFilledPair &&
      lastFilledPair.username === username &&
      lastFilledPair.password === password
    ) {
      return;
    }

    browser.runtime
      .sendMessage({
        type: "CAPTURE_CREDENTIALS",
        url: window.location.href,
        title: document.title,
        username,
        password,
      })
      .then((res) => {
        // Для SPA без перезагрузки страницы показываем пузырь с небольшой задержкой
        if (res && res.pending) {
          setTimeout(() => {
            showSaveBubble(res.pending);
          }, 450);
        }
      })
      .catch(() => {});
  }

  document.addEventListener("focusin", handleInputFocus, true);

  document.addEventListener(
    "change",
    (ev) => {
      const el = ev.target;
      if (isUsernameInput(el) && el.value.trim()) {
        browser.runtime
          .sendMessage({
            type: "RECORD_USERNAME",
            origin: window.location.origin,
            username: el.value.trim(),
          })
          .catch(() => {});
      }
    },
    true
  );

  document.addEventListener(
    "submit",
    (ev) => {
      tryCaptureFromScope(ev.target);
    },
    true
  );

  // Для SPA-форм с кнопкой входа без стандартного submit
  document.addEventListener(
    "click",
    (ev) => {
      const btn = ev.target && ev.target.closest
        ? ev.target.closest('button, input[type="submit"], [role="button"]')
        : null;
      if (btn) {
        const scope = btn.form || btn.closest("form") || document;
        if (scope.querySelector('input[type="password"]')) {
          tryCaptureFromScope(scope);
        }
      }
      if (dropdownHost && ev.target !== activeInput) {
        removeDropdown();
      }
    },
    true
  );

  document.addEventListener("keydown", (ev) => {
    if (ev.key === "Escape") removeDropdown();
  });

  // Приём команд автозаполнения и отложенного сохранения пароля из background/popup
  browser.runtime.onMessage.addListener((msg) => {
    if (msg.type === "SHOW_PENDING_SAVE" && msg.pending) {
      if (window.top === window) {
        showSaveBubble(msg.pending);
      }
      return Promise.resolve({ ok: true });
    }
    if (msg.type === "FILL_CREDENTIALS" && msg.item) {
      const pw = Array.from(document.querySelectorAll('input[type="password"]')).find(isVisible);
      const user = Array.from(document.querySelectorAll("input")).find(
        (i) => isVisible(i) && isUsernameInput(i)
      );
      const anchor = pw || user;
      if (anchor) {
        fillCredentials(anchor, msg.item);
        return Promise.resolve({ ok: true });
      }
      return Promise.resolve({ ok: false });
    }
    return undefined;
  });

  // Мост синхронизации с веб-сайтом Vault: если пользователь изменил пароли на сайте -> сразу синхронизируем расширение!
  window.addEventListener("message", (ev) => {
    if (
      ev.source === window &&
      ev.data &&
      (ev.data.source === "littlechrome-vault-web" || ev.data.source === "geckochrome-vault-web") &&
      ev.data.type === "VAULT_UPDATED"
    ) {
      browser.runtime.sendMessage({ type: "SYNC_NOW" }).catch(() => {});
    }
  });
})();
