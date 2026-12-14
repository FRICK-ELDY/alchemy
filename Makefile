# Entry points (macOS / Linux / WSL / Git Bash).
# pack-windows / publish-windows: native Windows Git Bash or windows-latest only.
.PHONY: ci ci-rust ci-relay ci-wt-gateway ci-protocol ci-auth ci-world ci-assets ci-shared ci-e2e ci-prod-compose \
	ci-fuzz check-wan-acl-e2e \
	smoke-assets smoke-assets-r2 smoke-compose-e2e \
	smoke-prod-compose \
	web-guest-demo-up web-guest-demo-url web-guest-demo-down \
	pack-windows publish-windows help

help:
	@echo "Targets:"
	@echo "  make ci            # rust + relay + wt-gateway + protocol + auth + world + assets + shared + prod-compose config"
	@echo "  make ci-rust"
	@echo "  make ci-relay          # x0068 alchemy-relay-agent fmt/clippy/deny/build/test"
	@echo "  make ci-wt-gateway     # x0156 alchemy-wt-gateway fmt/clippy/deny/build/test"
	@echo "  make ci-protocol"
	@echo "  make ci-fuzz           # x004c cargo-fuzz smoke (Linux/macOS + nightly)"
	@echo "  make ci-auth"
	@echo "  make ci-world"
	@echo "  make ci-assets"
	@echo "  make ci-shared         # x0089 shared/alchemy_* format/compile/test (Docker default)"
	@echo "  make ci-prod-compose   # x003b prod compose config (S2S env)"
	@echo "  make ci-e2e            # x001f hermetic compose E2E (stack must be up, or COMPOSE_UP=1)"
	@echo "  make check-wan-acl-e2e # x0108/x0113 ACL key_expr × probe tag gate (no compose)"
	@echo "  make smoke-assets      # local CAS API smoke (auth+assets up)"
	@echo "  make smoke-assets-r2   # x001c/x001d R2 CAS + 302 presign smoke (BACKEND=s3)"
	@echo "  make smoke-compose-e2e # alias of ci-e2e"
	@echo "  make smoke-prod-compose # x003b config; SMOKE_PROD_UP=1 for auth/world /health"
	@echo "  make web-guest-demo-up # x0169 KEEP Compose + print Chrome S0 URL (Linux/WSL2)"
	@echo "  make web-guest-demo-url"
	@echo "  make web-guest-demo-down"
	@echo "  make pack-windows      # Windows x64 tester ZIP → dist/ (PowerShell; native Windows / CI)"
	@echo "  make publish-windows   # tag + push; CI creates Pre-release (CREATE_TAG=1 PUSH_TAG=1)"
	@echo ""
	@echo "Dev: see README.md"

ci:
	./.scripts/ci.sh all

ci-rust:
	./.scripts/ci.sh rust

ci-relay:
	./.scripts/ci.sh relay

ci-wt-gateway:
	./.scripts/ci.sh wt-gateway

ci-protocol:
	./.scripts/ci.sh protocol

ci-fuzz:
	./.scripts/ci-fuzz.sh all

ci-auth:
	./.scripts/ci.sh auth

ci-world:
	./.scripts/ci.sh world

ci-assets:
	./.scripts/ci.sh assets

ci-shared:
	./.scripts/ci.sh shared

ci-prod-compose:
	./.scripts/ci.sh prod-compose

smoke-assets:
	./.scripts/smoke-assets.sh

smoke-assets-r2:
	./.scripts/smoke-assets-r2.sh

ci-e2e smoke-compose-e2e:
	./.scripts/smoke-compose-e2e.sh

ci-e2e-wan smoke-compose-wan-e2e:
	./.scripts/smoke-compose-wan-e2e.sh

check-wan-acl-e2e:
	./.scripts/check-wan-acl-e2e-coverage.sh

smoke-prod-compose:
	./.scripts/smoke-prod-compose.sh

# x0169: KEEP auth+world+zenohd+relay-site; print Chrome S0 URL (no teardown).
web-guest-demo-up:
	./.scripts/web-guest-demo-up.sh

web-guest-demo-url:
	./.scripts/web-guest-demo-url.sh

web-guest-demo-down:
	./.scripts/web-guest-demo-down.sh

# PowerShell is the pack/publish entry on Windows (no Python / make required).
# VERSION=v0.0.0-dev.YYYYMMDDHHMM  or  make pack-windows ARGS='-SkipBuild'
pack-windows:
	powershell.exe -NoProfile -ExecutionPolicy Bypass -File ./.scripts/pack-windows-zip.ps1 $(ARGS)

# Canonical: CREATE_TAG=1 PUSH_TAG=1 → CI packs + gh release.
# ARGS='-CreateTag -PushTag'  or  ARGS='-CreateTag -PushTag -PackLocal'
publish-windows:
	powershell.exe -NoProfile -ExecutionPolicy Bypass -File ./.scripts/publish-windows-release.ps1 $(ARGS)
