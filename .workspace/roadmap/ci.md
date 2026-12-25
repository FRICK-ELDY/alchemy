# ローカル CI

GitHub Actions と同じゲートを手元で実行する。**Elixir 系は全 OS で Docker 既定**。

```bash
make ci
make ci-rust
make ci-relay      # x0068 alchemy-relay-agent（client workspace 外）
make ci-protocol
make ci-fuzz       # x004c cargo-fuzz smoke（Linux/macOS + nightly；Windows は SKIP）
make ci-auth       # x0114: CI named alchemy-ci-auth-{deps,build} + mix clean --deps（開発用 auth_* と分離）
make ci-world      # x0114: CI named alchemy-ci-world-{deps,build} + mix clean --deps（開発用 world_* と分離）
make ci-assets     # x00d1/x010b: CI named alchemy-ci-assets-{deps,build} + mix clean --deps before deps.get/-Werror
make ci-shared     # x0089 shared/alchemy_*（Docker 既定・deps/_build は named volume；SHARED_CI_HOST=1 でホスト mix）

# x001f — Hermetic Compose 縦 E2E（外ネット不要）
docker compose -f docker-compose.e2e.yml up -d --build
make ci-e2e
# または一発: COMPOSE_UP=1 make ci-e2e
docker compose -f docker-compose.e2e.yml down
```

Desktop 手通し（x0020）は日常 `:4002` 系 + zenohd の **手動 GUI**。機械検証の正本は上の `ci-e2e`（旧 `smoke-desktop-handthrough` 等の banner-grep は [x0089](slices/x0089-rotten-smoke-shared-ci.md) で削除）。

## ヘッドレス `wgpu` 描画回帰テスト（s-1095）

GPU のない Linux 標準ランナー（Mesa Lavapipe）およびローカル環境（Vulkan / DX12 / Metal）から、ウィンドウなしで `wgpu` の実シェーダ実行＋オフスクリーン描画＋ピクセル読み戻しを検証できる。

```bash
# ローカル（任意の既定バックエンド）
cargo test --manifest-path client/Cargo.toml -p client --features headless-gpu-tests headless_gpu_tests -- --test-threads=1 --nocapture

# Linux（Mesa Lavapipe 固定 — GitHub Actions 必須ゲートと同条件）
sudo apt-get install -y mesa-vulkan-drivers vulkan-tools
LVP_ICD=$(find /usr/share/vulkan/icd.d -maxdepth 1 -name 'lvp_icd*.json' | sort | head -n 1)
ALCHEMY_HEADLESS_WGPU_BACKEND=vulkan \
  VK_DRIVER_FILES="$LVP_ICD" \
  cargo test --manifest-path client/Cargo.toml -p client --features headless-gpu-tests headless_gpu_tests -- --test-threads=1 --nocapture
```

- **必須ゲート**: `.github/workflows/rust-ci.yml` の `rust-headless-gpu-test`（Mesa Lavapipe）。
- **任意比較ジョブ**: 同 `rust-headless-gpu-vrooom`（コミット SHA 固定ソースビルドの `google/vrooom` ICD、`continue-on-error: true` で必須ゲートから隔離）。

詳細は [README.md](../../README.md)、Slice [x001f](slices/x001f-hermetic-compose-e2e.md) / [x0020](slices/x0020-desktop-handthrough.md) / [x0089](slices/x0089-rotten-smoke-shared-ci.md) / [s-1095](slices/code-hygiene/s-1095-ci-headless-wgpu-vulkan-render-tests.md)。

← [目次](README.md)
