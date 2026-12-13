/**
 * x015e public-edge shell + x015f/x0160 live WT + x0164 canvas preview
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
 * Machine keys match protocol WtCloseCode::as_str (plus client-local udp_unreachable).
 * Keep MESSAGES keys in lockstep with alchemy_web_guest::PublicEdgeReason::as_str
 * (CI greps keys; English copy may drift until a single generator exists).
 *
 * Trusted Types: policy name reserved for future adapters that assign to HTML/
 * script sinks. This shell only uses textContent / addEventListener / canvas 2D
 * (no HTML sinks).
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

  function utf8Bytes(str) {
    return new TextEncoder().encode(str);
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
   * Read frames from one stream until `wantKind` or `deadlineMs`.
   * Resolves with payload Uint8Array on match, or null on miss/timeout.
   * Only one outstanding reader.read() — never race two reads on the same stream.
   */
  function waitForKind(reader, wantKind, deadlineMs) {
    return new Promise(function (resolve) {
      var done = false;
      var timer = setTimeout(function () {
        if (!done) {
          done = true;
          resolve(null);
        }
      }, Math.max(0, deadlineMs - Date.now()));

      (async function () {
        try {
          while (!done) {
            var chunk = await reader.read();
            if (done) {
              return;
            }
            if (chunk.done) {
              done = true;
              clearTimeout(timer);
              resolve(null);
              return;
            }
            var decoded = decodeSpaceFrame(new Uint8Array(chunk.value));
            if (decoded.kind === wantKind) {
              done = true;
              clearTimeout(timer);
              resolve(decoded.payload.slice());
              return;
            }
          }
        } catch (_) {
          if (!done) {
            done = true;
            clearTimeout(timer);
            resolve(null);
          }
        }
      })();
    });
  }

  async function runLiveJoin() {
    if (typeof WebTransport === "undefined") {
      showDiag("udp_unreachable");
      return;
    }
    var wtUrl = param("wt");
    var ticket = param("ticket");
    var certhash = param("certhash");
    if (!wtUrl || !ticket || !certhash) {
      setStatus(
        "Live join needs ?live=1&wt=…&ticket=…&certhash=… (see static/README.md)."
      );
      return;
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
      // Prefer protocol_mismatch copy when the message hints at it; else UDP.
      if (/protocol|mismatch|403|forbidden/i.test(detail)) {
        showDiag("protocol_mismatch");
      } else {
        showDiag("udp_unreachable");
      }
      return;
    }

    try {
      var stream = await transport.createBidirectionalStream();
      var writer = stream.writable.getWriter();
      var reader = stream.readable.getReader();
      var ticketFrame = encodeSpaceFrame(KIND_AUTH_TICKET, utf8Bytes(ticket));
      await writer.write(ticketFrame);
      setStatus("Ticket sent; waiting for auth…");
      // Wait briefly for Gateway auth before Intent / snapshot (pre-auth Datagram is discarded).
      await new Promise(function (resolve) {
        setTimeout(resolve, 200);
      });

      var intent = encodeSpaceFrame(KIND_INPUT, utf8Bytes("browser-intent-1"));
      await transport.datagrams.writable.getWriter().write(intent);
      setStatus("Intent sent; requesting snapshot…");

      var snap = encodeSpaceFrame(KIND_SNAPSHOT_QUERY, new Uint8Array(0));
      await writer.write(snap);

      // Different streams may be waited in parallel; never race two .read() on one stream.
      var deadline = Date.now() + 5000;
      var dgramReader = transport.datagrams.readable.getReader();
      var settled = await Promise.all([
        waitForKind(reader, KIND_SNAPSHOT_QUERY, deadline),
        waitForKind(dgramReader, KIND_FRAME_DELTA, deadline),
      ]);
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
      transport.close();
    } catch (err) {
      showDiag("auth_failed");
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
    return;
  }
  if (param("live") === "1") {
    runLiveJoin();
  }
})();
