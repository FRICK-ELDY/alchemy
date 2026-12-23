//! 親子専用 stdio ストリーム向けの長さ付きバイナリフレーミング。
//!
//! ## 保証する
//! - 4 バイト big-endian 長さヘッダを読んだ時点で `0` または `max_frame_bytes` 超過を拒否し、
//!   ペイロード確保前にエラーを返す。
//! - 正常な EOF と途中切断（`TruncatedFrame`）を区別する。
//!
//! ## 保証しない
//! - ペイロードの UTF-8 妥当性や JSON スキーマ検証（`protocol` モジュールの責務）。
//! - フレーム境界破損からの再同期（接続を終了する）。

mod codec;

pub use codec::{DEFAULT_MAX_FRAME_BYTES, FrameError, read_frame, write_frame};
