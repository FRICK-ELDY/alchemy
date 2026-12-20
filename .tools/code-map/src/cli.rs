//! コマンドライン引数の解釈。
//!
//! 保証: 不明な引数・不正な値はエラーとして返す（黙って無視しない）。
//! 非保証: 対象ディレクトリの妥当性（Git リポジトリかどうか等）は検査しない。

use std::path::PathBuf;
use std::time::Duration;

/// 既定の自動更新間隔（秒）。
pub const DEFAULT_INTERVAL_SECS: u64 = 60;
/// 自動更新間隔の下限（秒）。これより短いと走査コストが UI を圧迫する。
pub const MIN_INTERVAL_SECS: u64 = 5;

const USAGE: &str = "使い方: code-map [--root <dir>] [--interval-secs <秒>]";

/// 解釈済みの起動オプション。
#[derive(Debug)]
pub struct Args {
    pub root: PathBuf,
    pub interval: Duration,
}

impl Args {
    /// 引数（プログラム名を除く）を解釈する。`--root` 省略時はカレントディレクトリ。
    pub fn parse<I>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = String>,
    {
        let mut root: Option<PathBuf> = None;
        let mut interval_secs = DEFAULT_INTERVAL_SECS;
        let mut iter = args.into_iter();
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "--root" => {
                    let value = iter.next().ok_or("--root には値が必要です")?;
                    root = Some(PathBuf::from(value));
                }
                "--interval-secs" => {
                    let value = iter.next().ok_or("--interval-secs には値が必要です")?;
                    let secs: u64 = value
                        .parse()
                        .map_err(|_| format!("不正な秒数です: {value}"))?;
                    interval_secs = secs.max(MIN_INTERVAL_SECS);
                }
                "-h" | "--help" => return Err(USAGE.to_string()),
                other => return Err(format!("不明な引数です: {other}\n{USAGE}")),
            }
        }
        let root = match root {
            Some(root) => root,
            None => std::env::current_dir()
                .map_err(|e| format!("カレントディレクトリ取得に失敗: {e}"))?,
        };
        Ok(Self {
            root,
            interval: Duration::from_secs(interval_secs),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn defaults_apply_when_no_options() -> Result<(), String> {
        let parsed = Args::parse(args(&[]))?;
        assert_eq!(parsed.interval, Duration::from_secs(DEFAULT_INTERVAL_SECS));
        Ok(())
    }

    #[test]
    fn interval_below_minimum_is_clamped() -> Result<(), String> {
        let parsed = Args::parse(args(&["--root", "x", "--interval-secs", "1"]))?;
        assert_eq!(parsed.interval, Duration::from_secs(MIN_INTERVAL_SECS));
        assert_eq!(parsed.root, PathBuf::from("x"));
        Ok(())
    }

    #[test]
    fn unknown_option_is_rejected() {
        assert!(Args::parse(args(&["--bogus"])).is_err());
    }
}
