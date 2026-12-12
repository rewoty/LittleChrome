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
    const u = parseUrl(raw);
    if (!u) return "";
    return u.hostname.toLowerCase().replace(/^www\./, "");
  }

  function getBaseDomain(host) {
    if (!host) return "";
    if (/^\d+\.\d+\.\d+\.\d+$/.test(host) || host === "localhost" || host.includes(":")) {
      return host;
    }
    const parts = host.split(".").filter(Boolean);
    if (parts.length <= 2) return host;
    const lastTwo = parts.slice(-2).join(".");
    if (TWO_PART_TLDS.has(lastTwo) && parts.length >= 3) {
      return parts.slice(-3).join(".");
    }
    return lastTwo;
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
      const itemHost = getHost(item.url);
      if (!itemHost) continue;
      const itemBase = getBaseDomain(itemHost);

      if (itemHost === pageHost) {
        scored.push({ item, score: 2 });
      } else if (itemBase && itemBase === pageBase) {
        scored.push({ item, score: 1 });
      }
    }

    scored.sort((a, b) => b.score - a.score || (b.item.updatedAt || 0) - (a.item.updatedAt || 0));
    return scored.map((s) => s.item);
  }

  return {
    getHost,
    getBaseDomain,
    isVaultServerUrl,
    matchItems,
  };
})();
