// ============================================================================
// GeckoChrome Vault — Парсер и экспортёр CSV (совместим с Google Chrome / Firefox / Bitwarden)
// ============================================================================

const VaultCsv = (() => {
  function parseCsvText(text) {
    const clean = String(text || "").replace(/^\uFEFF/, "");
    const rows = [];
    let row = [];
    let field = "";
    let inQuotes = false;

    for (let i = 0; i < clean.length; i++) {
      const ch = clean[i];
      if (inQuotes) {
        if (ch === '"') {
          if (clean[i + 1] === '"') {
            field += '"';
            i++;
          } else {
            inQuotes = false;
          }
        } else {
          field += ch;
        }
      } else {
        if (ch === '"') {
          inQuotes = true;
        } else if (ch === ",") {
          row.push(field);
          field = "";
        } else if (ch === "\r") {
          if (clean[i + 1] === "\n") i++;
          row.push(field);
          rows.push(row);
          row = [];
          field = "";
        } else if (ch === "\n") {
          row.push(field);
          rows.push(row);
          row = [];
          field = "";
        } else {
          field += ch;
        }
      }
    }
    if (field.length > 0 || row.length > 0) {
      row.push(field);
      rows.push(row);
    }
    return rows.filter((r) => r.some((cell) => cell.trim() !== ""));
  }

  function extractHost(urlStr) {
    try {
      const normalized = /^https?:\/\//i.test(urlStr) ? urlStr : `https://${urlStr}`;
      return new URL(normalized).hostname.replace(/^www\./, "");
    } catch {
      return urlStr || "Сайт";
    }
  }

  /**
   * Парсит экспорт Google Chrome (`name,url,username,password,note`),
   * Firefox (`url,username,password,...`) и Bitwarden (`login_uri,login_username,login_password`).
   */
  function parseChromePasswordsCsv(text) {
    const rows = parseCsvText(text);
    if (rows.length < 2) return [];

    const headers = rows[0].map((h) => h.trim().toLowerCase());
    const findCol = (candidates) =>
      headers.findIndex((h) => candidates.includes(h));

    const idxName = findCol(["name", "title", "site"]);
    const idxUrl = findCol(["url", "uri", "login_uri", "website", "origin"]);
    const idxUser = findCol(["username", "login", "email", "login_username", "user"]);
    const idxPass = findCol(["password", "login_password", "pass"]);
    const idxNote = findCol(["note", "notes", "comment"]);

    if (idxUrl === -1 && idxPass === -1) {
      throw new Error("Не найдены колонки url / password. Убедитесь, что это CSV-файл паролей из Chrome.");
    }

    const now = Date.now();
    const imported = [];
    for (let i = 1; i < rows.length; i++) {
      const r = rows[i];
      const url = (idxUrl >= 0 ? r[idxUrl] : "").trim();
      const username = (idxUser >= 0 ? r[idxUser] : "").trim();
      const password = idxPass >= 0 ? r[idxPass] : "";
      const note = (idxNote >= 0 ? r[idxNote] : "").trim();
      const rawName = (idxName >= 0 ? r[idxName] : "").trim();

      if (!url && !username && !password) continue;

      imported.push({
        id: VaultCrypto.randomId(),
        name: rawName || extractHost(url),
        url: url || "",
        username,
        password,
        note,
        createdAt: now,
        updatedAt: now,
      });
    }
    return imported;
  }

  function escapeCsvCell(value) {
    const s = String(value ?? "");
    if (/[",\r\n]/.test(s)) {
      return `"${s.replace(/"/g, '""')}"`;
    }
    return s;
  }

  function exportChromePasswordsCsv(items) {
    const header = "name,url,username,password,note";
    const lines = items
      .filter((it) => !it.deleted)
      .map((it) =>
        [
          escapeCsvCell(it.name),
          escapeCsvCell(it.url),
          escapeCsvCell(it.username),
          escapeCsvCell(it.password),
          escapeCsvCell(it.note || ""),
        ].join(",")
      );
    return [header, ...lines].join("\r\n");
  }

  function isLoopbackOrigin() {
    try {
      const p = window.location && window.location.protocol;
      const h = (window.location && window.location.hostname || "").toLowerCase();
      return (
        (p === "http:" || p === "https:") &&
        (h === "127.0.0.1" || h === "localhost" || h === "::1" || h === "[::1]")
      );
    } catch {
      return false;
    }
  }

  async function parseChromePasswordsCsvAsync(text) {
    if (isLoopbackOrigin()) {
      try {
        const resp = await fetch("/api/vault/csv/parse", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ text: String(text || "") }),
        });
        const data = await resp.json().catch(() => null);
        if (resp.ok && data && data.ok && Array.isArray(data.items)) {
          return data.items;
        }
        if (resp.status === 400 && data && data.message) {
          throw new Error(data.message);
        }
      } catch (err) {
        if (err && err.message && /колонки url/i.test(err.message)) {
          throw err;
        }
      }
    }
    return parseChromePasswordsCsv(text);
  }

  async function exportChromePasswordsCsvAsync(items) {
    if (isLoopbackOrigin()) {
      try {
        const resp = await fetch("/api/vault/csv/export", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ items: Array.isArray(items) ? items : [] }),
        });
        const data = await resp.json().catch(() => null);
        if (resp.ok && data && data.ok && typeof data.csv === "string") {
          return data.csv;
        }
      } catch {
        // Fallback to sync JS exporter
      }
    }
    return exportChromePasswordsCsv(items);
  }

  return {
    parseChromePasswordsCsv,
    exportChromePasswordsCsv,
    parseChromePasswordsCsvAsync,
    exportChromePasswordsCsvAsync,
  };
})();
