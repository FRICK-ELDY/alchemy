---
id: s-1242
slug: rust-major-dependency-upgrades
status: planned
area: [client, host, shared-sim, relay, wt-gateway]
---

# s-1242 — 古い主要な Rust 依存を更新する

> 対応 Issue: [#1242](https://github.com/FRICK-ELDY/alchemy/issues/1242)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md)

**届ける結果（体感 1 文）:** 既知の脆弱性を抱えた依存がなくなり、新しい版の修正と改善を受け取れる。

## 背景

- `jsonwebtoken` 9.3.1 には GHSA-h395-gr6q-cpjc があり、10.3.0 で修正されている。
- `ureq` 2、`glam` 0.29、`wgpu` 24、`cosmic-text` 0.14 が最新のメジャー版から離れている。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 依存ごとに段階的に更新し、各段階で既存テストを通す | すべての依存の一括更新 |
| 破壊的な更新と暗号・認証まわりの更新は、依存ごとに着手前に人承認を得る | — |
| JWT の検証条件を緩めない | — |

## Phase

1. `jsonwebtoken`
2. `ureq`
3. `glam` と `cosmic-text`
4. `wgpu`

## 完了条件

- [ ] 各依存の更新前に人承認を記録する
- [ ] `jsonwebtoken` が修正済みの版になる
- [ ] 各依存の更新結果と見送った理由を本スライスに記録する
- [ ] 各ワークスペースの `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/Cargo.toml`
- `client/app/Cargo.toml`
- `client/host-server/Cargo.toml`
- `client/host-server/fuzz/Cargo.toml`
- `client/host-server/fuzz-tools/Cargo.toml`
- `client/zenoh-connect/Cargo.toml`
- `client/vcs-store/Cargo.toml`
- `client/e2e-probe/Cargo.toml`
- `client/voice-e2e-probe/Cargo.toml`
- `client/trust/Cargo.toml`
- `relay-agent/Cargo.toml`
- `wt-gateway/Cargo.toml`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
