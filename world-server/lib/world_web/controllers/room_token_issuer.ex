defmodule WorldWeb.RoomTokenIssuer do
  @moduledoc """
  Room Token, Allocation Token, WebTransport ticket, and mTLS client certificate issuance
  for `WorldWeb.RoomController.create_token/2`.

  Guarantees:
  - Enforces ToS version, visibility ACL, content-rating Hard AccessGate, deny-list, and
    host-role authorization before generating any credentials.
  - Persists connection audit metadata (`World.Audit.ConnectionAuditLog`) before returning
    credentials (fail-closed: failed audit write returns `{:error, :audit_log_failed}` with no
    token or key material).
  - Normalizes domain errors to `WorldWeb.FallbackController` atoms and increments server-side
    error metrics only for infrastructure/signing failures.

  Non-guarantees: room creation, host lease activation (first host mutating API activates),
  or HTTP response serialization (handled by `WorldWeb.RoomController`).
  """

  require Logger

  import WorldWeb.RoomAuthHelpers,
    only: [
      authorize_content_rating: 2,
      authorize_tos: 1,
      viewer_age_tier: 1
    ]

  alias World.AllocationToken
  alias World.Audit.ConnectionAuditLog
  alias World.MtlsIssuer
  alias World.Relay
  alias World.RoomAccess
  alias World.Rooms
  alias World.Rooms.RoomKeyGrace
  alias World.Token
  alias World.Verifier
  alias World.VoiceRouting
  alias World.WtTicket

  @token_issue_passthrough [
    :openssl_failed,
    :sign_failed,
    :chmod_failed,
    :invalid_allocation_args,
    :invalid_wt_ticket_args,
    :invalid_wt_ticket_ttl,
    :wt_endpoint_unconfigured,
    :wt_endpoint_forbidden_aud,
    :invalid_args,
    :invalid_room_id,
    :invalid_room_key,
    :room_not_found,
    :invalid_revision,
    :visibility_forbidden,
    :lan_required,
    :auth_unavailable,
    :invalid_role,
    :storage_error,
    # x0105: kick deny-list
    :sub_denied,
    # x0146: minor × adult_social / nsfw Hard AccessGate
    :content_rating_forbidden,
    # x014a: JWT `tos_version` ≠ `required_tos_version`
    :tos_reconsent_required,
    # x014c: connection audit row could not be persisted (no credentials returned)
    :audit_log_failed,
    # s-1117: Verifier.verify_ripple(:grant) reject / engine failure
    :ripple_rejected,
    :ripple_verification_failed,
    # s-1118: all configured relays down/overloaded/disabled (fail-closed 503)
    :relay_unavailable
  ]

  @doc """
  Authorize the caller and issue Room Token + Allocation Token + optional WT ticket / mTLS cert.

  Returns `{:ok, response_body_map}` on success or `{:error, reason}` normalized for
  `WorldWeb.FallbackController`.
  """
  @spec issue(Plug.Conn.t(), String.t(), String.t(), String.t(), binary(), String.t() | nil) ::
          {:ok, map()} | {:error, term()}
  def issue(conn, room_id, role, sub, session_pub, csr_pem) do
    # x014a: Terms gate first — it depends on the caller only, so it leaks nothing about the
    # room (existence / rating / visibility) and no Token / Allocation material is built.
    with :ok <- authorize_tos(conn),
         {:ok, room} <- Rooms.get(room_id),
         :ok <- RoomAccess.authorize(conn, room.owner_sub, sub, room.visibility),
         # x0146: Hard AccessGate before any Token / Allocation material. Runs after the
         # visibility ACL so an invisible room never leaks its rating to a minor.
         :ok <- authorize_content_rating(conn, room.content_rating),
         :ok <- reject_denied_sub(room, sub),
         :ok <- authorize_role_cached(room, role, sub),
         room = Rooms.lease_view_public(room),
         :ok <-
           Verifier.check_ripple(room_id, :grant, %{
             operation: :room_token,
             actor_sub: sub,
             owner_sub: room.owner_sub,
             role: role,
             active_host_sub: room.active_host_sub,
             visibility: room.visibility,
             content_rating: room.content_rating,
             room_key_epoch: room.room_key_epoch,
             denied_subs: Rooms.denied_subs(room)
           }),
         {:ok, relay} <- Relay.select_relay(),
         {:ok, room_key_b64} <- Rooms.room_key_for_token(room.room_key),
         {:ok, token, room_jti, ttl} <- Token.generate(room_id, role, sub, session_pub),
         {:ok, allocation_token, alloc_jti, _} <-
           AllocationToken.generate(room_id, role, sub, room.wire_cap, relay.relay_id, room_jti),
         {:ok, wt} <- maybe_issue_wt_ticket(role, room_id, sub, room.wire_cap, session_pub),
         {:ok, mtls} <- maybe_issue_mtls(csr_pem, role),
         # x014c: persist issuance metadata **before** any credential leaves this process.
         # A failed write returns an error body with no Token / Allocation / key material.
         :ok <- record_connection_audit(conn, room, sub, token, room_jti, session_pub, mtls) do
      Logger.metadata(jti: room_jti)

      Logger.info(
        "room token issued room_jti=#{room_jti} alloc_jti=#{alloc_jti} sub=#{sub} room_id=#{room_id} relay_id=#{relay.relay_id} room_key_epoch=#{room.room_key_epoch} state=#{room.state}"
      )

      World.Metrics.inc(:token_issue_total)

      {:ok,
       build_token_response(conn, room, %{
         room_id: room_id,
         role: role,
         sub: sub,
         token: token,
         ttl: ttl,
         room_key_b64: room_key_b64,
         allocation_token: allocation_token,
         relay: relay,
         wt: wt,
         mtls: mtls
       })}
    else
      reason ->
        if count_token_issue_error?(reason) do
          World.Metrics.inc(:token_issue_errors_total)
        end

        normalize_token_issue_error(reason)
    end
  end

  defp build_token_response(conn, room, issued) do
    body = %{
      token: issued.token,
      expires_in: issued.ttl,
      room_id: issued.room_id,
      role: issued.role,
      sub: issued.sub,
      visibility: room.visibility,
      content_rating: room.content_rating,
      # x014b: voice path gate — constant false this wave (Relay only; no S2S lookup here).
      allow_p2p: VoiceRouting.allow_p2p(viewer_age_tier(conn)),
      wire_cap: room.wire_cap,
      room_key: issued.room_key_b64,
      room_key_epoch: room.room_key_epoch,
      allocation_token: issued.allocation_token,
      relay_id: issued.relay.relay_id,
      token_type: "Bearer",
      state: room.state,
      active_host_sub: room.active_host_sub
    }

    body
    |> maybe_put_relay_urls(issued.relay)
    |> maybe_put_wt_ticket(issued.wt)
    |> maybe_put_host_prev_key(issued.role, issued.room_id)
    |> maybe_put_mtls(issued.mtls)
  end

  # s-1118: include selected relay endpoints when configured on the node.
  defp maybe_put_relay_urls(body, relay) do
    body
    |> maybe_put_non_nil(:relay_allocate_url, relay.allocate_url)
    |> maybe_put_non_nil(:relay_connect_url, relay.connect_url)
  end

  defp maybe_put_non_nil(map, _key, nil), do: map
  defp maybe_put_non_nil(map, key, val), do: Map.put(map, key, val)

  # x0155: guest-only WT ticket (Browser matches aud to wt_endpoint).
  defp maybe_put_wt_ticket(body, nil), do: body

  defp maybe_put_wt_ticket(body, wt),
    do: Map.merge(body, %{wt_ticket: wt.ticket, wt_endpoint: wt.endpoint})

  # x007e: host Token may carry RoomKeyGrace prev for dual-open after restart / late sync.
  # Guests never receive prev (no client multi-key buffer).
  defp maybe_put_host_prev_key(body, "host", room_id), do: maybe_put_room_key_prev(body, room_id)
  defp maybe_put_host_prev_key(body, _role, _room_id), do: body

  defp maybe_put_mtls(body, nil), do: body

  defp maybe_put_mtls(body, mtls) do
    Map.put(body, :mtls, %{
      client_cert_pem: mtls.client_cert_pem,
      ca_cert_pem: mtls.ca_cert_pem,
      expires_at: DateTime.to_iso8601(mtls.expires_at)
    })
  end

  # x014c: metadata only (see `World.Audit.ConnectionAuditLog`); never the JWT, room_key or CSR.
  # `allocated_at` / `expires_at` are the issued Room Token's own `iat` / `exp` (not wall-clock
  # after Allocation / mTLS signing), so the recorded validity matches the JWT exactly.
  defp record_connection_audit(conn, room, sub, token, room_jti, session_pub, mtls) do
    case Joken.peek_claims(token) do
      {:ok, %{"iat" => iat, "exp" => exp}} when is_integer(iat) and is_integer(exp) ->
        {client_ip, client_port} = WorldWeb.ClientIp.audit_peer(conn)

        ConnectionAuditLog.record(%{
          user_id: sub,
          room_id: room.room_id,
          room_jti: room_jti,
          session_pub_spk: Base.url_encode64(session_pub, padding: false),
          room_key_epoch: room.room_key_epoch,
          client_ip: client_ip,
          client_port: client_port,
          content_rating: room.content_rating,
          cert_fingerprint: mtls && mtls.cert_fingerprint,
          allocated_at: DateTime.from_unix!(iat),
          expires_at: DateTime.from_unix!(exp)
        })

      other ->
        Logger.error(
          "connection audit skipped: Room Token claims unreadable (#{audit_claims_tag(other)})"
        )

        {:error, :audit_log_failed}
    end
  end

  # Log only a coarse tag, never claim values.
  defp audit_claims_tag({:error, _}), do: "peek_failed"
  defp audit_claims_tag(_), do: "iat_or_exp_missing"

  # Server-side issue failures only — client authz / validation rejects stay out of the counter.
  defp count_token_issue_error?({:error, reason})
       when reason in [
              :openssl_failed,
              :sign_failed,
              :chmod_failed,
              :invalid_room_key,
              :storage_error,
              :auth_unavailable,
              :ripple_verification_failed,
              :relay_unavailable
            ],
       do: true

  defp count_token_issue_error?({:error, reason})
       when reason in [
              :not_found,
              :forbidden_host,
              :conflict,
              :forbidden_visibility,
              :lan_required,
              :invalid_role,
              :invalid_room_id,
              :invalid_args,
              :invalid_allocation_args,
              :invalid_wt_ticket_args,
              :sub_denied,
              :content_rating_forbidden,
              :tos_reconsent_required,
              :ripple_rejected
            ],
       do: false

  defp count_token_issue_error?({:error, _}), do: true
  defp count_token_issue_error?(_), do: true

  # Token issue: `:conflict` = host claim CAS lost; `:forbidden_host` = host role denied.
  defp normalize_token_issue_error({:error, :forbidden_host}), do: {:error, :host_role_forbidden}
  defp normalize_token_issue_error({:error, :conflict}), do: {:error, :host_claim_conflict}
  defp normalize_token_issue_error({:error, :not_found}), do: {:error, :room_not_found}
  # Domain ACL atom → HTTP-boundary atom (Fallback table key).
  defp normalize_token_issue_error({:error, :forbidden_visibility}),
    do: {:error, :visibility_forbidden}

  defp normalize_token_issue_error({:error, reason}) when reason in @token_issue_passthrough,
    do: {:error, reason}

  defp normalize_token_issue_error({:error, reason}),
    do: {:error, {:token_issue_failed, reason}}

  defp normalize_token_issue_error(reason), do: {:error, {:token_issue_failed, reason}}

  # x007e: attach in-grace prev key for host dual-open (guest Tokens omit).
  defp maybe_put_room_key_prev(body, room_id) when is_map(body) and is_binary(room_id) do
    case RoomKeyGrace.get(room_id) do
      {:ok, %{prev_key: hex, prev_epoch: epoch}} ->
        case Rooms.room_key_for_token(hex) do
          {:ok, b64} ->
            body
            |> Map.put(:room_key_prev, b64)
            |> Map.put(:room_key_prev_epoch, epoch)

          {:error, _} ->
            body
        end

      :miss ->
        body
    end
  end

  defp maybe_put_room_key_prev(body, _), do: body

  # x0155: WT ticket is guest-only. Host Token succeeds without ticket / wt_endpoint.
  # Invalid / missing wire_cap fail-closed via WtTicket.generate (guest path only).
  defp maybe_issue_wt_ticket("guest", room_id, sub, wire_cap, session_pub) do
    case WtTicket.generate(room_id, sub, wire_cap, session_pub) do
      {:ok, ticket, _jti, endpoint, _ttl} ->
        {:ok, %{ticket: ticket, endpoint: endpoint}}

      {:error, _} = err ->
        err
    end
  end

  defp maybe_issue_wt_ticket("host", _room_id, _sub, _wire_cap, _session_pub), do: {:ok, nil}

  defp maybe_issue_wt_ticket(_role, _room_id, _sub, _wire_cap, _session_pub),
    do: {:error, :invalid_role}

  # x0066: csr_pem present → sign; absent → no mtls field (Relay Agent path may still apply).
  # CA 未設定 / 読めない: csr を無視して Token を返す（Agent 併存）。
  # CA 設定あり・署名失敗（openssl）: Token ごと 5xx（WAN で world 発行を選んだ経路の fail-closed）。
  defp maybe_issue_mtls(nil, _role), do: {:ok, nil}
  defp maybe_issue_mtls("", _role), do: {:ok, nil}

  defp maybe_issue_mtls(csr_pem, role) when is_binary(csr_pem) do
    if MtlsIssuer.configured?() do
      case MtlsIssuer.issue(csr_pem, role) do
        {:ok, mtls} ->
          {:ok, mtls}

        {:error, :ca_not_configured} ->
          {:ok, nil}

        {:error, :ca_unreadable} ->
          Logger.warning("csr_pem ignored: MTLS CA unreadable (x0066 Agent coexistence)")
          {:ok, nil}

        {:error, other} ->
          {:error, other}
      end
    else
      Logger.info("csr_pem ignored: MTLS CA not configured (x0066 coexistence)")
      {:ok, nil}
    end
  end

  # x0080: host role = active_host_sub / claimed host / owner resume from unclaimed dormant.
  defp authorize_role_cached(_room, "guest", _sub), do: :ok
  defp authorize_role_cached(%{} = room, "host", sub), do: Rooms.authorize_host_role(room, sub)
  defp authorize_role_cached(_room, _role, _sub), do: {:error, :invalid_role}

  defp reject_denied_sub(room, sub) do
    if Rooms.denied?(room, sub), do: {:error, :sub_denied}, else: :ok
  end
end
