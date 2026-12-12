//! Regenerate `testdata/render_frame_compat/*.hex` (P0-1 / W1 cross-version vectors).
//! Run from `protocol/`: `cargo run --example gen_render_frame_compat`.
//! Not part of the public API.

use alchemy_protocol::render_frame_compat::{self as tv};
use alchemy_protocol::wire_crypto::{public_key_bytes, sign_frame};
use prost::Message;

fn write_hex(dir: &std::path::Path, name: &str, bytes: &[u8]) {
    std::fs::write(dir.join(name), format!("{}\n", hex::encode(bytes))).expect("write");
}

fn main() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/render_frame_compat");
    std::fs::create_dir_all(&dir).expect("mkdir");

    let key = tv::key();
    let host_pub = public_key_bytes(&key);

    let mut pre = tv::pre_s24_frame();
    sign_frame(&key, &mut pre);

    let mut with = tv::s24_frame_with_overrides();
    sign_frame(&key, &mut with);

    write_hex(&dir, "host_pub.hex", &host_pub);
    write_hex(&dir, "pre_s24_frame.pb.hex", &pre.encode_to_vec());
    write_hex(
        &dir,
        "s24_frame_with_overrides.pb.hex",
        &with.encode_to_vec(),
    );
    println!("wrote {}", dir.display());
}
