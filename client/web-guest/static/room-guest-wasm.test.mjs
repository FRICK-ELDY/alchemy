import assert from "node:assert/strict";
import { webcrypto } from "node:crypto";
import { readFile } from "node:fs/promises";
import test from "node:test";

test("the packaged browser module signs and seals an Intent with a WebCrypto session", async () => {
  const runtime = new URL("./public/room-runtime/", import.meta.url);
  const js = await readFile(new URL("web_guest_room.js", runtime));
  const wasm = await readFile(new URL("web_guest_room_bg.wasm", runtime));
  // Load the browser ESM independent of Node's .js package type inference.
  const binding = await import("data:text/javascript;base64," + js.toString("base64"));
  await binding.default({ module_or_path: wasm });
  const key = await webcrypto.subtle.generateKey("Ed25519", false, ["sign", "verify"]);
  const publicKey = new Uint8Array(await webcrypto.subtle.exportKey("raw", key.publicKey));
  const session = new binding.WebGuestSession("smoke-room", Buffer.alloc(32).toString("base64url"), 1n, publicKey);
  try {
    const bytes = session.intent_signing_bytes("fixture-room-token", 1n, 123n, 1, 0);
    const sig = new Uint8Array(await webcrypto.subtle.sign("Ed25519", key.privateKey, bytes));
    const sealed = session.seal_intent("fixture-room-token", 1n, 123n, 1, 0, sig);
    assert.ok(sealed.length > bytes.length);
    assert.ok(session.snapshot_query().length > 40);
    assert.throws(() => session.verified_frame_tick(sealed), /manifest_required/);
  } finally {
    session.free();
  }
});
