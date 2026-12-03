#!/usr/bin/env bash
# x003b: set a pollution WORLD_DATABASE_PATH; runtime.exs must ignore it in test.
set -euo pipefail
cd "$(dirname "$0")/../world-server"
# Volume / clean / MSYS / pollution env — same as ci.sh run_world_docker (x003b / x0114).
# Pipeline steps intentionally differ (this script keeps no hex.audit).
MSYS_NO_PATHCONV=1 docker compose run --rm --entrypoint "" \
  -v alchemy-ci-world-deps:/app/deps \
  -v alchemy-ci-world-build:/app/_build \
  -e MIX_ENV=test \
  -e WORLD_DATABASE_PATH=/tmp/alchemy-world-test-must-ignore.db \
  -e ASSETS_JWKS_URL=http://127.0.0.1:4004/.well-known/jwks.json \
  world \
  sh -c 'mix clean --deps && mix deps.get && mix format --check-formatted && mix compile --warnings-as-errors && mix credo --strict && mix test'
