#!/usr/bin/env bash
# Ubuntu 26.04 (WSL2) 向け: Alchemy Slice A の開発ツールを入れる。
# 使い方（WSL 内）:
#   cd /mnt/d/github/frick/alchemy   # パスは環境に合わせる
#   bash .scripts/wsl-setup.sh
set -euo pipefail

echo "==> apt packages (build / wgpu / docker CLI peers)"
sudo apt-get update
sudo apt-get install -y \
  build-essential cmake pkg-config curl ca-certificates git \
  libasound2-dev openssl \
  libxkbcommon-dev libwayland-dev \
  libx11-dev libxcursor-dev libxi-dev libxrandr-dev

if ! command -v rustup >/dev/null 2>&1; then
  echo "==> rustup"
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
  # shellcheck disable=SC1091
  source "$HOME/.cargo/env"
else
  echo "==> rustup already installed"
  # shellcheck disable=SC1091
  source "$HOME/.cargo/env" 2>/dev/null || true
fi

rustup default stable
rustup component add rustfmt clippy

if ! command -v zenohd >/dev/null 2>&1; then
  echo "==> zenohd (cargo install)"
  cargo install zenohd
else
  echo "==> zenohd already on PATH"
fi

echo ""
# relay-agent (make ci-relay) needs OpenSSL 3.4+ (x509 -not_before/-not_after); Ubuntu 24.04 ships 3.0.
if ! openssl version | awk '{split($2, v, "."); exit !(v[1] > 3 || (v[1] == 3 && v[2] >= 4))}'; then
  echo "WARN: $(openssl version) is older than 3.4 — relay-agent / make ci-relay will refuse it."
  echo "      Install OpenSSL 3.4+ and export OPENSSL_BIN=/path/to/openssl (see relay-agent/README.md)."
fi

echo "Setup done. Next:"
echo "  cd <alchemy-repo>"
echo "  chmod +x .scripts/ci.sh && make ci-rust"
echo "  # Docker: Docker Desktop の Settings > Resources > WSL Integration でこの distro を有効化"
echo "  cd auth-server && docker compose up -d"
