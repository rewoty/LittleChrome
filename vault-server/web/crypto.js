// ============================================================================
// GeckoChrome Vault — E2E Zero-Knowledge Cryptography (WebCrypto API)
// Идентичный протокол используется на веб-сайте и в расширении Firefox.
// ============================================================================

const VaultCrypto = (() => {
  const PBKDF2_ITERATIONS = 310000;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();

  function toBase64(bytes) {
    const arr = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
    let binary = "";
    const chunk = 0x8000;
    for (let i = 0; i < arr.length; i += chunk) {
      binary += String.fromCharCode.apply(null, arr.subarray(i, i + chunk));
    }
    return btoa(binary);
  }

  function fromBase64(b64) {
    const binary = atob(b64);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) {
      bytes[i] = binary.charCodeAt(i);
    }
    return bytes;
  }

  function normalizeEmail(email) {
    return String(email || "").trim().toLowerCase();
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

  /**
   * Из (email, masterPassword) локально выводит:
   *  - encryptionKey (CryptoKey AES-256-GCM — НИКОГДА не отправляется на удалённый сервер)
   *  - authHash (Base64 строка — отправляется на сервер, где дополнительно хешируется Argon2id)
   * При работе на localhost ускоряется нативным Rust-маршрутом `/api/vault/crypto/derive`
   * с прозрачным фоллбэком на WebCrypto API.
   */
  async function deriveKeys(email, masterPassword) {
    const normEmail = normalizeEmail(email);

    if (isLoopbackOrigin()) {
      try {
        const resp = await fetch("/api/vault/crypto/derive", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            email: normEmail,
            master_password: String(masterPassword || ""),
          }),
        });
        if (resp.ok) {
          const data = await resp.json().catch(() => null);
          if (data && data.ok && data.encryption_key_b64 && data.auth_hash) {
            const encryptionKey = await importKeyBase64(data.encryption_key_b64);
            return {
              encryptionKey,
              authHash: data.auth_hash,
            };
          }
        }
      } catch {
        // Transparent fallback to WebCrypto PBKDF2 + HKDF
      }
    }

    const baseKey = await crypto.subtle.importKey(
      "raw",
      encoder.encode(masterPassword),
      "PBKDF2",
      false,
      ["deriveBits"]
    );

    const masterSalt = encoder.encode(`GeckoChromeVault:v1:master:${normEmail}`);
    const masterBits = await crypto.subtle.deriveBits(
      {
        name: "PBKDF2",
        salt: masterSalt,
        iterations: PBKDF2_ITERATIONS,
        hash: "SHA-256",
      },
      baseKey,
      256
    );

    const hkdfKey = await crypto.subtle.importKey(
      "raw",
      masterBits,
      "HKDF",
      false,
      ["deriveKey", "deriveBits"]
    );

    const encryptionKey = await crypto.subtle.deriveKey(
      {
        name: "HKDF",
        hash: "SHA-256",
        salt: encoder.encode("GeckoChromeVault:v1:enc-salt"),
        info: encoder.encode("vault-encryption-key"),
      },
      hkdfKey,
      { name: "AES-GCM", length: 256 },
      true,
      ["encrypt", "decrypt"]
    );

    const authBits = await crypto.subtle.deriveBits(
      {
        name: "HKDF",
        hash: "SHA-256",
        salt: encoder.encode("GeckoChromeVault:v1:auth-salt"),
        info: encoder.encode("server-auth-hash"),
      },
      hkdfKey,
      256
    );

    return {
      encryptionKey,
      authHash: toBase64(new Uint8Array(authBits)),
    };
  }

  async function encryptVault(encryptionKey, vaultObj) {
    const iv = crypto.getRandomValues(new Uint8Array(12));
    const plaintext = encoder.encode(JSON.stringify(vaultObj));
    const ciphertext = await crypto.subtle.encrypt(
      { name: "AES-GCM", iv },
      encryptionKey,
      plaintext
    );
    return {
      iv: toBase64(iv),
      ciphertext: toBase64(new Uint8Array(ciphertext)),
    };
  }

  async function decryptVault(encryptionKey, ivB64, ciphertextB64) {
    const iv = fromBase64(ivB64);
    const ciphertext = fromBase64(ciphertextB64);
    const plainBuf = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv },
      encryptionKey,
      ciphertext
    );
    const parsed = JSON.parse(decoder.decode(plainBuf));
    if (!parsed || !Array.isArray(parsed.items)) {
      return { schema: 1, items: [], neverSave: [] };
    }
    if (!Array.isArray(parsed.neverSave)) {
      parsed.neverSave = [];
    }
    return parsed;
  }

  /**
   * Слияние двух версий хранилища при конфликте (409 Conflict):
   * побеждает запись с более свежим updatedAt (учитывает мягкое удаление deleted).
   */
  function mergeVaults(localVault, remoteVault) {
    const byId = new Map();
    for (const item of remoteVault.items || []) {
      byId.set(item.id, item);
    }
    for (const item of localVault.items || []) {
      const prev = byId.get(item.id);
      if (!prev || (item.updatedAt || 0) >= (prev.updatedAt || 0)) {
        byId.set(item.id, item);
      }
    }
    const neverSet = new Set([
      ...(remoteVault.neverSave || []),
      ...(localVault.neverSave || []),
    ]);
    return {
      schema: 1,
      items: Array.from(byId.values()),
      neverSave: Array.from(neverSet),
    };
  }

  async function mergeVaultsAsync(localVault, remoteVault) {
    if (isLoopbackOrigin()) {
      try {
        const localItems = (localVault && localVault.items) || [];
        const remoteItems = (remoteVault && remoteVault.items) || [];
        const localById = new Map();
        const remoteById = new Map();
        const strip = (items, map, src) =>
          items
            .filter((it) => it && it.id != null)
            .map((it) => {
              const id = String(it.id);
              map.set(id, it);
              return { id, updatedAt: it.updatedAt || 0, _src: src };
            });

        const strippedLocal = {
          schema: 1,
          items: strip(localItems, localById, "local"),
          neverSave: (localVault && localVault.neverSave) || [],
        };
        const strippedRemote = {
          schema: 1,
          items: strip(remoteItems, remoteById, "remote"),
          neverSave: (remoteVault && remoteVault.neverSave) || [],
        };

        const resp = await fetch("/api/vault/crypto/merge", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            local_json: JSON.stringify(strippedLocal),
            remote_json: JSON.stringify(strippedRemote),
          }),
        });
        if (resp.ok) {
          const data = await resp.json().catch(() => null);
          if (data && data.ok && typeof data.merged_json === "string") {
            const parsed = JSON.parse(data.merged_json);
            if (parsed && Array.isArray(parsed.items)) {
              const mergedItems = [];
              for (const meta of parsed.items) {
                const orig =
                  meta._src === "local"
                    ? localById.get(meta.id)
                    : remoteById.get(meta.id);
                if (orig) mergedItems.push(orig);
              }
              return {
                schema: 1,
                items: mergedItems,
                neverSave: Array.isArray(parsed.neverSave) ? parsed.neverSave : [],
              };
            }
          }
        }
      } catch {
        // Transparent fallback to sync JS merge
      }
    }
    return mergeVaults(localVault, remoteVault);
  }

  function generatePassword(options = {}) {
    const length = Math.max(8, Math.min(64, Number(options.length) || 18));
    const useUpper = options.upper !== false;
    const useLower = options.lower !== false;
    const useDigits = options.digits !== false;
    const useSymbols = options.symbols !== false;

    const sets = [];
    if (useUpper) sets.push("ABCDEFGHJKLMNPQRSTUVWXYZ");
    if (useLower) sets.push("abcdefghijkmnopqrstuvwxyz");
    if (useDigits) sets.push("23456789");
    if (useSymbols) sets.push("!@#$%^&*()-_=+[]{}?");
    if (sets.length === 0) sets.push("abcdefghijkmnopqrstuvwxyz23456789");

    const all = sets.join("");
    const result = [];
    const randIndex = (max) => {
      const limit = Math.floor(0x100000000 / max) * max;
      const buf = new Uint32Array(1);
      let v;
      do {
        crypto.getRandomValues(buf);
        v = buf[0];
      } while (v >= limit);
      return v % max;
    };

    for (const set of sets) {
      result.push(set[randIndex(set.length)]);
    }
    while (result.length < length) {
      result.push(all[randIndex(all.length)]);
    }
    for (let i = result.length - 1; i > 0; i--) {
      const j = randIndex(i + 1);
      [result[i], result[j]] = [result[j], result[i]];
    }
    return result.join("");
  }

  async function generatePasswordAsync(options = {}) {
    if (isLoopbackOrigin()) {
      try {
        const resp = await fetch("/api/vault/crypto/generate", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            length: Math.max(8, Math.min(64, Number(options.length) || 18)),
            upper: options.upper !== false,
            lower: options.lower !== false,
            digits: options.digits !== false,
            symbols: options.symbols !== false,
          }),
        });
        if (resp.ok) {
          const data = await resp.json().catch(() => null);
          if (data && data.ok && typeof data.password === "string" && data.password.length > 0) {
            return data.password;
          }
        }
      } catch {
        // Transparent fallback to sync WebCrypto generator
      }
    }
    return generatePassword(options);
  }

  function evaluateStrength(password) {
    const p = String(password || "");
    if (!p) return { score: 0, label: "Пустой", level: "weak" };
    let score = 0;
    if (p.length >= 8) score += 1;
    if (p.length >= 12) score += 1;
    if (p.length >= 16) score += 1;
    if (/[a-z]/.test(p) && /[A-Z]/.test(p)) score += 1;
    if (/\d/.test(p)) score += 1;
    if (/[^A-Za-z0-9]/.test(p)) score += 1;
    if (/^(123456|password|qwerty|admin|111111)/i.test(p)) score = Math.min(score, 1);

    if (score <= 2 || p.length < 8) {
      return { score, label: "Слабый", level: "weak" };
    }
    if (score <= 4) {
      return { score, label: "Средний", level: "medium" };
    }
    return { score, label: "Надёжный", level: "strong" };
  }

  async function evaluateStrengthAsync(password) {
    const p = String(password || "");
    if (!p) return { score: 0, label: "Пустой", level: "weak" };
    if (isLoopbackOrigin()) {
      try {
        const resp = await fetch("/api/vault/crypto/strength", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ password: p }),
        });
        if (resp.ok) {
          const data = await resp.json().catch(() => null);
          if (data && data.ok && typeof data.level === "string" && typeof data.label === "string") {
            return {
              score: Number(data.score) || 0,
              label: data.label,
              level: data.level,
            };
          }
        }
      } catch {
        // Transparent fallback to sync strength check
      }
    }
    return evaluateStrength(p);
  }

  function randomId() {
    if (crypto.randomUUID) return crypto.randomUUID();
    const b = crypto.getRandomValues(new Uint8Array(16));
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    const hex = Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
    return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
  }

  async function exportKeyBase64(encryptionKey) {
    const raw = await crypto.subtle.exportKey("raw", encryptionKey);
    return toBase64(new Uint8Array(raw));
  }

  async function importKeyBase64(b64) {
    const raw = fromBase64(b64);
    return crypto.subtle.importKey(
      "raw",
      raw,
      { name: "AES-GCM", length: 256 },
      true,
      ["encrypt", "decrypt"]
    );
  }

  return {
    deriveKeys,
    exportKeyBase64,
    importKeyBase64,
    encryptVault,
    decryptVault,
    mergeVaults,
    mergeVaultsAsync,
    generatePassword,
    generatePasswordAsync,
    evaluateStrength,
    evaluateStrengthAsync,
    randomId,
  };
})();
