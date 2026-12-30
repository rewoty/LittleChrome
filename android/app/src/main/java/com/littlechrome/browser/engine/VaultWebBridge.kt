package com.littlechrome.browser.engine

import android.os.Handler
import android.os.Looper
import android.webkit.JavascriptInterface
import android.webkit.WebView
import com.littlechrome.browser.vault.VaultItem
import com.littlechrome.browser.vault.VaultManager
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap

/**
 * Lightweight top-frame-only (`window.top === window`) passive DOM event-delegation bridge
 * for WebView autofill & password capture.
 *
 * Security invariants:
 * - `@JavascriptInterface` methods run on Chromium's `JavaBridge` thread and NEVER touch `WebView`
 *   methods (like `webView.url`); origin verification uses `TabManager`'s thread-safe URL snapshot.
 * - Plaintext passwords are NEVER returned to page JS; filling happens only after explicit user tap
 *   in native `LoginPromptBar` via `evaluateJavascript` with `JSONObject.quote(...)`.
 * - Never prompts or saves in Incognito (`isPrivate == true`) tabs.
 */
class VaultWebBridge(
    private val tabId: String,
    private val isPrivate: Boolean,
    private val vaultManager: VaultManager,
    private val currentTabUrl: () -> String?,
    private val webViewProvider: () -> WebView?,
    private val onShowPrompt: (PendingLoginPrompt?) -> Unit,
) {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val recentUsernamesByHost = ConcurrentHashMap<String, String>()

    @JavascriptInterface
    fun onFieldFocused(origin: String?, fieldKind: String?) {
        if (isPrivate) return
        val tabUrl = currentTabUrl() ?: return
        if (UrlHelper.isHomeUrl(tabUrl)) return

        val tabHost = UrlHelper.extractHost(tabUrl)
        val msgOrigin = origin?.trim().orEmpty()
        val msgHost = UrlHelper.extractHost(msgOrigin)
        if (tabHost.isEmpty() || msgHost != tabHost) return

        val matches = vaultManager.findMatchingLogins(tabUrl)
        if (matches.isEmpty()) return

        mainHandler.post {
            val wv = webViewProvider() ?: return@post
            onShowPrompt(
                PendingLoginPrompt.Select(
                    options = matches,
                    onConfirm = { chosen ->
                        onShowPrompt(null)
                        fillCredentials(wv, chosen)
                    },
                    onDismiss = {
                        onShowPrompt(null)
                    },
                )
            )
        }
    }

    @JavascriptInterface
    fun onUsernameEntered(origin: String?, username: String?) {
        if (isPrivate) return
        val cleanUser = username?.trim().orEmpty()
        if (cleanUser.isEmpty() || cleanUser.length > 256) return
        val tabUrl = currentTabUrl() ?: return
        val tabHost = UrlHelper.extractHost(tabUrl)
        val msgHost = UrlHelper.extractHost(origin)
        if (tabHost.isNotEmpty() && tabHost == msgHost) {
            recentUsernamesByHost[tabHost] = cleanUser
        }
    }

    @JavascriptInterface
    fun onCredentialsCaptured(origin: String?, username: String?, password: String?) {
        if (isPrivate) return
        val pass = password ?: return
        if (pass.isEmpty() || pass.length > 512) return

        val tabUrl = currentTabUrl() ?: return
        if (UrlHelper.isHomeUrl(tabUrl)) return
        val tabHost = UrlHelper.extractHost(tabUrl)
        val msgOrigin = origin?.trim().orEmpty()
        val msgHost = UrlHelper.extractHost(msgOrigin)
        if (tabHost.isEmpty() || msgHost != tabHost) return

        val user = username?.trim().orEmpty().ifEmpty { recentUsernamesByHost[tabHost].orEmpty() }
        if (user.isNotEmpty()) {
            recentUsernamesByHost[tabHost] = user
        }

        // Skip prompting if exact (host, username, password) is already saved
        val existing = vaultManager.findMatchingLogins(tabUrl)
        val alreadySaved = existing.any {
            it.username.equals(user, ignoreCase = true) && it.password == pass
        }
        if (alreadySaved) return

        val safeOrigin = UrlHelper.extractOrigin(tabUrl).ifEmpty { msgOrigin }
        mainHandler.post {
            onShowPrompt(
                PendingLoginPrompt.Save(
                    origin = safeOrigin,
                    username = user,
                    password = pass,
                    onConfirm = {
                        onShowPrompt(null)
                        vaultManager.saveLoginFromBridge(
                            origin = safeOrigin,
                            username = user,
                            password = pass,
                        )
                    },
                    onDismiss = {
                        onShowPrompt(null)
                    },
                )
            )
        }
    }

    private fun fillCredentials(webView: WebView, item: VaultItem) {
        val quotedUser = JSONObject.quote(item.username)
        val quotedPass = JSONObject.quote(item.password)
        val js = """
            (function() {
              try {
                if (window.top !== window) return;
                var u = $quotedUser;
                var p = $quotedPass;
                var setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value');
                function setVal(el, val) {
                  if (!el || !val) return;
                  if (setter && setter.set) {
                    setter.set.call(el, val);
                  } else {
                    el.value = val;
                  }
                  el.dispatchEvent(new Event('input', { bubbles: true }));
                  el.dispatchEvent(new Event('change', { bubbles: true }));
                }
                function isVisible(el) {
                  if (!el || el.disabled || el.readOnly) return false;
                  var r = el.getBoundingClientRect();
                  return r.width > 0 && r.height > 0;
                }
                var active = document.activeElement;
                var passInputs = Array.from(document.querySelectorAll('input[type="password"]')).filter(isVisible);
                var userInputs = Array.from(document.querySelectorAll(
                  'input[type="email"], input[type="text"], input[name*="user" i], input[name*="login" i], input[name*="email" i], input[autocomplete="username"]'
                )).filter(function(el) {
                  if (!isVisible(el)) return false;
                  var t = (el.type || 'text').toLowerCase();
                  return t !== 'password' && t !== 'hidden' && t !== 'submit' && t !== 'button' && t !== 'search';
                });
                var targetPass = (active && active.tagName === 'INPUT' && active.type === 'password')
                  ? active
                  : passInputs[0];
                var targetUser = (active && active.tagName === 'INPUT' && active.type !== 'password' && isVisible(active))
                  ? active
                  : userInputs[0];
                if (targetUser && u) setVal(targetUser, u);
                if (targetPass && p) setVal(targetPass, p);
              } catch (_) {}
            })();
        """.trimIndent()
        webView.evaluateJavascript(js, null)
    }

    companion object {
        const val JS_BRIDGE_NAME = "__lcVaultBridge"

        val INJECT_HOOK_JS: String = """
            (function() {
              try {
                if (window.top !== window) return;
                if (window.__lcVaultHooked) return;
                window.__lcVaultHooked = true;
                var bridge = window.__lcVaultBridge;
                if (!bridge) return;
                var recentUser = '';

                function isUserField(el) {
                  if (!el || el.tagName !== 'INPUT') return false;
                  var t = (el.type || 'text').toLowerCase();
                  if (t === 'password' || t === 'hidden' || t === 'submit' || t === 'button' || t === 'checkbox' || t === 'radio' || t === 'file' || t === 'search') return false;
                  var ac = (el.getAttribute('autocomplete') || '').toLowerCase();
                  var nm = ((el.name || '') + ' ' + (el.id || '')).toLowerCase();
                  return t === 'email' || ac === 'username' || ac === 'email' ||
                    nm.indexOf('user') >= 0 || nm.indexOf('login') >= 0 || nm.indexOf('email') >= 0 || nm.indexOf('phone') >= 0;
                }

                function collectAndSend(root) {
                  try {
                    var scope = (root && root.querySelectorAll) ? root : document;
                    var passEl = scope.querySelector('input[type="password"]');
                    if (!passEl || !passEl.value) {
                      var allPass = document.querySelectorAll('input[type="password"]');
                      for (var i = 0; i < allPass.length; i++) {
                        if (allPass[i].value) { passEl = allPass[i]; break; }
                      }
                    }
                    var userEl = scope.querySelector('input[type="email"], input[autocomplete="username"], input[name*="user" i], input[name*="login" i], input[name*="email" i], input[type="text"]');
                    if (userEl && userEl.value && userEl.value.trim()) {
                      recentUser = userEl.value.trim();
                      bridge.onUsernameEntered(location.origin, recentUser);
                    }
                    if (passEl && passEl.value) {
                      var u = (userEl && userEl.value) ? userEl.value.trim() : recentUser;
                      bridge.onCredentialsCaptured(location.origin, u, passEl.value);
                    }
                  } catch (_) {}
                }

                document.addEventListener('focusin', function(ev) {
                  var el = ev.target;
                  if (!el || el.tagName !== 'INPUT') return;
                  var t = (el.type || 'text').toLowerCase();
                  if (t === 'password') {
                    bridge.onFieldFocused(location.origin, 'password');
                  } else if (isUserField(el)) {
                    bridge.onFieldFocused(location.origin, 'username');
                  }
                }, { passive: true, capture: true });

                document.addEventListener('change', function(ev) {
                  var el = ev.target;
                  if (isUserField(el) && el.value && el.value.trim()) {
                    recentUser = el.value.trim();
                    bridge.onUsernameEntered(location.origin, recentUser);
                  }
                }, { passive: true, capture: true });

                document.addEventListener('submit', function(ev) {
                  collectAndSend(ev.target);
                }, { passive: true, capture: true });

                document.addEventListener('click', function(ev) {
                  var btn = ev.target && ev.target.closest ? ev.target.closest('button, input[type="submit"], [role="button"]') : null;
                  if (btn) {
                    collectAndSend(btn.form || document);
                  }
                }, { passive: true, capture: true });
              } catch (_) {}
            })();
        """.trimIndent()
    }
}
