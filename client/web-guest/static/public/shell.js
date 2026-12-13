/**
 * x015e public-edge shell demo (CSP: external script only).
 *
 * Demo query (localhost / 127.0.0.1 / ::1, or explicit ?demo=1):
 *   ?diag=protocol_mismatch  → reload CTA (completion condition 2)
 *   ?diag=udp_unreachable    → UDP/443 unavailable message (condition 3)
 *   ?diag=auth_failed        → ticket reject copy
 *
 * Machine keys match protocol WtCloseCode::as_str (plus client-local udp_unreachable).
 * Keep MESSAGES keys in lockstep with alchemy_web_guest::PublicEdgeReason::as_str
 * (CI greps keys; English copy may drift until a single generator exists).
 *
 * Trusted Types: policy name reserved for future adapters that assign to HTML/
 * script sinks. This shell only uses textContent / addEventListener (no sinks).
 */
(function () {
  "use strict";

  if (window.trustedTypes && trustedTypes.createPolicy) {
    try {
      trustedTypes.createPolicy("alchemy-web-guest", {
        createHTML: function () {
          throw new Error("alchemy-web-guest: createHTML denied");
        },
        createScript: function () {
          throw new Error("alchemy-web-guest: createScript denied");
        },
        createScriptURL: function () {
          // Shell has no script-URL sinks; deny all. Future adapters must
          // replace this policy with same-origin http(s) resolution checks.
          throw new Error("alchemy-web-guest: createScriptURL denied");
        },
      });
    } catch (_) {
      /* already registered */
    }
  }

  /** Own properties only (null prototype) — mirrors PublicEdgeReason::user_message. */
  var MESSAGES = Object.assign(Object.create(null), {
    auth_failed:
      "This room rejected the join ticket. Sign in again and request a new ticket.",
    origin_denied:
      "This page origin is not allowed for Web Guest. Open the official guest site.",
    auth_timeout:
      "Join timed out before the ticket was accepted. Check your connection and try again.",
    frame_too_large:
      "The join request was too large for the gateway. Reload and try again.",
    protocol_mismatch:
      "This page is out of date for the room protocol. Reload the page to get a matching build.",
    session_conflict:
      "Too many active sessions for this account in this room. Close another device or tab and try again.",
    pre_auth_traffic:
      "The gateway closed the connection during setup. Reload and try again.",
    session_revoked:
      "You were removed from this room. Ask the host if you need to rejoin.",
    lease_denied:
      "Your Web session lease could not be renewed. Rejoin the room for a new ticket.",
    udp_unreachable:
      "This network cannot reach Web Guest (UDP/443 required). Web join is unavailable here; try another network or the native client.",
  });

  var RELOAD_KEYS = Object.assign(Object.create(null), {
    protocol_mismatch: true,
  });

  function param(name) {
    try {
      return new URLSearchParams(window.location.search).get(name);
    } catch (_) {
      return null;
    }
  }

  /** Demo hooks stay off on public hostnames unless ?demo=1 (phishing friction). */
  function demoEnabled() {
    var h = location.hostname;
    if (h === "localhost" || h === "127.0.0.1" || h === "[::1]") {
      return true;
    }
    return param("demo") === "1";
  }

  function showDiag(key) {
    if (typeof key !== "string" || !Object.prototype.hasOwnProperty.call(MESSAGES, key)) {
      return;
    }
    var msg = MESSAGES[key];
    var diag = document.getElementById("diag");
    var hint = document.getElementById("reload-hint");
    var status = document.getElementById("status");
    if (diag) {
      diag.hidden = false;
      diag.textContent = msg;
    }
    if (status) {
      status.textContent = "Diagnostic: " + key;
    }
    if (hint && Object.prototype.hasOwnProperty.call(RELOAD_KEYS, key) && RELOAD_KEYS[key]) {
      hint.hidden = false;
    }
  }

  var reloadBtn = document.getElementById("reload");
  if (reloadBtn) {
    reloadBtn.addEventListener("click", function () {
      location.reload();
    });
  }

  if (!demoEnabled()) {
    return;
  }
  var key = param("diag");
  if (key) {
    showDiag(key);
  }
})();
