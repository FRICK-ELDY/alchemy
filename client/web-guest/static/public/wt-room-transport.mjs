// Browser adapter for protocol/src/space_transport.rs. Stream reads are not frame
// boundaries. A Datagram or an incoming uni Stream contains exactly one frame.
export const kind = Object.freeze({
  ticket: 0x0001,
  frame: 0x0012,
  input: 0x0014,
  snapshot: 0x0015,
  renew: 0x0016,
  leaseAck: 0x0017,
  manifest: 0x0018,
  bind: 0x0019,
  ready: 0x001a,
});

const HEADER_BYTES = 6;
const AEAD_OVERHEAD = 40;
const limits = new Map([
  [kind.ticket, 65536], [kind.input, 65536], [kind.renew, 65536], [kind.leaseAck, 65536],
  [kind.bind, 32768 + AEAD_OVERHEAD], [kind.ready, 0],
  [kind.manifest, 1048576 + AEAD_OVERHEAD],
  [kind.frame, 262144 + AEAD_OVERHEAD], [kind.snapshot, 262144 + AEAD_OVERHEAD],
]);

function checkSize(type, length) {
  const limit = limits.get(type);
  if (limit === undefined || length > limit) throw new Error("invalid WT frame kind/length");
}

export function encodeFrame(type, payload) {
  checkSize(type, payload.length);
  const bytes = new Uint8Array(HEADER_BYTES + payload.length);
  const view = new DataView(bytes.buffer);
  view.setUint16(0, type);
  view.setUint32(2, payload.length);
  bytes.set(payload, HEADER_BYTES);
  return bytes;
}

function frameHeader(bytes) {
  if (bytes.length < HEADER_BYTES) throw new Error("truncated WT header");
  const view = new DataView(bytes.buffer, bytes.byteOffset, HEADER_BYTES);
  const type = view.getUint16(0);
  const length = view.getUint32(2);
  checkSize(type, length);
  return { kind: type, length };
}

export function decodeDatagram(bytes) {
  const header = frameHeader(bytes);
  if (bytes.length !== HEADER_BYTES + header.length) throw new Error("invalid WT Datagram length");
  return { kind: header.kind, payload: bytes.subarray(HEADER_BYTES) };
}

export function streamFrameReader(reader) {
  const headerBytes = new Uint8Array(HEADER_BYTES);
  let chunk = new Uint8Array(0);
  let offset = 0;
  let reading = false;

  async function fill(target, allowEof) {
    let written = 0;
    while (written < target.length) {
      if (offset === chunk.length) {
        const next = await reader.read();
        if (next.done) {
          if (allowEof && written === 0) return false;
          throw new Error("truncated WT stream frame");
        }
        chunk = next.value;
        offset = 0;
        continue;
      }
      const count = Math.min(target.length - written, chunk.length - offset);
      target.set(chunk.subarray(offset, offset + count), written);
      offset += count;
      written += count;
    }
    return true;
  }

  return {
    async read() {
      if (reading) throw new Error("concurrent WT stream read");
      reading = true;
      try {
        if (!(await fill(headerBytes, true))) return { done: true };
        const header = frameHeader(headerBytes);
        const payload = new Uint8Array(header.length);
        await fill(payload, false);
        return { done: false, value: { kind: header.kind, payload } };
      } finally {
        reading = false;
      }
    },
    cancel() { return reader.cancel(); },
  };
}

// Only known, pending control replies get buffered; there is no unsolicited queue.
export function controlChannel(stream, onClose) {
  const reader = streamFrameReader(stream.readable.getReader());
  const writer = stream.writable.getWriter();
  const pending = new Map();
  let closed = false;
  let error;

  function close(reason = new Error("WT control closed")) {
    if (closed) return;
    closed = true;
    error = reason;
    for (const wait of pending.values()) wait.reject(reason);
    pending.clear();
    void reader.cancel().catch(() => {});
    void writer.abort(reason).catch(() => {});
    onClose(reason);
  }

  async function readReplies() {
    while (!closed) {
      const item = await reader.read();
      if (item.done) throw new Error("WT control ended");
      pending.get(item.value.kind)?.resolve(item.value.payload);
    }
  }
  void readReplies().catch(close);

  async function send(type, bytes) {
    if (closed) throw error;
    await writer.write(encodeFrame(type, bytes));
  }

  async function request(type, bytes, reply, timeoutMs) {
    if (closed) throw error;
    if (pending.has(reply)) throw new Error("WT control request already pending");
    let timer;
    let written = false;
    const response = new Promise((resolve, reject) => {
      pending.set(reply, { resolve, reject });
    });
    const deadline = new Promise((resolve, reject) => {
      timer = setTimeout(() => {
        if (written) {
          resolve(null);
        } else {
          const reason = new Error("WT control write timed out");
          close(reason);
          reject(reason);
        }
      }, timeoutMs);
    });
    try {
      // Register first, including in the case where a live reply beats write's resolution.
      const exchange = Promise.all([send(type, bytes).then(() => { written = true; }), response])
        .then(([, answer]) => answer);
      return await Promise.race([exchange, deadline]);
    } finally {
      clearTimeout(timer);
      pending.delete(reply);
    }
  }

  return { send, request, close };
}
