import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { webcrypto } from "node:crypto";
import test from "node:test";
import { worldJwtVerifier } from "./public/room-guest.mjs";
import { controlChannel, decodeDatagram, encodeFrame, kind, streamFrameReader } from "./public/wt-room-transport.mjs";

const EMPTY = new Uint8Array();
const stream = (...chunks) => new ReadableStream({
  start(controller) {
    for (const chunk of chunks) controller.enqueue(chunk);
    controller.close();
  },
});
const bytes = (...parts) => Buffer.concat(parts);

test("browser frame kinds agree with the shared protocol vectors", async () => {
  const { vectors } = JSON.parse(await readFile(
    new URL("../../../protocol/testdata/space_transport/vectors.json", import.meta.url), "utf8",
  ));
  for (const [id, type] of [
    ["frame_delta_small_datagram", kind.frame], ["input_on_datagram", kind.input],
    ["snapshot_query_on_control_stream", kind.snapshot], ["manifest_query_on_control", kind.manifest],
    ["input_bind_above_datagram_ceiling", kind.bind], ["join_ready_on_control", kind.ready],
  ]) {
    assert.equal(vectors.find(v => v.id === id)?.kind, type, id);
  }
});

test("the browser reassembles split headers, split payloads, and coalesced frames", async () => {
  const first = encodeFrame(kind.manifest, Uint8Array.of(1, 2, 3));
  const second = encodeFrame(kind.snapshot, Uint8Array.of(4, 5));
  for (let split = 0; split < first.length; split++) {
    const reader = streamFrameReader(stream(first.subarray(0, split), EMPTY, bytes(first.subarray(split), second)).getReader());
    assert.deepEqual((await reader.read()).value, { kind: kind.manifest, payload: Uint8Array.of(1, 2, 3) });
    assert.deepEqual((await reader.read()).value, { kind: kind.snapshot, payload: Uint8Array.of(4, 5) });
    assert.equal((await reader.read()).done, true);
  }
});

test("large room frames fit a uni Stream but truncated or oversized frames are rejected", async () => {
  const large = new Uint8Array(262144 + 40);
  large[large.length - 1] = 18;
  const frame = encodeFrame(kind.frame, large);
  assert.throws(() => decodeDatagram(frame.subarray(0, 1000)), /length/);
  const reader = streamFrameReader(stream(frame.subarray(0, 1600), frame.subarray(1600)).getReader());
  assert.deepEqual((await reader.read()).value.payload, large);
  assert.equal((await reader.read()).done, true);
  const truncated = streamFrameReader(stream(frame.subarray(0, 1600)).getReader());
  await assert.rejects(truncated.read(), /truncated/);
  assert.throws(() => encodeFrame(kind.frame, new Uint8Array(large.length + 1)), /length/);
  assert.throws(() => encodeFrame(kind.ready, Uint8Array.of(1)), /length/);
});

test("control replies match by kind independently, including replies before a write completes", async () => {
  let push;
  const channel = controlChannel({
    readable: new ReadableStream({ start(controller) { push = controller; } }),
    writable: new WritableStream({
      write(frame) {
        const request = decodeDatagram(frame);
        const reply = request.kind === kind.ticket ? kind.ready : request.kind;
        push.enqueue(encodeFrame(reply, reply === kind.ready ? EMPTY : Uint8Array.of(reply)));
      },
    }),
  }, () => {});
  assert.deepEqual(await channel.request(kind.ticket, Uint8Array.of(1), kind.ready, 500), EMPTY);
  const [manifest, snapshot] = await Promise.all([
    channel.request(kind.manifest, EMPTY, kind.manifest, 500),
    channel.request(kind.snapshot, Uint8Array.of(8), kind.snapshot, 500),
  ]);
  assert.deepEqual(manifest, Uint8Array.of(kind.manifest));
  assert.deepEqual(snapshot, Uint8Array.of(kind.snapshot));
  channel.close();
});

test("a control deadline distinguishes an absent reply from a stalled write", async () => {
  const idle = () => new ReadableStream();
  const retryable = controlChannel({ readable: idle(), writable: new WritableStream() }, () => {});
  assert.equal(await retryable.request(kind.snapshot, EMPTY, kind.snapshot, 15), null);
  await retryable.send(kind.bind, Uint8Array.of(1));
  retryable.close();

  let closed;
  const stalled = controlChannel({
    readable: idle(),
    writable: new WritableStream({ write: () => new Promise(() => {}) }),
  }, reason => { closed = reason; });
  await assert.rejects(stalled.request(kind.ticket, EMPTY, kind.ready, 15), /write timed out/);
  assert.match(closed.message, /write timed out/);
  await assert.rejects(stalled.send(kind.bind, EMPTY), /write timed out/);
});

test("World JWT verification supplies original claim bytes and rejects a different signed message", async () => {
  const signing = { name: "RSASSA-PKCS1-v1_5", modulusLength: 2048, publicExponent: Uint8Array.of(1, 0, 1), hash: "SHA-256" };
  const pair = await webcrypto.subtle.generateKey(signing, true, ["sign", "verify"]);
  const jwk = { ...await webcrypto.subtle.exportKey("jwk", pair.publicKey), kid: "local", alg: "RS256", use: "sig" };
  const encoded = str => Buffer.from(str).toString("base64url");
  const claims = '{ "revision": 18446744073709551615, "room_id": "test" }';
  const header = encoded(JSON.stringify({ alg: "RS256", kid: jwk.kid }));
  const message = header + "." + encoded(claims);
  const sig = Buffer.from(await webcrypto.subtle.sign(signing.name, pair.privateKey, Buffer.from(message))).toString("base64url");
  const verify = worldJwtVerifier(new AbortController().signal, async (url, opts) => {
    assert.equal(url, "/.well-known/jwks.json");
    assert.equal(opts.redirect, "error");
    return Response.json({ keys: [jwk] });
  }, webcrypto.subtle);
  assert.equal(await verify(message + "." + sig), claims);
  await assert.rejects(verify(header + "." + encoded("{}") + "." + sig), /signature rejected/);
});
