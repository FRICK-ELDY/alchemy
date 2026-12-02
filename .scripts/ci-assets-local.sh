#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../assets-server"
docker compose build assets
# Volume / clean / CAS / MSYS only — same as ci.sh run_assets_docker (x00d1 / x010b / x001e).
# Pipeline steps intentionally differ (this script keeps `mix format`; no hex.audit).
MSYS_NO_PATHCONV=1 docker compose run --rm --entrypoint "" \
  -v alchemy-ci-assets-deps:/app/deps \
  -v alchemy-ci-assets-build:/app/_build \
  -e MIX_ENV=test \
  -e ASSETS_CAS_BACKEND=local \
  assets \
  sh -c 'mix clean --deps && mix deps.get && mix format && mix format --check-formatted && mix compile --warnings-as-errors && mix credo --strict && mix test'
