document.getElementById("search-form").addEventListener("submit", (e) => {
  const val = document.getElementById("q").value.trim();
  if (!val) {
    e.preventDefault();
    return;
  }
  if (/^https?:\/\//i.test(val) || (/^[\w-]+(\.[\w-]+)+(\/.*)?$/.test(val) && !val.includes(" "))) {
    e.preventDefault();
    window.location.href = /^https?:\/\//i.test(val) ? val : `https://${val}`;
  }
});

// ==================== КАСТОМИЗАЦИЯ ЦВЕТА АДРЕСНОЙ СТРОКИ ====================
(() => {
  const API = "http://127.0.0.1:8765/api/system/theme";
  const btn = document.getElementById("btn-customize");
  const pop = document.getElementById("theme-popover");
  const closeBtn = document.getElementById("pop-close");
  const pickBg = document.getElementById("pick-bg");
  const pickBorder = document.getElementById("pick-border");
  const resetBtn = document.getElementById("btn-reset-theme");
  const savedHint = document.getElementById("theme-saved");

  function contrastTextForHex(hex) {
    if (!hex || hex.length !== 7 || !hex.startsWith("#")) return "";
    const r = parseInt(hex.slice(1, 3), 16);
    const g = parseInt(hex.slice(3, 5), 16);
    const b = parseInt(hex.slice(5, 7), 16);
    const lum = (0.299 * r + 0.587 * g + 0.114 * b) / 255;
    return lum > 0.58 ? "#1f1f1f" : "#e8eaed";
  }

  let saveTimer = null;
  async function applyTheme(bg, border) {
    const text = bg ? contrastTextForHex(bg) : "";
    try {
      const resp = await fetch(API, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          urlbar_bg: bg || "",
          urlbar_border: border || "",
          urlbar_text: text,
        }),
      });
      if (resp.ok) {
        savedHint.textContent = "Применено ✓";
        clearTimeout(saveTimer);
        saveTimer = setTimeout(() => {
          savedHint.textContent = "";
        }, 1600);
      }
    } catch {
      savedHint.textContent = "Нет связи с сервером";
    }
  }

  async function loadCurrentTheme() {
    try {
      const resp = await fetch(API);
      if (!resp.ok) return;
      const t = await resp.json();
      if (t.urlbar_bg) pickBg.value = t.urlbar_bg;
      if (t.urlbar_border) pickBorder.value = t.urlbar_border;
    } catch {}
  }

  btn.addEventListener("click", () => {
    pop.classList.toggle("hidden");
    if (!pop.classList.contains("hidden")) {
      loadCurrentTheme();
    }
  });
  closeBtn.addEventListener("click", () => pop.classList.add("hidden"));

  document.querySelectorAll(".swatch").forEach((sw) => {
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
  resetBtn.addEventListener("click", () => applyTheme("", ""));
})();
