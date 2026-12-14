/**
 * x015e public-edge shell + x015f/x0160 live WT + x0164 canvas preview
 * + x0165 S0 wiring (login → tokens → session_sk → lease)
 * (CSP: external script only).
 *
 * Demo query (localhost / 127.0.0.1 / ::1, or explicit ?demo=1):
 *   ?diag=protocol_mismatch  → reload CTA (completion condition 2)
 *   ?diag=udp_unreachable    → UDP/443 unavailable message (condition 3)
 *   ?diag=auth_failed        → ticket reject copy
 *
 * Live join (x015f / x0164; localhost / demo only):
 *   ?live=1&wt=https://127.0.0.1:PORT/wt&ticket=JWT&certhash=BASE64URL_SHA256
 *   On success, #live-preview canvas shows opaque frame + snapshot bands
 *   (same label/RGB contract as alchemy_web_guest::opaque_payload_preview).
 *
 * S0 join (x0165; localhost / demo only):
 *   ?s0=1&auth=…&world=…&room=…&certhash=…  (+ form identifier/password)
 *   ?s0=1&stub=1  → no network; RAM session_sk + lease frame (CI / offline)
 *   Optional &wt=… to override tokens wt_endpoint for local Gateway.
 *
 * Machine keys match protocol WtCloseCode::as_str (plus client-local udp_unreachable).
 * Keep MESSAGES keys in lockstep with alchemy_web_guest::PublicEdgeReason::as_str
 * (CI greps keys; English copy may drift until a single generator exists).
 *
 * Trusted Types: policy name reserved for future adapters that assign to HTML/
 * script sinks. This shell only uses textContent / addEventListener / canvas 2D
 * (no HTML sinks).
 *
 * S0 secrets stay in RAM only — no persistent web storage APIs (x0165).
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

  var WT_PROTOCOL_PIN = "alchemy-wt/1";
  var KIND_AUTH_TICKET = 0x0001;
  var KIND_INPUT = 0x0014;
  var KIND_FRAME_DELTA = 0x0012;
  var KIND_SNAPSHOT_QUERY = 0x0015;
  /** Keep in lockstep with alchemy_web_guest::SHELL_KIND_LEASE_RENEW / protocol. */
  var KIND_LEASE_RENEW = 0x0016;
  var KIND_LEASE_RENEW_ACK = 0x0017;
  /** Keep in lockstep with alchemy_web_guest::SHELL_RENEW_HINT_SECS. */
  var RENEW_HINT_SECS = 240;
  var LEASE_ACK_OK = 0;
  var LEASE_ACK_DENIED = 1;
  /** Keep in lockstep with alchemy_web_guest::LEASE_POP_PREFIX. */
  var LEASE_POP_PREFIX = "alchemy/wt-lease/v1|";
  var AUTH_LOGIN_PATH = "/api/v1/auth/login";
  /** Keep in lockstep with alchemy_web_guest::PREVIEW_LABEL_MAX_CHARS. */
  var PREVIEW_LABEL_MAX_CHARS = 48;
  /**
   * Demo seed RGB golden values (alchemy_web_guest::opaque_payload_preview).
   * CI greps these literals — do not change without updating Rust tests.
   * demo-frame-1 → [106, 178, 166]; demo-snap-1 → [103, 134, 90]
   */
  var DEMO_FRAME_RGB = [106, 178, 166];
  var DEMO_SNAP_RGB = [103, 134, 90];
  void DEMO_FRAME_RGB;
  void DEMO_SNAP_RGB;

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

  function realRoomEnabled() {
    // The local real-room URL is printed by the dedicated Compose profile.
    // Never direct real credentials using URL-supplied Auth/World origins.
    return location.origin === "http://127.0.0.1:4103" && param("real") === "1";
  }

  function setStatus(text) {
    var status = document.getElementById("status");
    if (status) {
      status.textContent = text;
    }
  }

  function showDiag(key) {
    if (typeof key !== "string" || !Object.prototype.hasOwnProperty.call(MESSAGES, key)) {
      return;
    }
    var msg = MESSAGES[key];
    var diag = document.getElementById("diag");
    var hint = document.getElementById("reload-hint");
    if (diag) {
      diag.hidden = false;
      diag.textContent = msg;
    }
    setStatus("Diagnostic: " + key);
    if (hint && Object.prototype.hasOwnProperty.call(RELOAD_KEYS, key) && RELOAD_KEYS[key]) {
      hint.hidden = false;
    }
  }

  function encodeBe16(n) {
    return new Uint8Array([(n >>> 8) & 0xff, n & 0xff]);
  }

  function encodeBe32(n) {
    return new Uint8Array([
      (n >>> 24) & 0xff,
      (n >>> 16) & 0xff,
      (n >>> 8) & 0xff,
      n & 0xff,
    ]);
  }

  function encodeBe64(n) {
    var hi = Math.floor(n / 0x100000000);
    var lo = n >>> 0;
    return new Uint8Array([
      (hi >>> 24) & 0xff,
      (hi >>> 16) & 0xff,
      (hi >>> 8) & 0xff,
      hi & 0xff,
      (lo >>> 24) & 0xff,
      (lo >>> 16) & 0xff,
      (lo >>> 8) & 0xff,
      lo & 0xff,
    ]);
  }

  function concatBytes(parts) {
    var total = 0;
    var i;
    for (i = 0; i < parts.length; i++) {
      total += parts[i].length;
    }
    var out = new Uint8Array(total);
    var off = 0;
    for (i = 0; i < parts.length; i++) {
      out.set(parts[i], off);
      off += parts[i].length;
    }
    return out;
  }

  function encodeSpaceFrame(kind, payloadBytes) {
    return concatBytes([
      encodeBe16(kind),
      encodeBe32(payloadBytes.length),
      payloadBytes,
    ]);
  }

  function decodeSpaceFrame(buf) {
    if (buf.byteLength < 6) {
      throw new Error("truncated frame");
    }
    var view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
    var kind = view.getUint16(0);
    var len = view.getUint32(2);
    if (6 + len !== buf.byteLength) {
      throw new Error("frame length mismatch");
    }
    return { kind: kind, payload: buf.subarray(6) };
  }

  function base64UrlToBytes(s) {
    var b64 = s.replace(/-/g, "+").replace(/_/g, "/");
    while (b64.length % 4) {
      b64 += "=";
    }
    var bin = atob(b64);
    var out = new Uint8Array(bin.length);
    for (var i = 0; i < bin.length; i++) {
      out[i] = bin.charCodeAt(i);
    }
    return out;
  }

  function bytesToBase64Url(bytes) {
    var s = "";
    var i;
    for (i = 0; i < bytes.length; i++) {
      s += String.fromCharCode(bytes[i]);
    }
    return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
  }

  function utf8Bytes(str) {
    return new TextEncoder().encode(str);
  }

  /** Unverified JWT payload decode (claims for lease PoP only; Gateway verifies ticket). */
  function decodeJwtPayload(jwt) {
    var parts = String(jwt).split(".");
    if (parts.length < 2) {
      throw new Error("jwt_malformed");
    }
    var json = new TextDecoder().decode(base64UrlToBytes(parts[1]));
    return JSON.parse(json);
  }

  /** Mirror alchemy_web_guest::opaque_payload_preview (label + RGB). */
  function opaquePayloadPreview(payload) {
    var label;
    if (!payload || payload.length === 0) {
      label = "(empty)";
    } else {
      // Mirror Rust char::is_control (keep TAB/LF); iterate code points via for…of.
      var raw = new TextDecoder("utf-8", { fatal: false }).decode(payload);
      var printable = "";
      var chars = Array.from(raw);
      var i;
      for (i = 0; i < chars.length; i++) {
        var ch = chars[i];
        var c = ch.codePointAt(0);
        var isControl =
          (c <= 0x1f && c !== 0x09 && c !== 0x0a) ||
          c === 0x7f ||
          (c >= 0x80 && c <= 0x9f);
        printable += isControl ? "\uFFFD" : ch;
      }
      var outChars = Array.from(printable);
      if (outChars.length > PREVIEW_LABEL_MAX_CHARS) {
        label = outChars.slice(0, PREVIEW_LABEL_MAX_CHARS).join("") + "\u2026";
      } else {
        label = printable;
      }
    }
    var h = 0x811c9dc5;
    var j;
    for (j = 0; j < (payload ? payload.length : 0); j++) {
      h ^= payload[j];
      h = Math.imul(h, 0x01000193);
    }
    h = h >>> 0;
    return {
      label: label,
      fillRgb: [
        64 + ((h & 0xff) >>> 1),
        64 + (((h >>> 8) & 0xff) >>> 1),
        64 + (((h >>> 16) & 0xff) >>> 1),
      ],
    };
  }

  function paintLivePreview(framePayload, snapPayload) {
    var canvas = document.getElementById("live-preview");
    if (!canvas || !canvas.getContext) {
      return false;
    }
    var ctx = canvas.getContext("2d");
    if (!ctx) {
      return false;
    }
    canvas.hidden = false;
    var w = canvas.width;
    var h = canvas.height;
    var mid = (h / 2) | 0;
    var frame = opaquePayloadPreview(framePayload);
    var snap = opaquePayloadPreview(snapPayload);
    ctx.fillStyle =
      "rgb(" +
      frame.fillRgb[0] +
      "," +
      frame.fillRgb[1] +
      "," +
      frame.fillRgb[2] +
      ")";
    ctx.fillRect(0, 0, w, mid);
    ctx.fillStyle =
      "rgb(" +
      snap.fillRgb[0] +
      "," +
      snap.fillRgb[1] +
      "," +
      snap.fillRgb[2] +
      ")";
    ctx.fillRect(0, mid, w, h - mid);
    ctx.fillStyle = "#fff";
    ctx.font = "16px sans-serif";
    ctx.fillText("frame: " + frame.label, 12, 28);
    ctx.fillText("snapshot: " + snap.label, 12, mid + 28);
    return true;
  }

  /**
   * Single-reader frame pump: at most one outstanding `reader.read()`.
   * Timeouts never orphan a second read on the same stream (x0165 🔴 fix).
   */
  function createFramePump(reader, alreadyFramed) {
    var queue = [];
    var waiters = [];
    var looping = false;
    var closed = false;
    var err = null;

    function deliver() {
      while (waiters.length > 0) {
        if (err) {
          waiters.shift().reject(err);
          continue;
        }
        if (queue.length > 0) {
          waiters.shift().resolve(queue.shift());
          continue;
        }
        if (closed) {
          waiters.shift().resolve(null);
          continue;
        }
        break;
      }
    }

    function ensureLoop() {
      if (looping || closed || err) {
        return;
      }
      looping = true;
      (async function () {
        try {
          while (!closed && !err) {
            var chunk = await reader.read();
            if (closed) {
              break;
            }
            if (chunk.done) {
              closed = true;
              break;
            }
            queue.push(alreadyFramed ? chunk.value : decodeSpaceFrame(new Uint8Array(chunk.value)));
            deliver();
          }
        } catch (e) {
          if (!closed) {
            err = e;
          }
        } finally {
          looping = false;
          deliver();
        }
      })();
    }

    return {
      nextFrame: function (deadlineMs) {
        ensureLoop();
        return new Promise(function (resolve, reject) {
          if (err) {
            reject(err);
            return;
          }
          if (queue.length > 0) {
            resolve(queue.shift());
            return;
          }
          if (closed) {
            resolve(null);
            return;
          }
          var settled = false;
          var entry = {
            resolve: function (frame) {
              if (!settled) {
                settled = true;
                clearTimeout(timer);
                resolve(frame);
              }
            },
            reject: function (e) {
              if (!settled) {
                settled = true;
                clearTimeout(timer);
                reject(e);
              }
            },
          };
          var timer = setTimeout(function () {
            if (settled) {
              return;
            }
            settled = true;
            var idx = waiters.indexOf(entry);
            if (idx >= 0) {
              waiters.splice(idx, 1);
            }
            resolve(null);
          }, Math.max(0, deadlineMs - Date.now()));
          waiters.push(entry);
          ensureLoop();
        });
      },
      waitForKind: async function (wantKind, deadlineMs) {
        while (Date.now() < deadlineMs) {
          var frame = await this.nextFrame(deadlineMs);
          if (!frame) {
            return null;
          }
          if (frame.kind === wantKind) {
            return frame.payload.slice();
          }
        }
        return null;
      },
      /** Stop background reads (datagram one-shot; call after wait completes). */
      abort: function () {
        closed = true;
        queue.length = 0;
        try {
          reader.cancel();
        } catch (_) {
          /* ignore */
        }
        deliver();
      },
    };
  }

  async function generateSessionKey() {
    if (!window.crypto || !crypto.subtle) {
      throw new Error("SubtleCrypto unavailable");
    }
    var pair = await crypto.subtle.generateKey("Ed25519", false, ["sign", "verify"]);
    var pubRaw = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
    if (pubRaw.length !== 32) {
      throw new Error("session_pub length " + pubRaw.length);
    }
    return {
      privateKey: pair.privateKey,
      publicKey: pair.publicKey,
      sessionPub: pubRaw,
      sessionPubB64: bytesToBase64Url(pubRaw),
    };
  }

  function leasePopSigningBytes(sub, roomId, jti, ts, nonce) {
    var head = utf8Bytes(LEASE_POP_PREFIX + sub + "|" + roomId + "|" + jti + "|" + ts + "|");
    return concatBytes([head, nonce]);
  }

  async function signLeasePop(sessionSk, sub, roomId, jti, ts, nonce) {
    var msg = leasePopSigningBytes(sub, roomId, jti, ts, nonce);
    var sig = new Uint8Array(await crypto.subtle.sign("Ed25519", sessionSk.privateKey, msg));
    if (sig.length !== 64) {
      throw new Error("sig length " + sig.length);
    }
    return sig;
  }

  async function buildLeaseRenewFrame(sessionSk, sub, roomId, jti, ts, nonce) {
    var sig = await signLeasePop(sessionSk, sub, roomId, jti, ts, nonce);
    var payload = concatBytes([
      sessionSk.sessionPub,
      encodeBe64(ts),
      new Uint8Array([nonce.length]),
      nonce,
      sig,
    ]);
    return encodeSpaceFrame(KIND_LEASE_RENEW, payload);
  }

  function decodeLeaseRenewAck(payload) {
    if (!payload || payload.length < 6) {
      throw new Error("lease_ack_truncated");
    }
    var status = payload[0];
    var expiresIn =
      ((payload[1] << 24) | (payload[2] << 16) | (payload[3] << 8) | payload[4]) >>> 0;
    var reasonLen = payload[5];
    var need = 6 + reasonLen;
    if (payload.length < need) {
      throw new Error("lease_ack_truncated");
    }
    if (payload.length > need) {
      throw new Error("lease_ack_trailing");
    }
    var reason =
      reasonLen > 0 ? new TextDecoder().decode(payload.subarray(6, need)) : "";
    return { status: status, expiresIn: expiresIn, reason: reason };
  }

  /** Mirror alchemy_web_guest::LeaseRenewScheduler (injected now). */
  function LeaseRenewScheduler(startedAtUnix, hintSecs) {
    this.nextRenewAt = startedAtUnix + (hintSecs || RENEW_HINT_SECS);
    this.hintSecs = hintSecs || RENEW_HINT_SECS;
    this.inflight = false;
  }
  LeaseRenewScheduler.prototype.due = function (nowUnix) {
    return !this.inflight && nowUnix >= this.nextRenewAt;
  };
  LeaseRenewScheduler.prototype.markRenewed = function (renewedAtUnix) {
    this.inflight = false;
    this.nextRenewAt = renewedAtUnix + this.hintSecs;
  };
  LeaseRenewScheduler.prototype.clearInflight = function () {
    this.inflight = false;
  };

  /**
   * S0 login — remember_me always false; refresh_token never stored (x0165 / login_s0).
   */
  async function loginS0(authBase, identifier, password, fetchImpl) {
    var doFetch = fetchImpl || fetch;
    var url = String(authBase).replace(/\/+$/, "") + AUTH_LOGIN_PATH;
    var body = JSON.stringify({
      identifier: identifier,
      password: password,
      remember_me: false,
    });
    var res = await doFetch(url, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: body,
    });
    if (!res.ok) {
      throw new Error("login_http_" + res.status);
    }
    var json = await res.json();
    if (!json || typeof json.access_token !== "string" || !json.access_token) {
      throw new Error("login_missing_access_token");
    }
    // Intentionally drop refresh_token if present (S0).
    return { accessToken: json.access_token };
  }

  async function fetchGuestTokens(worldBase, roomId, accessToken, sessionPubB64, fetchImpl) {
    var doFetch = fetchImpl || fetch;
    var url =
      String(worldBase).replace(/\/+$/, "") +
      "/api/v1/rooms/" +
      encodeURIComponent(roomId) +
      "/tokens";
    var body = JSON.stringify({
      role: "guest",
      session_pub: sessionPubB64,
    });
    var res = await doFetch(url, {
      method: "POST",
      headers: {
        Authorization: "Bearer " + accessToken,
        "Content-Type": "application/json",
      },
      body: body,
    });
    if (!res.ok) {
      throw new Error("tokens_http_" + res.status);
    }
    var json = await res.json();
    if (!json || typeof json.token !== "string" || !json.token) {
      throw new Error("tokens_missing_token");
    }
    if (typeof json.room_key !== "string" || !json.room_key) {
      throw new Error("tokens_missing_room_key");
    }
    if (
      typeof json.wt_ticket !== "string" ||
      !json.wt_ticket ||
      typeof json.wt_endpoint !== "string" ||
      !json.wt_endpoint
    ) {
      throw new Error("tokens_missing_wt");
    }
    if (typeof json.wire_cap !== "string" || !json.wire_cap) {
      throw new Error("tokens_missing_wire_cap");
    }
    var rid = typeof json.room_id === "string" && json.room_id ? json.room_id : roomId;
    if (rid !== roomId) {
      throw new Error("tokens_room_id_mismatch");
    }
    return {
      roomToken: json.token,
      roomKey: json.room_key,
      roomKeyEpoch: json.room_key_epoch,
      wtTicket: json.wt_ticket,
      wtEndpoint: json.wt_endpoint,
      roomId: rid,
      wireCap: json.wire_cap,
    };
  }

  function stubFetchFactory() {
    return function (url, opts) {
      var body = (opts && opts.body) || "";
      return Promise.resolve().then(function () {
        if (String(url).indexOf(AUTH_LOGIN_PATH) !== -1) {
          if (String(body).indexOf('"remember_me":false') === -1) {
            throw new Error("stub_login_requires_remember_me_false");
          }
          if (String(body).indexOf('"remember_me":true') !== -1) {
            throw new Error("stub_login_forbids_remember_me_true");
          }
          return {
            ok: true,
            status: 200,
            json: function () {
              return Promise.resolve({
                access_token: "stub-access",
                refresh_token: "stub-refresh-must-be-dropped",
              });
            },
          };
        }
        if (String(url).indexOf("/tokens") !== -1) {
          var header = bytesToBase64Url(utf8Bytes(JSON.stringify({ alg: "none" })));
          var payload = bytesToBase64Url(
            utf8Bytes(
              JSON.stringify({
                sub: "stub-sub",
                jti: "stub-jti",
                room_id: "stub-room",
                aud: "https://127.0.0.1:4433/wt",
              })
            )
          );
          var ticket = header + "." + payload + ".stub";
          return {
            ok: true,
            status: 200,
            json: function () {
              return Promise.resolve({
                token: "stub-room-token",
                room_key: "stub-room-key",
                wt_ticket: ticket,
                wt_endpoint: "https://127.0.0.1:4433/wt",
                room_id: "stub-room",
                wire_cap: "wirecap01abcdef",
              });
            },
          };
        }
        return { ok: false, status: 404, json: function () {
          return Promise.resolve({});
        } };
      });
    };
  }

  /**
   * Build RAM guest session via S0 login + tokens. Never persists secrets.
   * Returns { sessionSk, access, secrets, wt, claims }.
   */
  async function materializeS0Session(opts) {
    var sessionSk = await generateSessionKey();
    var access = await loginS0(
      opts.authBase,
      opts.identifier,
      opts.password,
      opts.fetchImpl
    );
    var tokens = await fetchGuestTokens(
      opts.worldBase,
      opts.roomId,
      access.accessToken,
      sessionSk.sessionPubB64,
      opts.fetchImpl
    );
    var claims = decodeJwtPayload(tokens.wtTicket);
    return {
      sessionSk: sessionSk,
      access: access,
      secrets: {
        roomToken: tokens.roomToken,
        roomKey: tokens.roomKey,
        roomKeyEpoch: tokens.roomKeyEpoch,
      },
      wt: {
        wtTicket: tokens.wtTicket,
        wtEndpoint: tokens.wtEndpoint,
        roomId: tokens.roomId,
        wireCap: tokens.wireCap,
      },
      claims: claims,
    };
  }

  async function runLeaseLoop(ctx) {
    var writer = ctx.writer;
    var controlPump = ctx.controlPump;
    var sessionSk = ctx.sessionSk;
    var sub = ctx.sub;
    var roomId = ctx.roomId;
    var jti = ctx.jti;
    var hint = ctx.hintSecs || RENEW_HINT_SECS;
    var sched = new LeaseRenewScheduler(Math.floor(Date.now() / 1000), hint);
    var stopped = false;
    var tickBusy = false;
    var timer = null;

    function stopLease(reasonStatus) {
      stopped = true;
      if (timer !== null) {
        clearInterval(timer);
        timer = null;
      }
      if (reasonStatus) {
        setStatus(reasonStatus);
      }
    }

    async function tick() {
      if (stopped || tickBusy) {
        return;
      }
      var now = Math.floor(Date.now() / 1000);
      if (!sched.due(now)) {
        return;
      }
      // Latch before any await (mirrors LeaseRenewScheduler::build_due_frame).
      sched.inflight = true;
      tickBusy = true;
      var nonce = crypto.getRandomValues(new Uint8Array(8));
      var frame;
      try {
        frame = await buildLeaseRenewFrame(sessionSk, sub, roomId, jti, now, nonce);
        await writer.write(frame);
        var ackPayload = await controlPump.waitForKind(
          KIND_LEASE_RENEW_ACK,
          Date.now() + 5000
        );
        if (!ackPayload) {
          sched.clearInflight();
          // Demo bin (no spk_hash) often closes instead of soft-deny ACK.
          showDiag("lease_denied");
          stopLease(
            "Lease renew: no ACK / connection closed (Gateway may lack spk_hash). Stopped."
          );
          return;
        }
        var ack = decodeLeaseRenewAck(ackPayload);
        if (ack.status === LEASE_ACK_OK) {
          sched.markRenewed(Math.floor(Date.now() / 1000));
          setStatus(
            "Lease renew OK (expires_in=" +
              ack.expiresIn +
              "). Next in ~" +
              sched.hintSecs +
              "s."
          );
        } else if (ack.status === LEASE_ACK_DENIED) {
          sched.clearInflight();
          showDiag("lease_denied");
          stopLease(null);
        } else {
          sched.clearInflight();
          stopLease("Lease ACK status=" + ack.status + " reason=" + ack.reason);
        }
      } catch (err) {
        sched.clearInflight();
        showDiag("lease_denied");
        stopLease(
          "Lease renew failed: " + String(err && err.message ? err.message : err)
        );
      } finally {
        tickBusy = false;
      }
    }

    timer = setInterval(function () {
      tick().catch(function () {
        /* ignore */
      });
    }, 1000);
    ctx.stopLease = function () {
      stopLease(null);
    };
    // Immediate due check (short-hint demos).
    await tick();
  }

  async function connectAndJoin(wtUrl, ticket, certhash, afterAuth) {
    if (typeof WebTransport === "undefined") {
      showDiag("udp_unreachable");
      return null;
    }
    setStatus("Connecting WebTransport…");
    var hashBytes = base64UrlToBytes(certhash);
    var transport;
    try {
      transport = new WebTransport(wtUrl, {
        protocols: [WT_PROTOCOL_PIN],
        serverCertificateHashes: [
          {
            algorithm: "sha-256",
            value: hashBytes.buffer.slice(
              hashBytes.byteOffset,
              hashBytes.byteOffset + hashBytes.byteLength
            ),
          },
        ],
      });
      await transport.ready;
    } catch (err) {
      var detail = String(err && err.message ? err.message : err);
      setStatus(
        "WebTransport connect failed (UDP/QUIC, cert hash, or Gateway rejected protocols/Origin). See console. " +
          detail
      );
      if (/protocol|mismatch|403|forbidden/i.test(detail)) {
        showDiag("protocol_mismatch");
      } else {
        showDiag("udp_unreachable");
      }
      return null;
    }

    try {
      var stream = await transport.createBidirectionalStream();
      var writer = stream.writable.getWriter();
      var reader = stream.readable.getReader();
      var framing = await import("./wt-room-transport.mjs");
      // One control-stream pump for snapshot + lease (never race two .read()).
      var controlPump = createFramePump(framing.streamFrameReader(reader), true);
      var ticketFrame = encodeSpaceFrame(KIND_AUTH_TICKET, utf8Bytes(ticket));
      await writer.write(ticketFrame);
      setStatus("Ticket sent; waiting for auth…");
      if (!(await controlPump.waitForKind(framing.kind.ready, Date.now() + 12000))) {
        throw new Error("Gateway join timeout");
      }

      var intent = encodeSpaceFrame(KIND_INPUT, utf8Bytes("browser-intent-1"));
      await transport.datagrams.writable.getWriter().write(intent);
      setStatus("Intent sent; requesting snapshot…");

      var snap = encodeSpaceFrame(KIND_SNAPSHOT_QUERY, new Uint8Array(0));
      await writer.write(snap);

      var deadline = Date.now() + 5000;
      var dgramReader = transport.datagrams.readable.getReader();
      var dgramPump = createFramePump(dgramReader);
      var settled = [null, null];
      try {
        settled = await Promise.all([
          controlPump.waitForKind(KIND_SNAPSHOT_QUERY, deadline),
          dgramPump.waitForKind(KIND_FRAME_DELTA, deadline),
        ]);
      } finally {
        // S0 keeps WT open for lease — must stop datagram pump or it queues forever.
        dgramPump.abort();
      }
      var snapPayload = settled[0];
      var framePayload = settled[1];

      if (framePayload && snapPayload) {
        var painted = paintLivePreview(framePayload, snapPayload);
        setStatus(
          painted
            ? "Live join OK: canvas shows frame + snapshot (opaque preview)."
            : "Live join OK: payloads received but canvas unavailable."
        );
      } else {
        setStatus(
          "Live join partial (frame=" +
            !!framePayload +
            " snapshot=" +
            !!snapPayload +
            "). Host must put frame/snapshot on the room bus."
        );
      }

      if (typeof afterAuth === "function") {
        await afterAuth({
          transport: transport,
          writer: writer,
          controlPump: controlPump,
        });
      } else {
        transport.close();
      }
      return {
        transport: transport,
        writer: writer,
        controlPump: controlPump,
      };
    } catch (err) {
      showDiag("auth_failed");
      try {
        transport.close();
      } catch (_) {
        /* ignore */
      }
      return null;
    }
  }

  async function runLiveJoin() {
    var wtUrl = param("wt");
    var ticket = param("ticket");
    var certhash = param("certhash");
    if (!wtUrl || !ticket || !certhash) {
      setStatus(
        "Live join needs ?live=1&wt=…&ticket=…&certhash=… (see static/README.md)."
      );
      return;
    }
    await connectAndJoin(wtUrl, ticket, certhash, null);
  }

  async function runS0StubOnly() {
    setStatus("S0 stub: generating session_sk…");
    var session = await materializeS0Session({
      authBase: "https://auth.stub.invalid",
      worldBase: "https://world.stub.invalid",
      roomId: "stub-room",
      identifier: "stub@example.com",
      password: "stub-password",
      fetchImpl: stubFetchFactory(),
    });
    // Prove refresh was not retained on the RAM session object.
    if (session.access.refreshToken || session.access.refresh_token) {
      throw new Error("S0 must not retain refresh_token");
    }
    var now = 1_700_000_400;
    var nonce = utf8Bytes("web-guest");
    var frame = await buildLeaseRenewFrame(
      session.sessionSk,
      String(session.claims.sub || "stub-sub"),
      String(session.claims.room_id || session.wt.roomId),
      String(session.claims.jti || "stub-jti"),
      now,
      nonce
    );
    if (frame.length < 6 || frame[0] !== 0x00 || frame[1] !== 0x16) {
      throw new Error("lease frame kind mismatch");
    }
    setStatus(
      "S0 stub OK: session_sk in RAM; lease renew frame built (" +
        frame.length +
        " bytes). refresh dropped."
    );
    return session;
  }

  async function runS0Join(opts) {
    var certhash = opts.certhash || param("certhash");
    var wtOverride = opts.wt || param("wt");
    var hintParam = param("lease_hint");
    var hintSecs = hintParam ? Math.max(1, parseInt(hintParam, 10) || RENEW_HINT_SECS) : RENEW_HINT_SECS;

    setStatus("S0: login…");
    var session = await materializeS0Session(opts);
    setStatus("S0: tokens OK; joining WT…");

    var wtUrl = wtOverride || session.wt.wtEndpoint;
    if (!certhash) {
      setStatus(
        "S0 session ready (ticket in RAM). Add &certhash=… to join WebTransport."
      );
      return;
    }

    var sub = String(session.claims.sub || "");
    var jti = String(session.claims.jti || "");
    var roomId = String(session.claims.room_id || session.wt.roomId || "");
    if (!sub || !jti || !roomId) {
      setStatus("S0: ticket claims missing sub/jti/room_id for lease PoP.");
      return;
    }

    teardownActiveS0();
    await connectAndJoin(wtUrl, session.wt.wtTicket, certhash, async function (conn) {
      setStatus("S0 join OK; starting lease scheduler (hint=" + hintSecs + "s)…");
      var leaseCtx = {
        writer: conn.writer,
        controlPump: conn.controlPump,
        sessionSk: session.sessionSk,
        sub: sub,
        roomId: roomId,
        jti: jti,
        hintSecs: hintSecs,
      };
      await runLeaseLoop(leaseCtx);
      activeS0 = {
        transport: conn.transport,
        stopLease: leaseCtx.stopLease,
      };
    });
  }

  async function runRealRoomJoin(roomId, identifier, password) {
    var certhash = param("certhash");
    if (!certhash) throw new Error("起動スクリプトが印字した URL を開いてください");
    setStatus("実 Auth にログインしています…");
    var session = await materializeS0Session({
      authBase: location.origin,
      worldBase: location.origin,
      roomId: roomId,
      identifier: identifier,
      password: password,
      fetchImpl: function (url, opts) {
        return fetch(url, Object.assign({}, opts, {
          credentials: "same-origin", redirect: "error", cache: "no-store",
        }));
      },
    });
    if (!Number.isSafeInteger(session.secrets.roomKeyEpoch) || session.secrets.roomKeyEpoch < 0 ||
        typeof session.claims.sub !== "string" || !session.claims.sub ||
        typeof session.claims.jti !== "string" || !session.claims.jti) {
      throw new Error("World のルーム資格情報が不完全です");
    }
    // The browser keeps the private key in WebCrypto and hands only detached
    // signatures to the wire adapter. The Gateway sees only ticket/opaque bytes.
    var browser = await import("./room-guest.mjs");
    var canvas = document.getElementById("room-view");
    document.getElementById("room-controls").hidden = false;
    activeS0 = await browser.connectRoom({
      session: session,
      certhash: certhash,
      expectedEndpoint: param("wt"),
      canvas: canvas,
      status: setStatus,
      renew: {
        intervalMs: RENEW_HINT_SECS * 1000,
        payload: async function () {
          var frame = await buildLeaseRenewFrame(
            session.sessionSk, session.claims.sub, roomId, session.claims.jti,
            Math.floor(Date.now() / 1000), crypto.getRandomValues(new Uint8Array(8))
          );
          return frame.subarray(6);
        },
        accepts: function (ack) { return decodeLeaseRenewAck(ack).status === LEASE_ACK_OK; },
      },
    });
  }

  function showS0Panel() {
    var panel = document.getElementById("s0-panel");
    if (panel) {
      panel.hidden = false;
    }
    var authInput = document.getElementById("s0-auth");
    var worldInput = document.getElementById("s0-world");
    var roomInput = document.getElementById("s0-room");
    if (realRoomEnabled()) {
      authInput.parentElement.hidden = true;
      worldInput.parentElement.hidden = true;
    } else {
      if (authInput && param("auth")) {
        authInput.value = param("auth");
      }
      if (worldInput && param("world")) {
        worldInput.value = param("world");
      }
    }
    if (roomInput && param("room")) {
      roomInput.value = param("room");
    }
  }

  /** At most one live S0 WT + lease loop (re-join replaces the previous). */
  var activeS0 = null;

  function teardownActiveS0() {
    if (!activeS0) {
      return;
    }
    try {
      if (typeof activeS0.stop === "function") {
        activeS0.stop();
      }
      if (typeof activeS0.stopLease === "function") {
        activeS0.stopLease();
      }
    } catch (_) {
      /* ignore */
    }
    try {
      if (activeS0.transport) {
        activeS0.transport.close();
      }
    } catch (_) {
      /* ignore */
    }
    activeS0 = null;
  }

  function bindS0Form() {
    var btn = document.getElementById("s0-join");
    if (!btn) {
      return;
    }
    var joining = false;
    btn.addEventListener("click", function () {
      if (joining) {
        return;
      }
      var authBase = (document.getElementById("s0-auth") || {}).value || param("auth");
      var worldBase = (document.getElementById("s0-world") || {}).value || param("world");
      var roomId = (document.getElementById("s0-room") || {}).value || param("room");
      var identifier = (document.getElementById("s0-id") || {}).value || "";
      var passwordInput = document.getElementById("s0-pw");
      var password = passwordInput ? passwordInput.value : "";
      var real = realRoomEnabled();
      if ((!real && (!authBase || !worldBase)) || !roomId || !identifier || !password) {
        setStatus(real ? "ルーム ID とログイン情報を入力してください。" :
          "S0 needs auth, world, room, identifier, and password.");
        return;
      }
      joining = true;
      btn.disabled = true;
      teardownActiveS0();
      var join = real ? runRealRoomJoin(roomId, identifier, password) : runS0Join({
        authBase: authBase,
        worldBase: worldBase,
        roomId: roomId,
        identifier: identifier,
        password: password,
        fetchImpl: fetch,
      });
      passwordInput.value = "";
      join
        .catch(function (err) {
          if (real) {
            setStatus("実ルーム: " + String(err && err.message ? err.message : err));
          } else {
            setStatus("S0 failed: " + String(err && err.message ? err.message : err));
            showDiag("auth_failed");
          }
        })
        .finally(function () {
          joining = false;
          btn.disabled = false;
        });
    });
  }

  var reloadBtn = document.getElementById("reload");
  window.addEventListener("pagehide", teardownActiveS0);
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
    return;
  }
  if (param("s0") === "1") {
    bindS0Form();
    if (!realRoomEnabled() && param("stub") === "1") {
      runS0StubOnly()
        .then(function (session) {
          if (!(param("certhash") && (param("wt") || (session && session.wt)))) {
            return;
          }
          // Reuse the stub session (same session_sk / ticket) — do not rematerialize.
          var wtUrl = param("wt") || session.wt.wtEndpoint;
          var certhash = param("certhash");
          var hintParam = param("lease_hint");
          var hintSecs = hintParam
            ? Math.max(1, parseInt(hintParam, 10) || RENEW_HINT_SECS)
            : RENEW_HINT_SECS;
          var sub = String(session.claims.sub || "stub-sub");
          var jti = String(session.claims.jti || "stub-jti");
          var roomId = String(session.claims.room_id || session.wt.roomId);
          teardownActiveS0();
          return connectAndJoin(wtUrl, session.wt.wtTicket, certhash, async function (conn) {
            setStatus("S0 stub join OK; starting lease scheduler (hint=" + hintSecs + "s)…");
            var leaseCtx = {
              writer: conn.writer,
              controlPump: conn.controlPump,
              sessionSk: session.sessionSk,
              sub: sub,
              roomId: roomId,
              jti: jti,
              hintSecs: hintSecs,
            };
            await runLeaseLoop(leaseCtx);
            activeS0 = {
              transport: conn.transport,
              stopLease: leaseCtx.stopLease,
            };
          });
        })
        .catch(function (err) {
          setStatus("S0 stub failed: " + String(err && err.message ? err.message : err));
        });
      return;
    }
    showS0Panel();
    setStatus(realRoomEnabled() ?
      "Windows Client で立てたルーム ID と Guest のログイン情報を入力してください。" :
      "S0 panel ready. Fill identifier/password (never put password in the URL), then Join.");
    return;
  }
  if (param("live") === "1") {
    runLiveJoin();
  }
})();
