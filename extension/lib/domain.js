// ============================================================================
// GeckoChrome Extension — Сопоставление доменов и URL
// ============================================================================

const VaultDomain = (() => {
  const TWO_PART_TLDS = new Set([
    "co.uk", "org.uk", "ac.uk", "gov.uk",
    "com.ua", "org.ua", "net.ua", "kiev.ua",
    "com.ru", "org.ru", "net.ru", "spb.ru", "msk.ru",
    "com.au", "net.au", "org.au",
    "co.jp", "ne.jp", "or.jp",
    "com.br", "com.tr", "co.il", "co.nz", "co.kr", "com.cn",
  ]);

  const MAX_CACHE_ENTRIES = 512;
  const hostCache = new Map();
  const baseDomainCache = new Map();
  const itemMetaCache = new WeakMap();

  function parseUrl(raw) {
    if (!raw) return null;
    try {
      const withProto = /^https?:\/\//i.test(raw) ? raw : `https://${raw}`;
      return new URL(withProto);
    } catch {
      return null;
    }
  }

  function getHost(raw) {
    if (!raw || typeof raw !== "string") return "";
    const cached = hostCache.get(raw);
    if (cached !== undefined) return cached;
    const u = parseUrl(raw);
    const host = u ? u.hostname.toLowerCase().replace(/^www\./, "") : "";
    if (hostCache.size >= MAX_CACHE_ENTRIES) hostCache.clear();
    hostCache.set(raw, host);
    return host;
  }

  function getBaseDomain(host) {
    if (!host) return "";
    const cached = baseDomainCache.get(host);
    if (cached !== undefined) return cached;
    let base;
    if (/^\d+\.\d+\.\d+\.\d+$/.test(host) || host === "localhost" || host.includes(":")) {
      base = host;
    } else {
      const parts = host.split(".").filter(Boolean);
      if (parts.length <= 2) {
        base = host;
      } else {
        const lastTwo = parts.slice(-2).join(".");
        if (TWO_PART_TLDS.has(lastTwo) && parts.length >= 3) {
          base = parts.slice(-3).join(".");
        } else {
          base = lastTwo;
        }
      }
    }
    if (baseDomainCache.size >= MAX_CACHE_ENTRIES) baseDomainCache.clear();
    baseDomainCache.set(host, base);
    return base;
  }

  function getItemDomainMeta(item) {
    if (!item || typeof item !== "object") return { host: "", base: "" };
    const url = item.url || "";
    const cached = itemMetaCache.get(item);
    if (cached && cached.url === url) return cached;
    const host = getHost(url);
    const base = host ? getBaseDomain(host) : "";
    const meta = { url, host, base };
    itemMetaCache.set(item, meta);
    return meta;
  }

  function isVaultServerUrl(pageUrl, serverUrl) {
    const a = parseUrl(pageUrl);
    const b = parseUrl(serverUrl);
    if (!a || !b) return false;
    return a.origin === b.origin;
  }

  /**
   * Возвращает сохранённые пароли, подходящие для данного URL.
   * Точное совпадение хоста сортируется выше совпадения по базовому домену.
   */
  function matchItems(items, pageUrl) {
    const pageHost = getHost(pageUrl);
    if (!pageHost) return [];
    const pageBase = getBaseDomain(pageHost);

    const scored = [];
    for (const item of items || []) {
      if (item.deleted) continue;
      const { host: itemHost, base: itemBase } = getItemDomainMeta(item);
      if (!itemHost) continue;

      if (itemHost === pageHost) {
        scored.push({ item, score: 2 });
      } else if (itemBase && itemBase === pageBase) {
        scored.push({ item, score: 1 });
      }
    }

    scored.sort((a, b) => b.score - a.score || (b.item.updatedAt || 0) - (a.item.updatedAt || 0));
    return scored.map((s) => s.item);
  }

  function resolveLoopbackBaseUrl(serverUrl) {
    if (!serverUrl) return null;
    try {
      const parsed = new URL(serverUrl);
      const h = parsed.hostname.toLowerCase();
      if (
        (parsed.protocol === "http:" || parsed.protocol === "https:") &&
        (h === "127.0.0.1" || h === "localhost" || h === "::1" || h === "[::1]")
      ) {
        return parsed.origin;
      }
    } catch {}
    return null;
  }

  async function matchItemsAsync(items, pageUrl, serverUrl = null) {
    const list = Array.isArray(items) ? items : [];
    if (list.length === 0 || !pageUrl) return [];
    const loopbackBase = resolveLoopbackBaseUrl(serverUrl);
    if (loopbackBase) {
      try {
        const byId = new Map();
        const stripped = [];
        for (const it of list) {
          if (!it || it.id == null) continue;
          const id = String(it.id);
          byId.set(id, it);
          // Strict zero-plaintext invariant: send ONLY stripped domain-match metadata
          stripped.push({
            id,
            url: String(it.url || ""),
            updatedAt: Number(it.updatedAt || 0),
            deleted: Boolean(it.deleted),
          });
        }
        const resp = await fetch(`${loopbackBase}/api/vault/domain/match`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ items: stripped, pageUrl: String(pageUrl) }),
        });
        if (resp.ok) {
          const data = await resp.json().catch(() => null);
          if (data && data.ok && Array.isArray(data.ids)) {
            const matched = [];
            for (const id of data.ids) {
              const orig = byId.get(String(id));
              if (orig && !orig.deleted) matched.push(orig);
            }
            return matched;
          }
        }
      } catch {
        // Transparent fallback to sync JS matcher
      }
    }
    return matchItems(list, pageUrl);
  }

  return {
    getHost,
    getBaseDomain,
    isVaultServerUrl,
    matchItems,
    matchItemsAsync,
  };
})();
