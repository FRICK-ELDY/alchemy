import { controlChannel, decodeDatagram, encodeFrame, kind, streamFrameReader } from "./wt-room-transport.mjs";

const EMPTY = new Uint8Array(0);
const UTF8 = new TextEncoder();
const JWT_JSON = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
const PACE_MS = 67;
const ROOM_READY_MS = 15000;
const INPUT_ACK_TIMEOUT_MS = 5000;
const RECOVERY_MAX_FRAMES = 32;
const RECOVERY_MAX_BYTES = 2 * 1024 * 1024;
const KNOWN_FRAME_DROPS = new Set([
  "frame_stale", "room_aead_open", "frame_decode", "frame_signature", "frame_pose",
]);
const MOVE_KEYS = new Map([
  ["KeyW", "up"], ["ArrowUp", "up"], ["KeyS", "down"], ["ArrowDown", "down"],
  ["KeyA", "left"], ["ArrowLeft", "left"], ["KeyD", "right"], ["ArrowRight", "right"],
]);

function base64UrlBytes(part) {
  if (!/^[A-Za-z0-9_-]+$/.test(part)) throw new Error("invalid base64url");
  return Uint8Array.from(atob(part.replace(/-/g, "+").replace(/_/g, "/")), c => c.charCodeAt(0));
}

function errorText(error) {
  return error instanceof Error ? error.message : String(error);
}

function after(ms, signal) {
  return new Promise((resolve, reject) => {
    signal.throwIfAborted();
    const timer = setTimeout(() => {
      signal.removeEventListener("abort", cancel);
      resolve();
    }, ms);
    function cancel() {
      clearTimeout(timer);
      reject(signal.reason);
    }
    signal.addEventListener("abort", cancel, { once: true });
  });
}

function before(promise, ms, message) {
  let timer;
  const deadline = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(message)), ms);
  });
  return Promise.race([promise, deadline]).finally(() => clearTimeout(timer));
}

// RS256 is verified by WebCrypto over the exact JWS signing input. The original
// payload text goes to Rust so room/gen/revision/expiry comparisons keep u64 precision.
export function worldJwtVerifier(signal, fetchImpl = fetch, cryptoImpl = crypto.subtle) {
  let keys;
  async function fetchKeys() {
    const res = await fetchImpl("/.well-known/jwks.json", {
      cache: "no-store", credentials: "same-origin", redirect: "error", signal,
    });
    if (!res.ok) throw new Error("World JWKS unavailable");
    const result = await res.json();
    if (!Array.isArray(result.keys) || result.keys.length > 64) throw new Error("invalid World JWKS");
    return result.keys;
  }
  async function findKey(kid) {
    if (!keys) keys = await fetchKeys();
    const candidates = keys.filter(jwk => jwk.kid === kid);
    if (candidates.length > 1) throw new Error("ambiguous World key");
    const jwk = candidates[0];
    if (!jwk || jwk.kty !== "RSA" || (jwk.alg && jwk.alg !== "RS256") || (jwk.use && jwk.use !== "sig")) {
      return null;
    }
    return cryptoImpl.importKey("jwk", jwk, { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" }, false, ["verify"]);
  }
  return async function verify(compact) {
    const parts = compact.split(".");
    if (parts.length !== 3 || compact.length > 16 * 1024) throw new Error("invalid World JWT");
    const header = JSON.parse(JWT_JSON.decode(base64UrlBytes(parts[0])));
    if (header.alg !== "RS256" || typeof header.kid !== "string" ||
        !header.kid || header.crit !== undefined || header.b64 !== undefined) {
      throw new Error("unsupported World JWT header");
    }
    const signature = base64UrlBytes(parts[2]);
    const signingBytes = UTF8.encode(parts[0] + "." + parts[1]);
    async function valid() {
      const key = await findKey(header.kid);
      return key && cryptoImpl.verify("RSASSA-PKCS1-v1_5", key, signature, signingBytes);
    }
    if (!(await valid())) {
      // An existing session can outlive a key rotation. Retry once with current JWKS.
      keys = await fetchKeys();
      if (!(await valid())) throw new Error("World JWT signature rejected");
    }
    return JWT_JSON.decode(base64UrlBytes(parts[1]));
  };
}

function createRoomView(canvas, status, signal) {
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("Canvas 2D unavailable");
  const poses = new Map();
  const pressed = new Set();
  let centerX = 0;
  let centerZ = 0;
  let scale = 1;
  let drawPending = false;
  let tick;
  let ownSlot;
  let ack;
  canvas.hidden = false;
  for (const field of ["hostTick", "entities", "guestAck", "guestX", "guestZ"]) delete canvas.dataset[field];
  canvas.dataset.roomState = "joining";
  canvas.addEventListener("keydown", event => {
    if (!MOVE_KEYS.has(event.code)) return;
    event.preventDefault();
    pressed.add(event.code);
  }, { signal });
  canvas.addEventListener("keyup", event => pressed.delete(event.code), { signal });
  canvas.addEventListener("blur", () => pressed.clear(), { signal });
  window.addEventListener("blur", () => pressed.clear(), { signal });
  canvas.focus();

  function draw() {
    drawPending = false;
    if (signal.aborted) return;
    const w = canvas.width;
    const h = canvas.height;
    ctx.fillStyle = "#141c25";
    ctx.fillRect(0, 0, w, h);
    for (const pose of poses.values()) {
      const x = w / 2 + (pose.x - centerX) * scale;
      const y = h / 2 + (pose.z - centerZ) * scale;
      const own = ownSlot !== undefined && pose.user_slot === ownSlot;
      ctx.fillStyle = own ? "#53e9a1" : pose.user_slot === undefined ? "#8ab8dc" : "#f4ca7a";
      const r = own ? 5 : 3;
      ctx.fillRect(x - r, y - r, 2 * r, 2 * r);
      if (own) {
        canvas.dataset.guestX = String(pose.x);
        canvas.dataset.guestZ = String(pose.z);
      }
    }
    ctx.fillStyle = "#fff";
    ctx.font = "13px sans-serif";
    ctx.fillText("Verified Host Tick " + tick + "   |   WASD / arrow keys", 10, 19);
    ctx.fillText(ack ? "Host accepted input #" + ack : "Waiting for Host to accept input", 10, 39);
  }

  function apply(frame, replace) {
    if (replace) poses.clear();
    for (const pose of frame.upserts) poses.set(pose.id, pose);
    for (const id of frame.removes) poses.delete(id);
    if (replace && poses.size) {
      let lowX = Infinity, highX = -Infinity, lowZ = Infinity, highZ = -Infinity;
      for (const { x, z } of poses.values()) {
        lowX = Math.min(lowX, x); highX = Math.max(highX, x);
        lowZ = Math.min(lowZ, z); highZ = Math.max(highZ, z);
      }
      centerX = (lowX + highX) * 0.5;
      centerZ = (lowZ + highZ) * 0.5;
      scale = (Math.min(canvas.width, canvas.height) - 48) / Math.max(12, highX - lowX, highZ - lowZ);
    }
    tick = frame.tick;
    canvas.dataset.hostTick = tick;
    canvas.dataset.entities = String(poses.size);
    if (!drawPending) {
      drawPending = true;
      requestAnimationFrame(draw);
    }
  }

  return {
    direction() {
      const directions = new Set(Array.from(pressed, key => MOVE_KEYS.get(key)));
      const x = Number(directions.has("right")) - Number(directions.has("left"));
      const z = Number(directions.has("down")) - Number(directions.has("up"));
      const length = Math.max(1, Math.hypot(x, z));
      return [x / length, z / length];
    },
    apply,
    acknowledge(slot, seq) {
      ownSlot = slot;
      ack = seq;
      if (canvas.dataset.roomState !== "active") {
        canvas.dataset.roomState = "active";
        status("実ルームに入室しました。キャンバスを選択し、WASD または方向キーで移動できます。");
      }
      canvas.dataset.guestAck = seq;
    },
  };
}

export async function connectRoom({ session, certhash, expectedEndpoint, canvas, status, renew }) {
  if (typeof WebTransport === "undefined") throw new Error("WebTransport 非対応です。Chrome を使用してください。");
  const endpoint = new URL(session.wt.wtEndpoint);
  if (endpoint.protocol !== "https:" || endpoint.href !== session.claims.aud ||
      (expectedEndpoint && endpoint.href !== expectedEndpoint)) {
    throw new Error("World と Gateway の WT endpoint が一致しません");
  }
  const hash = base64UrlBytes(certhash);
  if (hash.length !== 32) throw new Error("Gateway 証明書ハッシュが無効です");
  status("実ルーム用のクライアントを読み込んでいます…");
  const runtime = await import("./room-runtime/web_guest_room.js")
    .catch(() => { throw new Error("実ルーム用 wasm がありません。-BuildWasm で生成してください。"); });
  await runtime.default();
  const wire = new runtime.WebGuestSession(
    session.wt.roomId, session.secrets.roomKey, BigInt(session.secrets.roomKeyEpoch), session.sessionSk.sessionPub,
  );
  const abort = new AbortController();
  let wt, control, datagrams, inputTimer, leaseTimer;
  let hasSnapshot = false;
  let recovering = false;
  let deferredFrames = [];
  let deferredBytes = 0;
  let lastOwnAck = 0n;
  let lastOwnAckAt = 0;
  let sending = false;
  let lastVerified = 0;
  const seed = crypto.getRandomValues(new Uint32Array(2));
  // A random 48-bit starting sequence distinguishes Guest ACKs from native clients'
  // sequences; Host only requires strictly increasing sequences per session key.
  let sequence = ((BigInt(seed[0] & 0xffff) | 0x8000n) << 32n) | BigInt(seed[1]);
  const sent = new Set();
  const verifyWorldJwt = worldJwtVerifier(abort.signal);

  function stop(reason) {
    if (abort.signal.aborted) return;
    abort.abort();
    clearInterval(inputTimer);
    clearInterval(leaseTimer);
    deferredFrames = [];
    deferredBytes = 0;
    control?.close();
    wt?.close();
    wire.free();
    canvas.dataset.roomState = "closed";
    if (reason) status("実ルーム接続終了: " + errorText(reason));
  }

  async function getRoomSample(type, request) {
    const deadline = performance.now() + ROOM_READY_MS;
    do {
      abort.signal.throwIfAborted();
      const bytes = await control.request(type, request, type, 2500);
      if (bytes) return bytes;
      await after(200, abort.signal);
    } while (performance.now() < deadline);
    throw new Error(type === kind.manifest ? "Host の Manifest が届きません" : "Host の Snapshot が届きません");
  }

  try {
    const view = createRoomView(canvas, status, abort.signal);
    status("Gateway に接続しています…");
    wt = new WebTransport(endpoint.href, {
      protocols: ["alchemy-wt/1"],
      requireUnreliable: true,
      serverCertificateHashes: [{ algorithm: "sha-256", value: hash }],
    });
    void wt.closed.then(
      info => stop(new Error(info.reason || "Gateway が切断しました")),
      stop,
    );
    await before(wt.ready, 12000, "WebTransport の準備がタイムアウトしました");
    abort.signal.throwIfAborted();
    const stream = await wt.createBidirectionalStream();
    abort.signal.throwIfAborted();
    control = controlChannel(stream, () => {
      // Prefer the application close reason when QUIC closes at the same time.
      void before(wt.closed, 300, "WT 制御 Stream が終了しました")
        .then(info => stop(new Error(info.reason || "WT 制御 Stream が終了しました")), stop);
    });
    datagrams = wt.datagrams.writable.getWriter();

    function deferFrame(bytes) {
      if (bytes.length > RECOVERY_MAX_BYTES) return;
      let tick;
      try {
        tick = wire.verified_frame_tick(bytes);
      } catch (error) {
        if (!KNOWN_FRAME_DROPS.has(errorText(error))) stop(error);
        return;
      }
      while (deferredFrames.length >= RECOVERY_MAX_FRAMES ||
             deferredBytes + bytes.length > RECOVERY_MAX_BYTES) {
        deferredBytes -= deferredFrames.shift().bytes.length;
      }
      deferredFrames.push({ tick, bytes });
      deferredBytes += bytes.length;
    }

    function acceptFrame(bytes) {
      if (abort.signal.aborted || !hasSnapshot) return;
      if (recovering) return deferFrame(bytes);
      let frame;
      try {
        frame = JSON.parse(wire.open_frame_json(bytes));
      } catch (error) {
        if (errorText(error) === "snapshot_required") {
          recovering = true;
          deferFrame(bytes);
          void receiveSnapshot().then(() => {
            const queued = deferredFrames;
            deferredFrames = [];
            deferredBytes = 0;
            recovering = false;
            // Datagram and uni Stream can arrive in either order. The ordering
            // key is verified; open_frame_json still owns applying the watermark.
            queued.sort((a, b) => a.tick < b.tick ? -1 : Number(a.tick > b.tick));
            for (const pending of queued) acceptFrame(pending.bytes);
          }).catch(stop);
        } else if (!KNOWN_FRAME_DROPS.has(errorText(error))) {
          // A new Host key is not trusted until a full rejoin has obtained fresh credentials.
          stop(error);
        }
        return;
      }
      applyAndConfirm(frame, false);
    }

    function applyAndConfirm(frame, replace) {
      lastVerified = performance.now();
      const own = frame.acked_intent_seq.findIndex(seq => sent.has(seq));
      if (own >= 0) {
        const seq = frame.acked_intent_seq[own];
        const value = BigInt(seq);
        if (value > lastOwnAck) {
          lastOwnAck = value;
          lastOwnAckAt = performance.now();
          view.acknowledge(own, seq);
        }
      }
      view.apply(frame, replace);
    }

    async function receiveSnapshot() {
      const bytes = await getRoomSample(kind.snapshot, wire.snapshot_query());
      abort.signal.throwIfAborted();
      applyAndConfirm(JSON.parse(wire.open_snapshot_json(bytes)), true);
      hasSnapshot = true;
    }

    async function readDatagrams() {
      const reader = wt.datagrams.readable.getReader();
      try {
        while (!abort.signal.aborted) {
          const item = await reader.read();
          if (item.done) return;
          const frame = decodeDatagram(item.value);
          if (frame.kind !== kind.frame) throw new Error("unsupported WT Datagram");
          acceptFrame(frame.payload);
        }
      } finally {
        reader.releaseLock();
      }
    }

    async function readLargeFrames() {
      const incoming = wt.incomingUnidirectionalStreams.getReader();
      try {
        while (!abort.signal.aborted) {
          const item = await incoming.read();
          if (item.done) return;
          const raw = item.value.getReader();
          try {
            const reader = streamFrameReader(raw);
            const frame = await before(reader.read(), 5000, "WT uni frame timed out");
            if (frame.done || frame.value.kind !== kind.frame ||
                !(await before(reader.read(), 5000, "WT uni frame did not end")).done) {
              throw new Error("expected one Frame Delta per uni Stream");
            }
            acceptFrame(frame.value.payload);
          } finally {
            void raw.cancel().catch(() => {});
            raw.releaseLock();
          }
        }
      } finally {
        incoming.releaseLock();
      }
    }
    void readDatagrams().catch(stop);
    void readLargeFrames().catch(stop);

    status("ルームチケットを検証しています…");
    const ready = await control.request(kind.ticket, UTF8.encode(session.wt.wtTicket), kind.ready, 12000);
    if (!ready) throw new Error("Gateway の入室確認がタイムアウトしました");
    status("実 Host の Manifest と Snapshot を待っています…");
    const manifest = await getRoomSample(kind.manifest, EMPTY);
    abort.signal.throwIfAborted();
    const jwt = JSON.parse(wire.manifest_jwts(manifest));
    const seal = await verifyWorldJwt(jwt.world_seal);
    const attestation = await verifyWorldJwt(jwt.host_attestation);
    abort.signal.throwIfAborted();
    wire.accept_manifest(jwt.world_seal, jwt.host_attestation, seal, attestation, BigInt(Math.floor(Date.now() / 1000)));
    await receiveSnapshot();
    status("実 Host の描画を受信しました。入力の確認を待っています…");

    const bindDeadline = performance.now() + ROOM_READY_MS;
    let lastBind = -Infinity;
    async function sendInput() {
      if (abort.signal.aborted) return;
      const bound = lastOwnAck > 0n;
      const time = performance.now();
      if (!bound && time > bindDeadline) throw new Error("Host の入力確認が届きません");
      if (bound && !recovering && time - lastVerified > ROOM_READY_MS) {
        throw new Error("Host の検証済み状態が途切れました。再入室してください。");
      }
      if (bound && time - lastOwnAckAt > INPUT_ACK_TIMEOUT_MS) {
        throw new Error("Host の入力確認が途切れました。再入室してください。");
      }
      if (sending || (!bound && time - lastBind < 350)) return;
      sending = true;
      try {
        const [x, z] = view.direction();
        const bind = !bound;
        if (bind) lastBind = performance.now();
        const token = bind ? session.secrets.roomToken : "";
        const seq = ++sequence;
        const now = BigInt(Date.now());
        const signingBytes = wire.intent_signing_bytes(token, seq, now, x, z);
        const sig = new Uint8Array(await crypto.subtle.sign("Ed25519", session.sessionSk.privateKey, signingBytes));
        if (abort.signal.aborted) return;
        const bytes = wire.seal_intent(token, seq, now, x, z, sig);
        sent.add(String(seq));
        if (sent.size > 128) sent.delete(sent.values().next().value);
        if (bind) {
          await control.send(kind.bind, bytes);
        } else {
          const datagram = encodeFrame(kind.input, bytes);
          if (datagram.length > wt.datagrams.maxDatagramSize) throw new Error("WT Datagram が小さすぎます");
          await datagrams.write(datagram);
        }
      } finally {
        sending = false;
      }
    }
    inputTimer = setInterval(() => { void sendInput().catch(stop); }, PACE_MS);
    void sendInput().catch(stop);
    let renewing = false;
    leaseTimer = setInterval(async () => {
      if (renewing || abort.signal.aborted) return;
      renewing = true;
      try {
        const request = await renew.payload();
        abort.signal.throwIfAborted();
        const ack = await control.request(kind.renew, request, kind.leaseAck, 5000);
        if (!ack || !renew.accepts(ack)) throw new Error("Gateway のリース更新が拒否されました");
      } catch (error) {
        stop(error);
      } finally {
        renewing = false;
      }
    }, renew.intervalMs);
    return { stop };
  } catch (error) {
    stop();
    throw error;
  }
}
