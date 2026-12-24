defmodule WorldWeb.FallbackController do
  @moduledoc """
  Shared `action_fallback` error table (x00d6 / P2-8).

  **Current scope:** Room API vocabulary dominates this table because
  `RoomController` is the only consumer that returns `{:error, _}`.
  `RelationController` (and others) still render inline. If Relation adopts
  fallback later, either keep generic atoms here (`:not_found` → `"not_found"`)
  and Room-specific atoms (`:room_not_found`), or split a `RoomFallbackController`.

  Controllers must normalize ambiguous domain atoms (`:conflict`, `:forbidden_host`,
  domain `:not_found` → `:room_not_found`, …) before falling through. SpawnTicket
  release and similar side effects run **before** this module.
  """
  use WorldWeb, :controller

  require Logger

  # Unique atom → {Plug status atom | integer, JSON error string}
  @table %{
    # 401
    anon_disabled: {:unauthorized, "anon_tokens_disabled"},
    missing_bearer: {:unauthorized, "missing_room_token"},
    missing_place_read: {:unauthorized, "missing_place_read"},
    pop_required: {:unauthorized, "pop_required"},
    invalid_room_token: {:unauthorized, "invalid_room_token"},
    invalid_place_read: {:unauthorized, "invalid_place_read"},
    invalid_place_read_request: {:unauthorized, "invalid_place_read_request"},
    # 403
    room_mismatch: {:forbidden, "room_id_mismatch"},
    # HTTP-boundary atom (domain `:forbidden_visibility` is mapped in RoomController)
    visibility_forbidden: {:forbidden, "visibility_forbidden"},
    owner_only: {:forbidden, "owner_only"},
    host_role_forbidden: {:forbidden, "host_role_forbidden"},
    host_role_required: {:forbidden, "host_role_required"},
    not_host_token: {:forbidden, "host_role_required"},
    handover_forbidden: {:forbidden, "handover_forbidden"},
    handover_accept_forbidden: {:forbidden, "handover_accept_forbidden"},
    takeover_forbidden: {:forbidden, "takeover_forbidden"},
    # x0105: kick deny-list blocks Token issue (and related paths)
    sub_denied: {:forbidden, "sub_denied"},
    # x0146: minor × adult_social / nsfw Hard AccessGate (create / show / Token / takeover / handover / handover accept)
    content_rating_forbidden: {:forbidden, "content_rating_forbidden"},
    # x014a: JWT `tos_version` ≠ world `required_tos_version` (Token / Allocation issue)
    tos_reconsent_required: {:forbidden, "tos_reconsent_required"},
    lan_required: {:forbidden, "lan_required"},
    spawn_ticket_required: {:forbidden, "spawn_ticket_required"},
    spawn_ticket_invalid: {:forbidden, "spawn_ticket_invalid"},
    forbidden_scene_writer: {:forbidden, "scene_writer_forbidden"},
    attestation_room_mismatch: {:forbidden, "attestation_room_mismatch"},
    seal_room_mismatch: {:forbidden, "seal_room_mismatch"},
    owner_room_cap_exceeded: {:forbidden, "room_cap_exceeded"},
    # x0153 voice reports: 400 / 408 / 413
    invalid_body: {:bad_request, "invalid_body"},
    request_timeout: {:request_timeout, "request_timeout"},
    voice_report_too_large: {:request_entity_too_large, "voice_report_too_large"},
    # 404 — generic vs Room-specific (do not collapse shared `:not_found` into Room JSON)
    not_found: {:not_found, "not_found"},
    room_not_found: {:not_found, "room_not_found"},
    entry_not_found: {:not_found, "entry_not_found"},
    # 409
    already_exists: {:conflict, "room_already_exists"},
    host_claim_conflict: {:conflict, "host_claim_conflict"},
    handover_conflict: {:conflict, "handover_conflict"},
    handover_accept_conflict: {:conflict, "handover_accept_conflict"},
    takeover_conflict: {:conflict, "takeover_conflict"},
    host_lease_conflict: {:conflict, "host_lease_conflict"},
    scene_revision_conflict: {:conflict, "scene_revision_conflict"},
    # x0153: same (reporter, request_id) re-sent with different content
    request_id_conflict: {:conflict, "request_id_conflict"},
    # x0153: the case was closed by an operator (delete pending): a retry never resurrects it
    report_closed: {:conflict, "report_closed"},
    place_hashes_unavailable: {:conflict, "place_hashes_unavailable"},
    # 413
    scene_entries_exceeded: {:request_entity_too_large, "scene_budget_exceeded"},
    scene_bytes_exceeded: {:request_entity_too_large, "scene_budget_exceeded"},
    csr_pem_too_large: {:request_entity_too_large, "csr_pem_too_large"},
    # 422
    destructive_save_rejected: {:unprocessable_entity, "destructive_save_rejected"},
    ripple_rejected: {:unprocessable_entity, "ripple_rejected"},
    invalid_room_id: {:unprocessable_entity, "invalid_room_id"},
    # x0153 voice reports (attribution / signature / bounds)
    invalid_request_id: {:unprocessable_entity, "invalid_request_id"},
    invalid_report_reason: {:unprocessable_entity, "invalid_report_reason"},
    no_shared_issuance: {:unprocessable_entity, "no_shared_issuance"},
    clip_room_mismatch: {:unprocessable_entity, "clip_room_mismatch"},
    clip_limits_exceeded: {:unprocessable_entity, "clip_limits_exceeded"},
    clip_too_long: {:unprocessable_entity, "clip_too_long"},
    foreign_sender: {:unprocessable_entity, "foreign_sender"},
    attribution_mismatch: {:unprocessable_entity, "attribution_mismatch"},
    timestamp_outside_issuance: {:unprocessable_entity, "timestamp_outside_issuance"},
    invalid_signature: {:unprocessable_entity, "invalid_signature"},
    checkpoint_digest_mismatch: {:unprocessable_entity, "checkpoint_digest_mismatch"},
    checkpoint_inconsistent: {:unprocessable_entity, "checkpoint_inconsistent"},
    invalid_visibility: {:unprocessable_entity, "invalid_visibility"},
    invalid_content_rating: {:unprocessable_entity, "invalid_content_rating"},
    invalid_display_name: {:unprocessable_entity, "invalid_display_name"},
    invalid_description: {:unprocessable_entity, "invalid_description"},
    invalid_thumbnail_uri: {:unprocessable_entity, "invalid_thumbnail_uri"},
    invalid_federated_exhibit: {:unprocessable_entity, "invalid_federated_exhibit"},
    # x0147: rating changes are promote-only
    rating_demote_forbidden: {:unprocessable_entity, "rating_demote_forbidden"},
    missing_owner: {:unprocessable_entity, "missing_owner"},
    invalid_eligible: {:unprocessable_entity, "invalid_eligible"},
    invalid_denied: {:unprocessable_entity, "invalid_denied"},
    invalid_session_pub: {:unprocessable_entity, "invalid_session_pub"},
    invalid_role: {:unprocessable_entity, "invalid_role"},
    invalid_allocation_args: {:unprocessable_entity, "invalid_allocation_args"},
    invalid_wt_ticket_args: {:unprocessable_entity, "invalid_wt_ticket_args"},
    invalid_wt_ticket_ttl: {:internal_server_error, "invalid_wt_ticket_ttl"},
    wt_endpoint_unconfigured: {:internal_server_error, "wt_endpoint_unconfigured"},
    wt_endpoint_forbidden_aud: {:internal_server_error, "wt_endpoint_forbidden_aud"},
    invalid_args: {:unprocessable_entity, "invalid_csr_pem"},
    invalid_revision: {:unprocessable_entity, "invalid_revision"},
    invalid_target: {:unprocessable_entity, "invalid_target"},
    invalid_host_pub: {:unprocessable_entity, "invalid_host_pub"},
    invalid_entity_id: {:unprocessable_entity, "invalid_entity_id"},
    not_mesh_entry: {:unprocessable_entity, "not_mesh_entry"},
    ambiguous_entity_id: {:unprocessable_entity, "ambiguous_entity_id"},
    invalid_entry: {:unprocessable_entity, "invalid_entry"},
    parent_cycle: {:unprocessable_entity, "parent_cycle"},
    revision_mismatch: {:unprocessable_entity, "revision_mismatch"},
    invalid_manifest_blake3: {:unprocessable_entity, "invalid_manifest_blake3"},
    manifest_blake3_mismatch: {:unprocessable_entity, "manifest_blake3_mismatch"},
    missing_host_attestation: {:unprocessable_entity, "missing_host_attestation"},
    invalid_host_attestation: {:unprocessable_entity, "invalid_host_attestation"},
    stale_host_attestation: {:unprocessable_entity, "stale_host_attestation"},
    missing_world_seal: {:unprocessable_entity, "missing_world_seal"},
    extra_blake3_disabled: {:unprocessable_entity, "extra_blake3_disabled"},
    invalid_extra_blake3: {:unprocessable_entity, "invalid_extra_blake3"},
    seal_expired: {:unprocessable_entity, "seal_expired"},
    invalid_seal_exp: {:unprocessable_entity, "invalid_world_seal"},
    # 500 (client-facing labels kept)
    invalid_revision_server: {:internal_server_error, "invalid_revision"},
    openssl_failed: {:internal_server_error, "mtls_sign_failed"},
    sign_failed: {:internal_server_error, "mtls_sign_failed"},
    chmod_failed: {:internal_server_error, "mtls_sign_failed"},
    invalid_room_key: {:internal_server_error, "invalid_room_key"},
    token_issue_failed: {:internal_server_error, "token_issue_failed"},
    attestation_issue_failed: {:internal_server_error, "attestation_issue_failed"},
    invalid_scene_revision: {:internal_server_error, "invalid_scene_revision"},
    manifest_seal_issue_failed: {:internal_server_error, "manifest_seal_issue_failed"},
    manifest_seal_hash_unavailable: {:internal_server_error, "manifest_seal_hash_unavailable"},
    manifest_seal_hash_failed: {:internal_server_error, "manifest_seal_hash_failed"},
    ripple_verification_failed: {:internal_server_error, "ripple_verification_failed"},
    # 503
    storage_error: {:service_unavailable, "storage_unavailable"},
    # x0153: intake Port down / quarantine store down (nothing was accepted)
    intake_unavailable: {:service_unavailable, "voice_intake_unavailable"},
    clip_store_unavailable: {:service_unavailable, "voice_clip_store_unavailable"},
    # x014c: connection audit log write failed on Token issue (fail-closed)
    audit_log_failed: {:service_unavailable, "audit_log_unavailable"},
    auth_unavailable: {:service_unavailable, "auth_access_unavailable"},
    # s-1118: all configured relays down / overloaded / disabled (fail-closed)
    relay_unavailable: {:service_unavailable, "relay_unavailable"}
  }

  def call(conn, {:error, reason}) when is_map_key(@table, reason) do
    {status, error} = Map.fetch!(@table, reason)

    conn
    |> put_status(status)
    |> json(%{error: error})
  end

  # x0153: bounded signature verification is saturated — retry shortly (nothing stored).
  def call(conn, {:error, :verification_busy}) do
    conn
    |> put_resp_header("retry-after", "2")
    |> put_status(:service_unavailable)
    |> json(%{error: "verification_busy"})
  end

  # x0153: the Port rejected the clip with a stable code (e.g. `duplicate_seq`).
  def call(conn, {:error, {:clip_rejected, code}}) when is_binary(code) do
    conn
    |> put_status(:unprocessable_entity)
    |> json(%{error: "clip_rejected", reason: code})
  end

  def call(conn, {:error, {:invalid_room_token, log_ctx, reason}}) do
    Logger.warning("invalid Room Token (#{log_ctx} path): #{inspect(reason)}")

    conn
    |> put_status(:unauthorized)
    |> json(%{error: "invalid_room_token"})
  end

  def call(conn, {:error, {:token_issue_failed, reason}}) do
    Logger.error("Room Token issue failed: #{inspect(reason)}")

    conn
    |> put_status(:internal_server_error)
    |> json(%{error: "token_issue_failed"})
  end

  def call(conn, {:error, {:attestation_issue_failed, reason}}) do
    Logger.error("HostAttestation.generate failed: #{inspect(reason)}")

    conn
    |> put_status(:internal_server_error)
    |> json(%{error: "attestation_issue_failed"})
  end

  def call(conn, {:error, {:manifest_seal_issue_failed, reason}}) do
    Logger.error("ManifestSeal.generate failed: #{inspect(reason)}")

    conn
    |> put_status(:internal_server_error)
    |> json(%{error: "manifest_seal_issue_failed"})
  end

  def call(conn, {:error, {:cli_missing, _}}) do
    conn
    |> put_status(:internal_server_error)
    |> json(%{error: "manifest_seal_hash_unavailable"})
  end

  def call(conn, {:error, {:cli_failed, _, _}}) do
    conn
    |> put_status(:internal_server_error)
    |> json(%{error: "manifest_seal_hash_failed"})
  end

  def call(conn, {:error, {:unexpected_hash_output, _}}) do
    conn
    |> put_status(:internal_server_error)
    |> json(%{error: "manifest_seal_hash_failed"})
  end

  def call(conn, {:error, {:invalid_world_seal, _}}) do
    conn
    |> put_status(:unprocessable_entity)
    |> json(%{error: "invalid_world_seal"})
  end

  def call(conn, _error) do
    conn
    |> put_status(:internal_server_error)
    |> json(%{error: "internal_error"})
  end
end
