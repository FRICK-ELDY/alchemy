//! 対象 OS（`Linux x86_64`）のプロセス内自己サンドボックス。
//!
//! ## 保証する
//! - Linux x86_64 上で、`setrlimit`・`PR_SET_PDEATHSIG`・`PR_SET_NO_NEW_PRIVS`・
//!   Landlock LSM・seccomp-bpf を自プロセスへ不可逆適用し、許可したモデルファイル読取と
//!   親子 stdio 以外のファイルアクセス・ネットワーク通信・子プロセス実行をカーネルレベルで拒否する。
//! - サンドボックス適用に失敗した場合は fail-closed で起動を中止する。
//!
//! ## 保証しない
//! - Linux x86_64 以外の OS での実行制限（未対応エラーで起動を拒否する）。
//! - OS カーネル脆弱性や物理アクセス下での絶対的隔離。

mod config;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod linux;
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
mod unsupported;

pub use config::{SandboxConfig, SandboxError, apply_sandbox};
