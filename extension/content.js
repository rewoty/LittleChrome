// ============================================================================
// LittleChrome Extension — Content Script
// Автозаполнение в стиле Chrome (Shadow DOM dropdown), генератор в полях
// нового пароля и всплывающее окно «Сохранить / Обновить пароль?».
// ============================================================================

(() => {
  const proto = window.location && window.location.protocol;
  if (proto === "about:" || proto === "chrome:" || proto === "moz-extension:") {
    return;
  }
  const isTopFrame = window.top === window;
  if (!isTopFrame && (window.innerWidth < 10 || window.innerHeight < 10)) {
    return;
  }
  if (window.__geckochromeVaultInjected) return;
  window.__geckochromeVaultInjected = true;

  let activeInput = null;
  let dropdownHost = null;
  let dropdownShadow = null;
  let bubbleHost = null;
  let lastFilledPair = null;
  const isLocalVaultOrigin =
    window.location.hostname === "127.0.0.1" ||
    window.location.hostname === "localhost";
  let hasPasswordField = false;
  let fullListenersAttached = false;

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

  function getDeepActiveElement(root = document) {
    let active = root ? root.activeElement : null;
    while (active && active.shadowRoot && active.shadowRoot.activeElement) {
      active = active.shadowRoot.activeElement;
    }
    return active;
  }

  function isVisible(el) {
    if (!el || el.disabled || el.readOnly) return false;
    const style = window.getComputedStyle(el);
    if (style.display === "none" || style.visibility === "hidden" || style.opacity === "0") {
      return false;
    }
    const rect = el.getBoundingClientRect();
    return rect.width >= 10 && rect.height >= 10;
  }

  const NON_AUTH_INPUT_RE =
    /(?:^|[^a-zа-яё0-9])(?:search|query|subscribe|newsletter|comment|reply|coupon|promo|feedback|message|subject)(?:$|[^a-zа-яё0-9])|(?:поиск|подпис|комментар|отзыв|промокод)/i;
  const AUTH_CONTEXT_RE =
    /(auth|login|log-in|log_in|signin|sign-in|sign_in|account|accounts|passport|sso|oauth|session|id\.|вход|авториз)/i;
  const USERNAME_HINT_RE =
    /(user|login|email|mail|phone|account|identifier|логин|почт|телефон|аккаунт)/i;
  const IGNORED_CAPTURE_BTN_RE =
    /(?:^|[^a-zа-яё0-9])(?:show|hide|eye|toggle|reveal|cancel|back|close)(?:$|[^a-zа-яё0-9])|(?:показ|скрыт|назад|отмен)/i;

  function splitCamelCase(str) {
    return String(str || "").replace(/([a-z])([A-Z])/g, "$1 $2");
  }

  function isIgnoredCaptureButton(btn) {
    if (!btn) return true;
    const rawMeta = [
      btn.getAttribute && btn.getAttribute("aria-label"),
      btn.getAttribute && btn.getAttribute("title"),
      typeof btn.className === "string" ? btn.className : "",
      btn.id || "",
      btn.name || "",
      (btn.textContent || "").trim().slice(0, 60),
    ]
      .filter(Boolean)
      .join(" ");
    return IGNORED_CAPTURE_BTN_RE.test(splitCamelCase(rawMeta));
  }

  function isUsernameInput(el) {
    if (!el || el.tagName !== "INPUT") return false;
    const type = (el.type || "text").toLowerCase();
    if (!["text", "email", "tel", "username"].includes(type)) return false;

    const ac = (el.getAttribute("autocomplete") || "").toLowerCase();
    const hasStrongAuthAc = /\b(username|webauthn)\b/i.test(ac);
    const hasEmailAc = /\bemail\b/i.test(ac);
    const hasAuthAc = hasStrongAuthAc || hasEmailAc;

    const idLow = (el.id || "").toLowerCase();
    const nameLow = (el.name || "").toLowerCase();
    const isKnownAuthId =
      idLow === "identifierid" ||
      nameLow === "identifier" ||
      idLow === "login_field" ||
      nameLow === "loginfmt";

    const form = el.form || (el.closest ? el.closest("form") : null);
    const formHasPw = Boolean(form && form.querySelector('input[type="password"]'));
    const formMeta = form
      ? splitCamelCase(`${form.id || ""} ${form.name || ""} ${form.action || ""} ${typeof form.className === "string" ? form.className : ""}`).toLowerCase()
      : "";
    const urlMeta = `${window.location.hostname || ""} ${window.location.pathname || ""}`.toLowerCase();
    const hasAuthUrlOrForm = AUTH_CONTEXT_RE.test(urlMeta) || AUTH_CONTEXT_RE.test(formMeta);

    const hint = splitCamelCase(
      `${nameLow} ${idLow} ${el.placeholder || ""} ${el.getAttribute("aria-label") || ""}`
    ).toLowerCase();
    const looksLikeUsernameHint = USERNAME_HINT_RE.test(hint);

    // Отсекаем рассылки, поиск, комментарии и промо-поля вне явного контекста входа
    if (!formHasPw && !hasStrongAuthAc && !isKnownAuthId) {
      if (NON_AUTH_INPUT_RE.test(hint) || NON_AUTH_INPUT_RE.test(formMeta)) {
        return false;
      }
    }

    if (isKnownAuthId || hasStrongAuthAc) return true;
    if (formHasPw && (looksLikeUsernameHint || type === "email" || hasAuthAc)) return true;
    if (hasAuthUrlOrForm && (looksLikeUsernameHint || type === "email" || hasAuthAc)) return true;
    if (hasEmailAc && !NON_AUTH_INPUT_RE.test(hint) && !NON_AUTH_INPUT_RE.test(formMeta)) return true;
    return false;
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

  const OVERLAY_TAG = "lc-vault-overlay";
  const BASE_OVERLAY_HOST_STYLES = [
    ["all", "initial"],
    ["position", "fixed"],
    ["inset", "auto"],
    ["margin", "0"],
    ["padding", "0"],
    ["border", "none"],
    ["background", "transparent"],
    ["overflow", "visible"],
    ["z-index", "2147483647"],
    ["pointer-events", "auto"],
    ["opacity", "1"],
    ["visibility", "visible"],
    ["transform", "none"],
    ["clip-path", "none"],
    ["filter", "none"],
    ["display", "block"],
    ["box-sizing", "border-box"],
    ["width", "auto"],
    ["height", "auto"],
    ["min-width", "0"],
    ["min-height", "0"],
    ["max-width", "none"],
    ["max-height", "none"],
  ];

  let overlayObserver = null;
  let overlayGuardsBound = false;
  let overlayUpdateDepth = 0;
  let overlayReconcileTimer = null;
  let pendingForcePromote = false;
  let lastReconcileAt = 0;

  function isOwnOverlayNode(node) {
    if (!node) return false;
    if (node === dropdownHost || node === bubbleHost) return true;
    return node.nodeType === 1 && !!node.tagName && node.tagName.toLowerCase() === OVERLAY_TAG;
  }

  function runInternalOverlayUpdate(fn) {
    overlayUpdateDepth++;
    try {
      return fn();
    } finally {
      overlayUpdateDepth--;
      if (overlayUpdateDepth === 0 && overlayObserver) {
        try {
          overlayObserver.takeRecords();
        } catch {
          // ignore
        }
      }
    }
  }

  function isPopoverOpen(host) {
    if (!host || !host.isConnected) return false;
    try {
      return host.matches(":popover-open");
    } catch {
      return false;
    }
  }

  function isRenderableDialog(dlg) {
    if (!dlg || !dlg.isConnected) return false;
    const style = window.getComputedStyle(dlg);
    return style.display !== "none" && style.visibility !== "hidden";
  }

  function findClosestOpenDialog(el) {
    let cur = el;
    while (cur) {
      if (cur.nodeType === 1 && typeof cur.closest === "function") {
        const dlg = cur.closest("dialog[open]");
        if (dlg && isRenderableDialog(dlg)) return dlg;
      }
      const root = typeof cur.getRootNode === "function" ? cur.getRootNode() : null;
      if (root && root.host && root !== document) {
        cur = root.host;
      } else {
        break;
      }
    }
    return null;
  }

  function findTopmostOpenDialog() {
    try {
      const modals = document.querySelectorAll("dialog:modal");
      for (let i = modals.length - 1; i >= 0; i--) {
        if (isRenderableDialog(modals[i])) return modals[i];
      }
    } catch {
      // :modal selector unsupported
    }
    const openDialogs = document.querySelectorAll("dialog[open]");
    for (let i = openDialogs.length - 1; i >= 0; i--) {
      if (isRenderableDialog(openDialogs[i])) return openDialogs[i];
    }
    return null;
  }

  function getFullscreenMountTarget() {
    const fs = document.fullscreenElement;
    if (!fs || !fs.isConnected) return null;
    const tag = (fs.tagName || "").toUpperCase();
    if (["VIDEO", "AUDIO", "IMG", "IFRAME", "CANVAS", "EMBED", "OBJECT"].includes(tag)) {
      return null;
    }
    return fs;
  }

  function getOverlayMountTarget(anchorInput) {
    if (anchorInput) {
      const dlg = findClosestOpenDialog(anchorInput);
      if (dlg) return dlg;
    } else {
      const topDlg = findTopmostOpenDialog();
      if (topDlg) return topDlg;
    }
    return getFullscreenMountTarget() || document.documentElement || document.body;
  }

  function createOverlayHost() {
    const host = document.createElement(OVERLAY_TAG);
    host.setAttribute("popover", "manual");
    return host;
  }

  function applyOverlayHostStyle(host, extraProps) {
    if (!host) return;
    runInternalOverlayUpdate(() => {
      for (const [prop, value] of BASE_OVERLAY_HOST_STYLES) {
        host.style.setProperty(prop, value, "important");
      }
      if (extraProps) {
        for (const [prop, value] of Object.entries(extraProps)) {
          if (value !== undefined && value !== null) {
            host.style.setProperty(prop, String(value), "important");
          }
        }
      }
    });
  }

  function promoteToTopLayer(host) {
    if (!host || !host.isConnected) return;
    if (typeof host.showPopover !== "function") return;
    runInternalOverlayUpdate(() => {
      try {
        try {
          if (host.matches(":popover-open")) {
            host.hidePopover();
          }
        } catch {
          // Proceed directly to showPopover if :popover-open / hidePopover throws
        }
        host.showPopover();
      } catch {
        // Fallback: fixed positioning + max z-index remains active
      }
    });
  }

  function cleanupOverlayHost(host) {
    if (!host) return;
    runInternalOverlayUpdate(() => {
      if (typeof host.hidePopover === "function") {
        try {
          host.hidePopover();
        } catch {
          // Already hidden or not in top layer
        }
      }
      host.remove();
    });
  }

  function mountAndPromoteOverlay(host, anchorInput, forcePromote = true) {
    if (!host) return;
    const target = getOverlayMountTarget(anchorInput);
    if (!target) return;

    let moved = false;
    runInternalOverlayUpdate(() => {
      if (host.parentNode !== target) {
        if (typeof host.hidePopover === "function" && isPopoverOpen(host)) {
          try {
            host.hidePopover();
          } catch {
            // ignore
          }
        }
        target.appendChild(host);
        moved = true;
      } else if (typeof host.showPopover !== "function" && target.lastElementChild !== host) {
        target.appendChild(host);
        moved = true;
      }
    });

    const shouldPromote = moved || forcePromote || !isPopoverOpen(host);
    if (shouldPromote) {
      if (
        !moved &&
        host === bubbleHost &&
        document.activeElement === bubbleHost &&
        isPopoverOpen(host)
      ) {
        return;
      }
      promoteToTopLayer(host);
    }
  }

  function reconcileActiveOverlays(forcePromote = false) {
    if (bubbleHost) {
      mountAndPromoteOverlay(bubbleHost, null, forcePromote);
    }
    if (dropdownHost) {
      if (!activeInput || !activeInput.isConnected || !isVisible(activeInput)) {
        hideDropdown();
      } else {
        mountAndPromoteOverlay(dropdownHost, activeInput, forcePromote);
        positionDropdown(activeInput);
      }
    }
  }

  function scheduleOverlayReconcile(forcePromote = false) {
    if (!dropdownHost && !bubbleHost) return;
    if (forcePromote) pendingForcePromote = true;
    if (overlayReconcileTimer !== null) return;

    const minInterval = 60;
    const elapsed = Date.now() - lastReconcileAt;
    const delay = elapsed >= minInterval ? 0 : minInterval - elapsed;

    overlayReconcileTimer = window.setTimeout(() => {
      overlayReconcileTimer = null;
      const shouldForce = pendingForcePromote;
      pendingForcePromote = false;
      lastReconcileAt = Date.now();
      reconcileActiveOverlays(shouldForce);
    }, delay);
  }

  function nodeMayAffectLayering(node) {
    if (!node || node.nodeType !== 1 || isOwnOverlayNode(node)) return false;
    const tag = (node.tagName || "").toUpperCase();
    if (tag === "DIALOG") return true;
    if (typeof node.hasAttribute === "function" && node.hasAttribute("popover")) return true;
    if (typeof node.querySelector === "function" && node.querySelector("dialog[open], [popover]")) {
      return true;
    }
    const parent = node.parentNode;
    return (
      parent === document.documentElement ||
      parent === document.body ||
      (dropdownHost && parent === dropdownHost.parentNode) ||
      (bubbleHost && parent === bubbleHost.parentNode)
    );
  }

  function handleOverlayMutations(mutations) {
    if (overlayUpdateDepth > 0 || (!dropdownHost && !bubbleHost)) return;

    let needsReconcile = false;
    let forcePromote = false;

    for (const m of mutations) {
      if (isOwnOverlayNode(m.target)) continue;

      if (m.type === "childList") {
        if (
          (dropdownHost && !dropdownHost.isConnected) ||
          (bubbleHost && !bubbleHost.isConnected)
        ) {
          needsReconcile = true;
          forcePromote = true;
          break;
        }
        for (const added of m.addedNodes) {
          if (nodeMayAffectLayering(added)) {
            needsReconcile = true;
            const tag = (added.tagName || "").toUpperCase();
            if (
              tag === "DIALOG" ||
              (typeof added.hasAttribute === "function" && added.hasAttribute("popover")) ||
              (typeof added.querySelector === "function" &&
                added.querySelector("dialog[open], [popover]"))
            ) {
              forcePromote = true;
              break;
            }
          }
        }
      } else if (m.type === "attributes") {
        const target = m.target;
        if (
          (m.attributeName === "open" && target.tagName && target.tagName.toUpperCase() === "DIALOG") ||
          m.attributeName === "popover"
        ) {
          needsReconcile = true;
          forcePromote = true;
        }
      }

      if (needsReconcile && forcePromote) break;
    }

    if (needsReconcile) {
      scheduleOverlayReconcile(forcePromote);
    }
  }

  function onExternalTopLayerToggle(ev) {
    if (overlayUpdateDepth > 0 || isOwnOverlayNode(ev.target)) return;
    if (ev.newState === "open") {
      scheduleOverlayReconcile(true);
    }
  }

  function onFullscreenChange() {
    scheduleOverlayReconcile(true);
  }

  function syncOverlayGuards() {
    const hasOverlay = Boolean(dropdownHost || bubbleHost);
    if (hasOverlay && !overlayGuardsBound) {
      overlayGuardsBound = true;
      document.addEventListener("toggle", onExternalTopLayerToggle, true);
      document.addEventListener("fullscreenchange", onFullscreenChange, true);
      if (typeof MutationObserver === "function" && document.documentElement) {
        overlayObserver = new MutationObserver(handleOverlayMutations);
        overlayObserver.observe(document.documentElement, {
          childList: true,
          subtree: true,
          attributes: true,
          attributeFilter: ["open", "popover"],
        });
      }
    } else if (!hasOverlay && overlayGuardsBound) {
      overlayGuardsBound = false;
      document.removeEventListener("toggle", onExternalTopLayerToggle, true);
      document.removeEventListener("fullscreenchange", onFullscreenChange, true);
      if (overlayObserver) {
        overlayObserver.disconnect();
        overlayObserver = null;
      }
      if (overlayReconcileTimer !== null) {
        window.clearTimeout(overlayReconcileTimer);
        overlayReconcileTimer = null;
      }
      pendingForcePromote = false;
    }
  }

  let dropdownPositionListenersBound = false;
  let dropdownSettleRaf = null;
  let dropdownResizeObserver = null;
  let blurCloseTimer = null;
  let pointerDownInDropdown = false;
  const onDropdownReposition = () => positionDropdown(activeInput);
  const onGlobalPointerRelease = () => {
    pointerDownInDropdown = false;
  };

  function stopDropdownSettleTracker() {
    if (dropdownSettleRaf !== null) {
      window.cancelAnimationFrame(dropdownSettleRaf);
      dropdownSettleRaf = null;
    }
  }

  function startDropdownSettleTracker(input) {
    stopDropdownSettleTracker();
    let remainingFrames = 8;
    const tick = () => {
      dropdownSettleRaf = null;
      if (!dropdownHost || activeInput !== input) return;
      positionDropdown(input);
      if (remainingFrames > 0 && dropdownHost && activeInput === input) {
        remainingFrames--;
        dropdownSettleRaf = window.requestAnimationFrame(tick);
      }
    };
    dropdownSettleRaf = window.requestAnimationFrame(tick);
  }

  function attachDropdownResizeObserver(input) {
    if (dropdownResizeObserver) {
      try { dropdownResizeObserver.disconnect(); } catch {}
      dropdownResizeObserver = null;
    }
    if (typeof ResizeObserver !== "function" || !input) return;
    try {
      dropdownResizeObserver = new ResizeObserver(() => {
        if (dropdownHost && activeInput === input) {
          positionDropdown(input);
        }
      });
      dropdownResizeObserver.observe(input);
    } catch {
      dropdownResizeObserver = null;
    }
  }

  function bindDropdownPositionListeners() {
    if (dropdownPositionListenersBound) return;
    dropdownPositionListenersBound = true;
    window.addEventListener("scroll", onDropdownReposition, true);
    window.addEventListener("resize", onDropdownReposition);
    window.addEventListener("pointerup", onGlobalPointerRelease, true);
    window.addEventListener("mouseup", onGlobalPointerRelease, true);
    if (window.visualViewport) {
      window.visualViewport.addEventListener("resize", onDropdownReposition);
      window.visualViewport.addEventListener("scroll", onDropdownReposition);
    }
  }

  function unbindDropdownPositionListeners() {
    if (!dropdownPositionListenersBound) return;
    dropdownPositionListenersBound = false;
    window.removeEventListener("scroll", onDropdownReposition, true);
    window.removeEventListener("resize", onDropdownReposition);
    window.removeEventListener("pointerup", onGlobalPointerRelease, true);
    window.removeEventListener("mouseup", onGlobalPointerRelease, true);
    if (window.visualViewport) {
      window.visualViewport.removeEventListener("resize", onDropdownReposition);
      window.visualViewport.removeEventListener("scroll", onDropdownReposition);
    }
  }

  // ==================== DROPDOWN АВТОЗАПОЛНЕНИЯ (CHROME STYLE, CLOSED SHADOW DOM) ====================
  function closeDropdown() {
    if (blurCloseTimer !== null) {
      window.clearTimeout(blurCloseTimer);
      blurCloseTimer = null;
    }
    pointerDownInDropdown = false;
    stopDropdownSettleTracker();
    if (dropdownResizeObserver) {
      try { dropdownResizeObserver.disconnect(); } catch {}
      dropdownResizeObserver = null;
    }
    unbindDropdownPositionListeners();
    if (dropdownHost) {
      const host = dropdownHost;
      dropdownHost = null;
      dropdownShadow = null;
      activeInput = null;
      cleanupOverlayHost(host);
    } else {
      activeInput = null;
    }
    syncOverlayGuards();
  }
  const hideDropdown = closeDropdown;

  function positionDropdown(input) {
    if (!dropdownHost || !input) return;
    if (!input.isConnected || !isVisible(input)) {
      closeDropdown();
      return;
    }

    const vv = window.visualViewport;
    const vpLeft = vv ? vv.offsetLeft : 0;
    const vpTop = vv ? vv.offsetTop : 0;
    const vw = vv ? vv.width : (window.innerWidth || document.documentElement.clientWidth || 0);
    const vh = vv ? vv.height : (window.innerHeight || document.documentElement.clientHeight || 0);

    const rect = input.getBoundingClientRect();
    if (
      rect.width < 10 ||
      rect.height < 10 ||
      (vh > 0 && (rect.bottom <= vpTop || rect.top >= vpTop + vh)) ||
      (vw > 0 && (rect.right <= vpLeft || rect.left >= vpLeft + vw))
    ) {
      closeDropdown();
      return;
    }

    const desiredTarget = getOverlayMountTarget(input);
    if (desiredTarget && dropdownHost.parentNode !== desiredTarget) {
      mountAndPromoteOverlay(dropdownHost, input, true);
    } else if (typeof dropdownHost.showPopover === "function" && !isPopoverOpen(dropdownHost)) {
      promoteToTopLayer(dropdownHost);
    }

    const baseWidth = Math.max(270, Math.min(380, rect.width));
    const width = vw > 0 ? Math.min(Math.max(200, vw - 16), baseWidth) : baseWidth;

    runInternalOverlayUpdate(() => {
      dropdownHost.style.setProperty("width", `${Math.round(width)}px`, "important");
    });

    const measuredH = dropdownHost.getBoundingClientRect().height;
    const menuH = measuredH > 0 ? measuredH : 220;

    const minLeft = vpLeft + 8;
    const maxLeft = Math.max(minLeft, vpLeft + vw - width - 8);
    const left = Math.max(minLeft, Math.min(maxLeft, rect.left));

    let top = rect.bottom + 4;
    if (vh > 0 && rect.bottom + 4 + menuH > vpTop + vh && rect.top - vpTop > menuH + 8) {
      top = Math.max(vpTop + 8, rect.top - menuH - 4);
    }

    runInternalOverlayUpdate(() => {
      dropdownHost.style.setProperty("left", `${Math.round(left)}px`, "important");
      dropdownHost.style.setProperty("top", `${Math.round(top)}px`, "important");
    });
  }

  function showDropdown(input, { unlocked, items, isNewPw, hasDomainHint = false }) {
    if (!unlocked && !isNewPw) {
      // При заблокированном Vault не спамим подсказкой на обычных полях:
      // показываем ТОЛЬКО на поле пароля или на подтверждённом поле логина для известного домена.
      if (!isPasswordInput(input) && !(hasDomainHint && isUsernameInput(input))) {
        closeDropdown();
        return;
      }
    }
    if (unlocked && items.length === 0 && !isNewPw) {
      closeDropdown();
      return;
    }
    closeDropdown();

    activeInput = input;
    dropdownHost = createOverlayHost();
    applyOverlayHostStyle(dropdownHost);

    dropdownShadow = dropdownHost.attachShadow({ mode: "closed" });
    const style = document.createElement("style");
    style.textContent = `
      :host {
        all: initial;
        display: block;
        box-sizing: border-box;
        margin: 0;
        padding: 0;
        border: none;
        background: transparent;
        overflow: visible;
        direction: ltr;
      }
      :host::backdrop {
        display: none !important;
        background: transparent !important;
        backdrop-filter: none !important;
        pointer-events: none !important;
      }
      .box {
        box-sizing: border-box;
        width: 100%;
        background: #ffffff;
        color: #1f1f1f;
        border: 1px solid #dadce0;
        border-radius: 12px;
        box-shadow: 0 6px 20px rgba(32, 33, 36, 0.24);
        overflow: hidden;
        font-family: "Segoe UI", Roboto, system-ui, sans-serif;
        font-size: 13px;
        line-height: 1.35;
        text-align: left;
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
    box.addEventListener("mousedown", (e) => {
      pointerDownInDropdown = true;
      e.preventDefault();
      e.stopPropagation();
    });
    box.addEventListener("pointerdown", (e) => {
      pointerDownInDropdown = true;
      e.stopPropagation();
    });
    for (const evtName of ["mouseup", "pointerup", "pointercancel"]) {
      box.addEventListener(evtName, (e) => {
        pointerDownInDropdown = false;
        e.stopPropagation();
      });
    }
    box.addEventListener("click", (e) => {
      e.stopPropagation();
    });

    if (!unlocked) {
      const row = document.createElement("div");
      row.className = "row";
      row.innerHTML = `<div class="ic">🔒</div><div class="meta"><div class="main">LittleChrome Vault заблокирован</div><div class="sub">Нажмите иконку ключа на панели браузера</div></div>`;
      row.addEventListener("mousedown", (e) => {
        e.preventDefault();
        hideDropdown();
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
          hideDropdown();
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
          hideDropdown();
        });
        box.appendChild(genRow);
      }

      const footer = document.createElement("div");
      footer.className = "footer";
      footer.textContent = "Управление паролями ↗";
      footer.addEventListener("mousedown", (e) => {
        e.preventDefault();
        browser.runtime.sendMessage({ type: "OPEN_WEB_VAULT" });
        hideDropdown();
      });
      box.appendChild(footer);
    }

    dropdownShadow.append(style, box);
    mountAndPromoteOverlay(dropdownHost, input, true);
    positionDropdown(input);
    if (!dropdownHost) return;
    bindDropdownPositionListeners();
    attachDropdownResizeObserver(input);
    startDropdownSettleTracker(input);
    syncOverlayGuards();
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
  function hideSaveBubble() {
    if (bubbleHost) {
      const host = bubbleHost;
      bubbleHost = null;
      cleanupOverlayHost(host);
    }
    syncOverlayGuards();
  }

  function showSaveBubble(pending) {
    if (!pending || window.top !== window) return;
    hideSaveBubble();

    bubbleHost = createOverlayHost();
    applyOverlayHostStyle(bubbleHost, {
      top: "14px",
      right: "16px",
      width: "340px",
      "max-width": "calc(100vw - 32px)",
    });
    const shadow = bubbleHost.attachShadow({ mode: "closed" });

    const style = document.createElement("style");
    style.textContent = `
      :host {
        all: initial;
        display: block;
        box-sizing: border-box;
        margin: 0;
        padding: 0;
        border: none;
        background: transparent;
        overflow: visible;
        direction: ltr;
      }
      :host::backdrop {
        display: none !important;
        background: transparent !important;
        backdrop-filter: none !important;
        pointer-events: none !important;
      }
      .card {
        box-sizing: border-box;
        width: 100%;
        background: #ffffff;
        color: #1f1f1f;
        border: 1px solid #dadce0;
        border-radius: 16px;
        box-shadow: 0 8px 28px rgba(32, 33, 36, 0.28);
        padding: 16px 18px;
        font-family: "Segoe UI", Roboto, system-ui, sans-serif;
        font-size: 13.5px;
        line-height: 1.35;
        text-align: left;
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
    for (const evtName of [
      "mousedown",
      "mouseup",
      "pointerdown",
      "pointerup",
      "click",
      "keydown",
      "keyup",
      "input",
      "change",
    ]) {
      card.addEventListener(evtName, (e) => {
        e.stopPropagation();
      });
    }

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
      hideSaveBubble();
    });

    shadow.getElementById("gc-never").addEventListener("click", () => {
      browser.runtime.sendMessage({
        type: "DISMISS_PENDING_SAVE",
        neverSaveHost: pending.host,
      });
      hideSaveBubble();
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
      hideSaveBubble();
    });

    mountAndPromoteOverlay(bubbleHost, null, true);
    syncOverlayGuards();
  }

  // ==================== ОБРАБОТЧИКИ ФОРМ И СОБЫТИЙ ====================
  async function handleInputFocus(ev) {
    const el = ev.target;
    if (!el || el.tagName !== "INPUT") return;
    if (isOwnOverlayNode(el)) return;
    const t = (el.type || "text").toLowerCase();
    if (!["password", "text", "email", "tel", "username"].includes(t)) return;
    const isPw = t === "password";
    if (!isPw && !isUsernameInput(el)) return;
    if (!isVisible(el)) return;
    hasPasswordField =
      isPw || hasPasswordField || Boolean(document.querySelector('input[type="password"]'));
    ensureFullListenersAttached();

    if (blurCloseTimer !== null) {
      window.clearTimeout(blurCloseTimer);
      blurCloseTimer = null;
    }

    // Не пересоздаём и не дёргаем popover повторно, если dropdown уже открыт для этого же поля
    if (dropdownHost && activeInput === el && isPopoverOpen(dropdownHost)) {
      positionDropdown(el);
      return;
    }

    try {
      const res = await browser.runtime.sendMessage({
        type: "GET_MATCHES_FOR_URL",
        url: window.location.href,
      });
      if (!res || res.isVaultPage) return;
      if (!el.isConnected || !isVisible(el) || getDeepActiveElement() !== el) return;
      if (dropdownHost && activeInput === el && isPopoverOpen(dropdownHost)) {
        positionDropdown(el);
        return;
      }
      showDropdown(el, {
        unlocked: res.unlocked,
        items: res.items || [],
        isNewPw: isNewPasswordInput(el),
        hasDomainHint: Boolean(res.hasDomainHint),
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

  function handleFocusOut(ev) {
    if (!dropdownHost || !activeInput) return;
    if (ev.target !== activeInput) return;
    const prevInput = activeInput;
    if (blurCloseTimer !== null) {
      window.clearTimeout(blurCloseTimer);
    }
    blurCloseTimer = window.setTimeout(() => {
      blurCloseTimer = null;
      if (!dropdownHost || activeInput !== prevInput) return;
      if (pointerDownInDropdown) return;
      const deepActive = getDeepActiveElement();
      if (deepActive !== prevInput && deepActive !== dropdownHost) {
        closeDropdown();
      }
    }, 120);
  }

  function handleWindowBlur() {
    if (dropdownHost) closeDropdown();
  }

  function handleInputChange(ev) {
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
  }

  function handleFormSubmit(ev) {
    const scope =
      ev.target && typeof ev.target.querySelector === "function" ? ev.target : document;
    const hasPw =
      isPasswordInput(ev.target) || Boolean(scope.querySelector('input[type="password"]'));
    if (!hasPw) return;
    hasPasswordField = true;
    ensureFullListenersAttached();
    tryCaptureFromScope(ev.target);
  }

  // Для SPA-форм с кнопкой входа без стандартного submit
  function handleDocumentClick(ev) {
    if (!hasPasswordField && !dropdownHost) return;
    if (isOwnOverlayNode(ev.target)) return;
    if (hasPasswordField) {
      const btn = ev.target && ev.target.closest
        ? ev.target.closest('button, input[type="submit"], [role="button"]')
        : null;
      if (btn && !isIgnoredCaptureButton(btn)) {
        const form = btn.form || (btn.closest ? btn.closest("form") : null);
        if (form) {
          if (form.querySelector('input[type="password"]')) {
            tryCaptureFromScope(form);
          }
        } else if (document.querySelector('input[type="password"]')) {
          tryCaptureFromScope(document);
        }
      }
    }
    if (dropdownHost) {
      if (ev.target === activeInput) {
        reconcileActiveOverlays(false);
      } else {
        closeDropdown();
      }
    }
  }

  function handleDocumentKeydown(ev) {
    if (ev.key === "Escape") hideDropdown();
  }

  // Мост синхронизации с веб-сайтом Vault: если пользователь изменил пароли на сайте -> сразу синхронизируем расширение!
  function handleVaultWebMessage(ev) {
    if (
      ev.source === window &&
      ev.data &&
      (ev.data.source === "littlechrome-vault-web" || ev.data.source === "geckochrome-vault-web") &&
      ev.data.type === "VAULT_UPDATED"
    ) {
      browser.runtime.sendMessage({ type: "SYNC_NOW" }).catch(() => {});
    }
  }

  function ensureFullListenersAttached() {
    if (fullListenersAttached) return;
    fullListenersAttached = true;
    document.addEventListener("focusout", handleFocusOut, true);
    window.addEventListener("blur", handleWindowBlur);
    document.addEventListener("change", handleInputChange, true);
    document.addEventListener("click", handleDocumentClick, true);
    document.addEventListener("keydown", handleDocumentKeydown);
  }

  if (isLocalVaultOrigin) {
    window.addEventListener("message", handleVaultWebMessage);
  }

  document.addEventListener("focusin", handleInputFocus, true);
  document.addEventListener("submit", handleFormSubmit, true);

  if (isTopFrame) {
    const activeEl = getDeepActiveElement();
    if (
      activeEl &&
      activeEl.tagName === "INPUT" &&
      (isPasswordInput(activeEl) || isUsernameInput(activeEl)) &&
      isVisible(activeEl)
    ) {
      hasPasswordField =
        isPasswordInput(activeEl) || Boolean(document.querySelector('input[type="password"]'));
      ensureFullListenersAttached();
      handleInputFocus({ target: activeEl });
    }
  }

  // Приём команд автозаполнения и отложенного сохранения пароля из background/popup
  browser.runtime.onMessage.addListener((msg) => {
    if (msg.type === "SHOW_PENDING_SAVE" && msg.pending) {
      if (window.top === window) {
        ensureFullListenersAttached();
        showSaveBubble(msg.pending);
      }
      return Promise.resolve({ ok: true });
    }
    if (msg.type === "FILL_CREDENTIALS" && msg.item) {
      ensureFullListenersAttached();
      const pw = Array.from(document.querySelectorAll('input[type="password"]')).find(isVisible);
      if (pw) hasPasswordField = true;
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
})();
