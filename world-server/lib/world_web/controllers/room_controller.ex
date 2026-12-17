defmodule WorldWeb.RoomController do
  @moduledoc """
  Room HTTP API: catalog, CRUD, Room Token issuance, epoch probe, and owner
  moderation/settings (`visibility`, `content_rating`, `eligible_hosts`,
  `rotate_room_key`, `kick`, `denied`).

  Guarantees:
  - Actions return `Plug.Conn` on success and `{:error, reason}` on failure;
    `WorldWeb.FallbackController` renders the HTTP status + JSON `error`.
  - Token issuance enforces ToS version, content rating, deny-list, visibility,
    and connection audit logging before returning credentials.

  Non-guarantees: host succession (`WorldWeb.RoomHostController`), scene/overlay
  mutation and ManifestSeal (`WorldWeb.RoomSceneController`), or PlaceRead/PlaceHashes
  (`WorldWeb.RoomPlaceController`).
  """

  use WorldWeb, :controller

  require Logger

  import WorldWeb.RoomAuthHelpers,
    only: [
      authorize_content_rating: 2,
      authorize_tos: 1,
      fetch_bearer: 1,
      normalize_owner_error: 1,
      normalize_room_lookup_error: 1,
      normalize_room_token_error: 2,
      require_room_token: 2,
      resolve_sub: 2,
      room_session_summary: 2,
      viewer_age_tier: 1
    ]

  alias World.AllocationToken
  alias World.Audit.ConnectionAuditLog
  alias World.ContentRating
  alias World.MtlsIssuer
  alias World.RoomAccess
  alias World.Rooms
  alias World.Rooms.RoomKeyGrace
  alias World.Token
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
    :audit_log_failed
  ]

  # x007c: catalog of rooms visible to the caller (no secrets).
  # x0146: `age_tier` from the auth JWT filters adult-rated rooms for minors (server-side).
  def index(conn, params) do
    with {:ok, viewer_sub} <- resolve_sub(conn, params),
         {:ok, rooms} <-
           Rooms.list_visible_summaries(conn, viewer_sub,
             mine_only: mine_only_param?(params),
             age_tier: viewer_age_tier(conn)
           ) do
      json(conn, %{rooms: rooms})
    end
  end

  defp mine_only_param?(params) do
    case Map.get(params, "mine") do
      v when v in ["1", "true", "TRUE", "yes", "YES"] -> true
      _ -> false
    end
  end

  @doc """
  x00d2 / #405: return `room_key_epoch` for an existing room.

  Authorization is any valid Room Token for `room_id` (guest or host). PoP is
  **not** required — this is a read-only probe so clients can skip Token reissue
  when the epoch is unchanged. **Host-role** Tokens also receive `denied_subs`
  so the active host can reclaim Presence / drop Intent sessions for kicked
  subs (#405). Guest probes omit the list (kick targets are not broadcast).
  """
  def show_room_key_epoch(conn, %{"room_id" => room_id}) do
    with {:ok, bearer} <- fetch_bearer(conn),
         {:ok, claims} <- Token.verify(bearer),
         :ok <- require_room_token(claims, room_id),
         {:ok, room} <- Rooms.get(room_id) do
      body = %{room_id: room_id, room_key_epoch: room.room_key_epoch}

      body =
        if claims["role"] == "host" do
          Map.put(body, :denied_subs, Rooms.denied_subs(room))
        else
          body
        end

      json(conn, body)
    else
      {:error, reason} -> normalize_room_token_error(reason, "room_key_epoch")
    end
  end

  # x0080: single-room session summary (no secrets) for Waiting / nomination polls.
  def show(conn, %{"room_id" => room_id} = params) do
    with {:ok, viewer_sub} <- resolve_sub(conn, params) do
      with {:ok, room} <- Rooms.get_session(room_id),
           :ok <- RoomAccess.authorize(conn, room.owner_sub, viewer_sub, room.visibility),
           # x0146: after visibility so an invisible room never leaks its rating to a minor.
           :ok <- authorize_content_rating(conn, room.content_rating) do
        json(conn, room_session_summary(room, viewer_sub))
      else
        {:error, reason} -> normalize_show_error(reason)
      end
    end
  end

  defp normalize_show_error(:not_found), do: {:error, :room_not_found}

  defp normalize_show_error(reason)
       when reason in [:invalid_room_id, :storage_error, :content_rating_forbidden],
       do: {:error, reason}

  # RoomAccess failures (visibility / lan / auth lookup) are all 403 for show.
  defp normalize_show_error(_reason), do: {:error, :visibility_forbidden}

  def create(conn, params) do
    room_id = Map.get(params, "room_id")
    visibility = Map.get(params, "visibility", "public")

    # x0146: absent or JSON null → default `all_ages` (the most restrictive band).
    # Gate precedes room_id / visibility validation: a minor asking for an adult rating
    # gets 403 before any 422 / 409 from `Rooms.create/4`.
    requested_rating = Map.get(params, "content_rating") || ContentRating.default()

    with {:ok, owner_sub} <- resolve_sub(conn, params),
         {:ok, rating} <- ContentRating.parse(requested_rating),
         # x0146: a minor cannot create an adult-rated room (Hard AccessGate; same as entry).
         :ok <- authorize_content_rating(conn, rating),
         {:ok, id, stored_visibility, wire_cap} <-
           Rooms.create(room_id, owner_sub, visibility, rating) do
      conn
      |> put_status(:created)
      |> json(%{
        room_id: id,
        owner_sub: owner_sub,
        visibility: stored_visibility,
        content_rating: rating,
        wire_cap: wire_cap
      })
    end
  end

  # Typical ECDSA/RSA CSR PEM is a few KB; cap rejects disk/openssl DoS bodies.
  @csr_pem_max_bytes 16_384

  def create_token(conn, %{"room_id" => room_id} = params) do
    role = Map.get(params, "role", "guest")

    with {:ok, csr_pem} <- optional_csr_pem(params),
         {:ok, sub} <- resolve_sub(conn, params),
         {:ok, session_pub} <- decode_token_session_pub(params) do
      issue_token(conn, room_id, role, sub, session_pub, csr_pem)
    end
  end

  defp optional_csr_pem(params) do
    case Map.get(params, "csr_pem") do
      pem when is_binary(pem) and pem != "" and byte_size(pem) <= @csr_pem_max_bytes ->
        {:ok, pem}

      pem when is_binary(pem) and byte_size(pem) > @csr_pem_max_bytes ->
        {:error, :csr_pem_too_large}

      _ ->
        {:ok, nil}
    end
  end

  defp decode_token_session_pub(params) do
    case Map.get(params, "session_pub") do
      pub when is_binary(pub) and pub != "" -> Token.decode_session_pub(pub)
      _ -> {:error, :invalid_session_pub}
    end
  end

  def update_visibility(conn, %{"room_id" => room_id} = params) do
    visibility = Map.get(params, "visibility")

    with {:ok, sub} <- resolve_sub(conn, params),
         {:ok, stored_visibility} <-
           room_id
           |> Rooms.set_visibility(sub, visibility || "")
           |> normalize_owner_error() do
      json(conn, %{room_id: room_id, visibility: stored_visibility})
    end
  end

  @doc """
  x0147: owner promotes `content_rating` (body `%{"content_rating" => rating}`; stricter band
  only). A promotion rotates `room_key` / `room_key_epoch`, so earlier Room Token key material
  is stale and re-issue is refused for minors (x0146). Same rating is a no-op (current epoch).
  The caller's own tier must be allowed to hold the **target** rating (a minor-tier owner
  cannot promote to an adult rating).
  """
  def update_content_rating(conn, %{"room_id" => room_id} = params) do
    with {:ok, sub} <- resolve_sub(conn, params),
         {:ok, rating} <- ContentRating.parse(Map.get(params, "content_rating")),
         :ok <- authorize_content_rating(conn, rating),
         {:ok, stored, epoch} <-
           room_id
           |> Rooms.promote_content_rating(sub, rating)
           |> normalize_owner_error() do
      json(conn, %{room_id: room_id, content_rating: stored, room_key_epoch: epoch})
    end
  end

  @doc """
  x009e: owner replaces `eligible_host_subs` (takeover allow-list). Body `%{"subs" => [sub…]}`.
  Empty list = owner-only takeover.
  """
  def update_eligible_hosts(conn, %{"room_id" => room_id} = params) do
    subs = Map.get(params, "subs", [])

    with {:ok, sub} <- resolve_sub(conn, params),
         {:ok, stored_subs} when is_list(stored_subs) <-
           room_id
           |> Rooms.set_eligible_host_subs(sub, subs)
           |> normalize_owner_error() do
      json(conn, %{room_id: room_id, eligible_host_subs: stored_subs})
    end
  end

  # Token paths never create rooms (x0021): owner is only set by POST /rooms.
  # x003e: session_pub (32B) is required and embedded as cnf.spk.
  # x004e: also returns wire_cap + Allocation Token for Relay Agent mTLS.
  # x0066: optional csr_pem → mtls client cert (world-issued; CSR Subject ignored).
  # x0069: room_key (URL-safe base64 of 32B) for Zenoh payload AEAD — not in Allocation JWT.
  # x007e: room_key_epoch accompanies room_key (Allocation JWT still has neither).
  # x0080 / #308: host role gated by active_host_sub / owner-resume / claim;
  # Host Token issue does **not** activate lease — first host mutating API does.
  # x0155: guest success also returns WT ticket + wt_endpoint (aud = Gateway URI).
  # Host role / invalid wire_cap → no ticket (fail-closed); Allocation stays native path.
  defp issue_token(conn, room_id, role, sub, session_pub, csr_pem) do
    relay_id = Application.fetch_env!(:world, :default_relay_id)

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
         {:ok, room_key_b64} <- Rooms.room_key_for_token(room.room_key),
         {:ok, token, room_jti, ttl} <- Token.generate(room_id, role, sub, session_pub),
         {:ok, allocation_token, alloc_jti, _} <-
           AllocationToken.generate(room_id, role, sub, room.wire_cap, relay_id, room_jti),
         {:ok, wt} <- maybe_issue_wt_ticket(role, room_id, sub, room.wire_cap, session_pub),
         {:ok, mtls} <- maybe_issue_mtls(csr_pem, role),
         # x014c: persist issuance metadata **before** any credential leaves this process.
         # A failed write returns an error body with no Token / Allocation / key material.
         :ok <- record_connection_audit(conn, room, sub, token, room_jti, session_pub, mtls) do
      Logger.metadata(jti: room_jti)

      Logger.info(
        "room token issued room_jti=#{room_jti} alloc_jti=#{alloc_jti} sub=#{sub} room_id=#{room_id} room_key_epoch=#{room.room_key_epoch} state=#{room.state}"
      )

      World.Metrics.inc(:token_issue_total)

      body = %{
        token: token,
        expires_in: ttl,
        room_id: room_id,
        role: role,
        sub: sub,
        visibility: room.visibility,
        content_rating: room.content_rating,
        # x014b: voice path gate — constant false this wave (Relay only; no S2S lookup here).
        allow_p2p: VoiceRouting.allow_p2p(viewer_age_tier(conn)),
        wire_cap: room.wire_cap,
        room_key: room_key_b64,
        room_key_epoch: room.room_key_epoch,
        allocation_token: allocation_token,
        token_type: "Bearer",
        state: room.state,
        active_host_sub: room.active_host_sub
      }

      # x0155: guest-only WT ticket (Browser matches aud to wt_endpoint).
      body =
        if wt do
          Map.merge(body, %{wt_ticket: wt.ticket, wt_endpoint: wt.endpoint})
        else
          body
        end

      # x007e: host Token may carry RoomKeyGrace prev for dual-open after restart / late sync.
      # Guests never receive prev (no client multi-key buffer).
      body =
        if role == "host" do
          maybe_put_room_key_prev(body, room_id)
        else
          body
        end

      body =
        if mtls do
          Map.put(body, :mtls, %{
            client_cert_pem: mtls.client_cert_pem,
            ca_cert_pem: mtls.ca_cert_pem,
            expires_at: DateTime.to_iso8601(mtls.expires_at)
          })
        else
          body
        end

      json(conn, body)
    else
      reason ->
        if count_token_issue_error?(reason) do
          World.Metrics.inc(:token_issue_errors_total)
        end

        normalize_token_issue_error(reason)
    end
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
              :auth_unavailable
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
              :tos_reconsent_required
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

  # x0066: csr_pem present → sign; absent → no mtls field (Relay Agent path may still apply).
  # CA 未設定 / 読めない: csr を無視して Token を返す（Agent 併存）。
  # CA 設定あり・署名失敗（openssl）: Token ごと 5xx（WAN で world 発行を選んだ経路の fail-closed）。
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

  @doc """
  x00a0: Owner Room key rotate (manual revoke without deny-list).
  """
  def rotate_room_key(conn, %{"room_id" => room_id} = params) do
    with {:ok, sub} <- resolve_sub(conn, params),
         {:ok, rotated} <-
           room_id
           |> Rooms.rotate_room_key(sub)
           |> normalize_owner_error(),
         {:ok, epoch} <- rotated_epoch(room_id, rotated) do
      json(conn, %{room_id: room_id, room_key_epoch: epoch})
    end
  end

  @doc """
  x0105: Owner kick — add `sub` to `denied_subs` + rotate key in one CAS.
  Body `%{"sub" => target_sub}`.
  """
  def kick(conn, %{"room_id" => room_id} = params) do
    target = Map.get(params, "sub")

    with {:ok, owner_sub} <- resolve_sub(conn, params),
         :ok <- require_kick_target(target),
         {:ok, epoch, denied} <-
           room_id
           |> Rooms.kick_sub(owner_sub, target)
           |> normalize_kick_error() do
      # x015c / D18: best-effort Gateway revoke (kick HTTP stays 200 on notify miss).
      _ = World.GatewayNotify.revoke(room_id, target, "kick")

      json(conn, %{
        room_id: room_id,
        room_key_epoch: epoch,
        denied_subs: denied
      })
    end
  end

  defp require_kick_target(sub) when is_binary(sub) and sub != "", do: :ok
  defp require_kick_target(_), do: {:error, :invalid_target}

  defp normalize_kick_error({:ok, epoch, denied}), do: {:ok, epoch, denied}
  defp normalize_kick_error({:error, :forbidden_host}), do: {:error, :owner_only}
  defp normalize_kick_error({:error, :not_found}), do: {:error, :room_not_found}
  defp normalize_kick_error(other), do: other

  @doc """
  x0105: owner replaces `denied_subs`. Body `%{"subs" => [sub…]}`.
  """
  def update_denied(conn, %{"room_id" => room_id} = params) do
    subs = Map.get(params, "subs", [])

    with {:ok, sub} <- resolve_sub(conn, params),
         {:ok, stored_subs} when is_list(stored_subs) <-
           room_id
           |> Rooms.set_denied_subs(sub, subs)
           |> normalize_owner_error() do
      # x015c: revoke denied subs (idempotent no-op when Gateway has no session).
      _ = World.GatewayNotify.revoke_many(room_id, stored_subs, "denied")

      json(conn, %{room_id: room_id, denied_subs: stored_subs})
    end
  end

  defp reject_denied_sub(room, sub) do
    if Rooms.denied?(room, sub), do: {:error, :sub_denied}, else: :ok
  end

  defp rotated_epoch(_room_id, epoch) when is_integer(epoch), do: {:ok, epoch}

  defp rotated_epoch(room_id, :noop) do
    with {:ok, room} <- Rooms.get(room_id) |> normalize_room_lookup_error() do
      {:ok, room.room_key_epoch}
    end
  end
end
