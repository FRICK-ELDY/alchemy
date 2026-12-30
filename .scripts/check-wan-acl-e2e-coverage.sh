#!/usr/bin/env bash
# x0108 / x0113 / s-942 / s-1205: ACL key_exprs in config.wan.e2e.json5 must have matching E2E coverage tags.
# Guarantees: fails if frame/cell, frame/lod, edit, edit_log, sim_state, or audio lack a documented
# probe tag (including lod/edit/edit_log runtime tags). x014d: exact `audio/*` key_expr, no `audio/**`,
# and `audio-peer` wired to host+guest policies in BOTH e2e and production configs; s-942: exact 4
# `edit_log` ACL entries in BOTH configs (comments ignored); s-1205: exact 4 `visual_overrides` and
# `grab_correct/*` ACL entries in BOTH configs.
# Intended to run from e2e workflow + smoke (CI red if skipped).
# Non-guarantees: runtime ACL semantics; production config.wan.json5 drift beyond the audio,
# edit_log, visual_overrides, and grab_correct families (spot-check only; flows/messages equality
# is not compared); tag strings alone do not prove the assertion body still runs.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ACL="${ROOT}/relay-server/config.wan.e2e.json5"
PROBE_E2E="${ROOT}/client/e2e-probe/src"
PROBE_TRUST="${ROOT}/client/trust/src/bin"

die() {
  echo "check-wan-acl-e2e-coverage: FAILED — $*" >&2
  exit 1
}

[[ -f "${ACL}" ]] || die "missing ${ACL}"
[[ -f "${PROBE_E2E}/main.rs" ]] || die "missing ${PROBE_E2E}/main.rs"
[[ -f "${PROBE_TRUST}/trust-probe.rs" ]] || die "missing ${PROBE_TRUST}/trust-probe.rs"

need_acl() {
  local needle="$1"
  grep -q "${needle}" "${ACL}" || die "ACL missing key_expr containing '${needle}'"
}

need_tag() {
  local target="$1"
  local tag="$2"
  local why="$3"
  if [[ -d "${target}" ]]; then
    grep -rq --include='*.rs' "${tag}" "${target}" || die "${why}: expected tag/pattern '${tag}' in ${target}"
  else
    grep -q "${tag}" "${target}" || die "${why}: expected tag/pattern '${tag}' in ${target}"
  fi
}

# Keys that must appear in WAN E2E ACL (explicit, not frame/**).
need_acl 'frame/cell/*'
need_acl 'frame/lod/*'
need_acl '/edit"'
need_acl '"alchemy/dev/room/\*/\*/edit_log"'
need_acl 'sim_state'
need_acl '"alchemy/dev/room/\*/\*/audio/\*"'
# x014d / s-942: audio (exact one-segment family, no audio/**) and edit_log (4 rules:
# host-put-sim + host-egress-input + guest-sub-sim + guest-egress-sim) in both configs.
# Comment lines (`//`) are stripped first so prose cannot satisfy or trip the checks.
# `audio-peer` must appear 3× (rule id + host policy + guest policy) in both configs.
for cfg in "${ACL}" "${ROOT}/relay-server/config.wan.json5"; do
  [[ -f "${cfg}" ]] || die "missing ${cfg}"
  code="$(grep -v '^[[:space:]]*//' "${cfg}")"
  grep -q '"alchemy/dev/room/\*/\*/audio/\*"' <<<"${code}" || die "${cfg}: missing exact audio/* key_expr"
  if grep -q 'audio/\*\*' <<<"${code}"; then
    die "${cfg}: audio/** widening is forbidden (x014d)"
  fi
  peer_refs="$(grep -c '"audio-peer"' <<<"${code}" || true)"
  [[ "${peer_refs}" -ge 3 ]] || die "${cfg}: audio-peer must be a rule and in both host+guest policies (found ${peer_refs})"
  edit_log_refs="$(grep -c '"alchemy/dev/room/\*/\*/edit_log"' <<<"${code}" || true)"
  [[ "${edit_log_refs}" -eq 4 ]] || die "${cfg}: edit_log must appear in exactly 4 ACL rules (host-put-sim, host-egress-input, guest-sub-sim, guest-egress-sim; found ${edit_log_refs})"
  ov_refs="$(grep -c '"alchemy/dev/room/\*/\*/visual_overrides"' <<<"${code}" || true)"
  [[ "${ov_refs}" -eq 4 ]] || die "${cfg}: visual_overrides must appear in exactly 4 ACL rules (host-put-sim, host-egress-declare, guest-sub-sim, guest-egress-sim; found ${ov_refs})"
  grab_refs="$(grep -c '"alchemy/dev/room/\*/\*/grab_correct/\*"' <<<"${code}" || true)"
  [[ "${grab_refs}" -eq 4 ]] || die "${cfg}: grab_correct/* must appear in exactly 4 ACL rules (host-put-sim, host-egress-declare, guest-sub-sim, guest-egress-sim; found ${grab_refs})"
done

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

# s-942 incremental edit_log catchup probe tags.
need_tag "${PROBE_TRUST}" 'edit_log_key' 'trust-probe edit_log key'
need_tag "${PROBE_TRUST}" 'run_edit_log_catchup_probe' 'trust-probe edit_log catchup probe'
need_tag "${PROBE_TRUST}" 'EDIT_LOG_CATCHUP_OP_ID_2' 'trust-probe edit_log dropped commit recovery'
need_tag "${PROBE_TRUST}" 'fold_edit_ops_chain' 'trust-probe edit_log op_chain_hash verification'
need_tag "${PROBE_TRUST}" 'GUEST_EDIT_LOG_PUT_PROBE' 'trust-probe edit_log guest put deny'

# x014d audio relay (guest↔guest / host↔guest) probe tags.
need_tag "${PROBE_TRUST}" 'probe_audio_delivery' 'trust-probe audio relay helper'
need_tag "${PROBE_TRUST}" 'audio_wildcard_key' 'trust-probe audio wildcard subscribe'
need_tag "${PROBE_TRUST}" 'guest→host' 'trust-probe guest→host audio'

# x0154 Phase 2a+2b: voice bus end to end over the same audio ACL (gate + report + audit +
# key epoch / Relay disconnect / ToS re-prompt).
PROBE_VOICE_DIR="${ROOT}/client/voice-e2e-probe/src"
VOICE_SH="${ROOT}/.scripts/smoke-voice-wan-e2e.sh"
[[ -d "${PROBE_VOICE_DIR}" ]] || die "missing ${PROBE_VOICE_DIR}"
[[ -f "${VOICE_SH}" ]] || die "missing ${VOICE_SH}"
need_tag "${PROBE_VOICE_DIR}" 'spawn_audio_bus_with' 'voice-e2e-probe real voice bus'
need_tag "${PROBE_VOICE_DIR}" 'DropReason::BadSig' 'voice-e2e-probe spoof rejected by signature gate'
need_tag "${PROBE_VOICE_DIR}" 'DropReason::Silenced' 'voice-e2e-probe mute Fast Discard'
need_tag "${PROBE_VOICE_DIR}" 'allow_p2p' 'voice-e2e-probe relay-only voice'
need_tag "${PROBE_VOICE_DIR}" 'attribution_mismatch' 'voice-e2e-probe unissued report key'
need_tag "${PROBE_VOICE_DIR}" 'stopping zenohd' 'voice-e2e-probe Relay disconnect'
need_tag "${PROBE_VOICE_DIR}" 'room_key/rotate' 'voice-e2e-probe room key epoch rotate'
need_tag "${PROBE_VOICE_DIR}" 'tos_reconsent_required' 'voice-e2e-probe ToS re-prompt gate'
need_tag "${VOICE_SH}" 'world.audit.issuances' 'voice smoke audit ledger check'

# x0154 Phase 2c: load / latency is recording-only (not a PR gate) but must keep the probe path.
PROBE_VOICE_LOAD_DIR="${ROOT}/client/voice-e2e-probe/src/load"
VOICE_LOAD_SH="${ROOT}/.scripts/smoke-compose-voice-load-e2e.sh"
[[ -d "${PROBE_VOICE_LOAD_DIR}" ]] || die "missing ${PROBE_VOICE_LOAD_DIR}"
[[ -f "${VOICE_LOAD_SH}" ]] || die "missing ${VOICE_LOAD_SH}"
need_tag "${PROBE_VOICE_DIR}" 'VOICE_E2E_MODE=load' 'voice-e2e-probe load mode entry'
need_tag "${PROBE_VOICE_LOAD_DIR}" 'PARTICIPANTS' 'voice load 30 peers'
need_tag "${VOICE_LOAD_SH}" 'netem' 'voice load tc netem conditions'

# SpawnTicket double-claim is hermetic (compose + world claim), not WAN ACL.
SPAWN_SH="${ROOT}/.scripts/smoke-spawn-ticket-double-claim.sh"
[[ -f "${SPAWN_SH}" ]] || die "missing SpawnTicket hermetic helper ${SPAWN_SH}"
need_tag "${SPAWN_SH}" 'spawn_ticket_invalid' 'SpawnTicket double-claim expect'

echo "check-wan-acl-e2e-coverage: ok (cell/lod/edit/edit_log/sim_state/audio ACL + probe tags + voice E2E + spawn helper)"
