#!/usr/bin/env bash
# x0108 / x0113: ACL key_exprs in config.wan.e2e.json5 must have matching E2E coverage tags.
# Guarantees: fails if frame/cell, frame/lod, edit, or sim_state lack a documented probe tag
# (including lod/edit runtime tags). Intended to run from e2e workflow + smoke (CI red if skipped).
# Non-guarantees: runtime ACL semantics; production config.wan.json5 drift (spot-check only);
# tag strings alone do not prove the assertion body still runs.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ACL="${ROOT}/relay-server/config.wan.e2e.json5"
PROBE_E2E="${ROOT}/client/e2e-probe/src/main.rs"
PROBE_TRUST="${ROOT}/client/trust/src/bin/trust-probe.rs"

die() {
  echo "check-wan-acl-e2e-coverage: FAILED — $*" >&2
  exit 1
}

[[ -f "${ACL}" ]] || die "missing ${ACL}"
[[ -f "${PROBE_E2E}" ]] || die "missing ${PROBE_E2E}"
[[ -f "${PROBE_TRUST}" ]] || die "missing ${PROBE_TRUST}"

need_acl() {
  local needle="$1"
  grep -q "${needle}" "${ACL}" || die "ACL missing key_expr containing '${needle}'"
}

need_tag() {
  local file="$1"
  local tag="$2"
  local why="$3"
  grep -q "${tag}" "${file}" || die "${why}: expected tag/pattern '${tag}' in ${file}"
}

# Keys that must appear in WAN E2E ACL (explicit, not frame/**).
need_acl 'frame/cell/*'
need_acl 'frame/lod/*'
need_acl '/edit'
need_acl 'sim_state'

# Coverage tags / patterns in probes (x0108 cell/sim_state · x0113 lod/edit).
need_tag "${PROBE_E2E}" 'moore_neighborhood_cells' 'e2e-probe Moore cell subscribe'
need_tag "${PROBE_E2E}" 'frame_cell_key' 'e2e-probe cell key'
need_tag "${PROBE_TRUST}" 'frame_cell_key' 'trust-probe guest cell put'
need_tag "${PROBE_TRUST}" 'GUEST_CELL_PUT_PROBE' 'trust-probe cell put probe bytes'
need_tag "${PROBE_TRUST}" 'sim_state_key' 'trust-probe sim_state subscribe deny'
need_tag "${PROBE_TRUST}" 'guest sim_state subscribe' 'trust-probe sim_state deny log'
need_tag "${PROBE_TRUST}" 'GUEST_SIM_STATE_PROBE' 'trust-probe sim_state host-put probe'
need_tag "${PROBE_TRUST}" 'frame_lod_key' 'trust-probe lod key'
need_tag "${PROBE_TRUST}" 'HOST_LOD_DELIVERY_PROBE' 'trust-probe lod positive delivery'
need_tag "${PROBE_TRUST}" 'GUEST_LOD_PUT_PROBE' 'trust-probe lod guest put non-delivery'
need_tag "${PROBE_TRUST}" 'edit_key' 'trust-probe edit key'
need_tag "${PROBE_TRUST}" 'GUEST_EDIT_PROPOSAL_OP_ID' 'trust-probe guest EditProposal reach host'
need_tag "${PROBE_TRUST}" 'FAKE_EDIT_COMMIT_OP_ID' 'trust-probe fake EditCommit op_id filter'
need_tag "${PROBE_TRUST}" 'verify_edit_commit' 'trust-probe fake EditCommit discard'
need_tag "${PROBE_TRUST}" 'last_edit_scene_rev' 'trust-probe fake EditCommit tip watermark'

# SpawnTicket double-claim is hermetic (compose + world claim), not WAN ACL.
SPAWN_SH="${ROOT}/.scripts/smoke-spawn-ticket-double-claim.sh"
[[ -f "${SPAWN_SH}" ]] || die "missing SpawnTicket hermetic helper ${SPAWN_SH}"
need_tag "${SPAWN_SH}" 'spawn_ticket_invalid' 'SpawnTicket double-claim expect'

echo "check-wan-acl-e2e-coverage: ok (cell/lod/edit/sim_state ACL + probe tags + spawn helper)"
