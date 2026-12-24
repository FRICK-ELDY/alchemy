defmodule WorldWeb.RoomAuthHelpers do
  @moduledoc """
  Shared HTTP authentication, PoP verification, room-token error normalization,
  and session summary helpers for Room controllers.

  Guarantees:
  - Fail-closed age-tier (`viewer_age_tier/1`), ToS version (`authorize_tos/1`),
    and content-rating (`authorize_content_rating/2`) gates.
  - Host Room Token verification requires `role == "host"`, matching `room_id`,
    and `cnf.spk` HTTP PoP (`require_http_pop/2`).
  - Ambiguous domain atoms (`:not_found`, `:forbidden_host`, `:conflict`) are
    normalized consistently for `WorldWeb.FallbackController`.

  Non-guarantees: HTTP route dispatch, business state transitions, or SpawnTicket
  consumption/release.

  Internal helper module shared by `WorldWeb.RoomController`,
  `WorldWeb.RoomHostController`, `WorldWeb.RoomSceneController`, and
  `WorldWeb.RoomPlaceController`.
  """

  import Plug.Conn, only: [get_req_header: 2]

  alias World.AgeTier
  alias World.ContentRating
  alias World.HttpPop
  alias World.Rooms
  alias World.Rooms.CatalogPreview
  alias World.TosVersion
  alias World.Verifier

  # Atoms that Room Token / host auth paths pass through to FallbackController unchanged.
  # Anything else on those paths is treated as a Room Token verify failure (logged, 401).
  @room_token_passthrough [
    :missing_bearer,
    :pop_required,
    :room_mismatch,
    :room_not_found,
    :invalid_room_id,
    :storage_error,
    :ripple_rejected,
    :ripple_verification_failed
  ]

  @doc false
  def viewer_age_tier(conn), do: AgeTier.from_claims(conn.assigns[:auth_claims])

  @doc false
  def authorize_content_rating(conn, rating),
    do: ContentRating.authorize(rating, viewer_age_tier(conn))

  @doc false
  def authorize_tos(conn), do: TosVersion.authorize(conn.assigns[:auth_claims])

  @doc false
  def require_room_rating(conn, room_id) do
    with {:ok, room} <- room_id |> Rooms.get() |> normalize_room_lookup_error() do
      authorize_content_rating(conn, room.content_rating)
    end
  end

  @doc false
  def normalize_room_lookup_error({:error, :not_found}), do: {:error, :room_not_found}
  def normalize_room_lookup_error(other), do: other

  @doc false
  def normalize_owner_error({:error, :forbidden_host}), do: {:error, :owner_only}
  def normalize_owner_error(other), do: normalize_room_lookup_error(other)

  @doc false
  def resolve_sub(conn, params) do
    case conn.assigns[:auth_sub] do
      sub when is_binary(sub) and sub != "" ->
        {:ok, sub}

      _ ->
        if Application.get_env(:world, :allow_anon_tokens, false) do
          {:ok, Map.get(params, "sub", "anon")}
        else
          {:error, :anon_disabled}
        end
    end
  end

  @doc false
  def room_session_summary(room, viewer_sub) do
    role_hint = if room.owner_sub == viewer_sub, do: "owner", else: "joinable"
    room = Rooms.lease_view_public(room)

    %{
      room_id: room.room_id,
      visibility: room.visibility,
      content_rating: room.content_rating,
      owner_sub: room.owner_sub,
      role_hint: role_hint,
      state: room.state,
      active_host_sub: room.active_host_sub,
      handover_candidate_sub: room.handover_candidate_sub,
      display_name:
        CatalogPreview.sanitize_for_catalog(
          room.display_name,
          CatalogPreview.max_display_name_chars()
        ),
      description:
        CatalogPreview.sanitize_for_catalog(
          room.description,
          CatalogPreview.max_description_chars()
        ),
      thumbnail_uri: CatalogPreview.sanitize_thumbnail_uri_for_catalog(room.thumbnail_uri)
    }
  end

  @doc false
  def fetch_bearer(conn) do
    case get_req_header(conn, "authorization") do
      ["Bearer " <> token] when byte_size(token) > 0 -> {:ok, token}
      _ -> {:error, :missing_bearer}
    end
  end

  @doc false
  def require_room_token(%{"room_id" => token_room}, room_id) do
    if token_room == room_id, do: :ok, else: {:error, :room_mismatch}
  end

  def require_room_token(_, _), do: {:error, :room_mismatch}

  # HTTP_* capabilities (scene / attest / seal) are defined in alchemy-protocol
  # `sim_capability` (x002a). Elixir cannot import that crate — keep `role == "host"`
  # here in lockstep with the protocol table.
  # x0081: host routes also require `cnf.spk` PoP (stolen Token alone → 401).
  @doc false
  def require_host_token(%{"role" => "host", "room_id" => token_room}, room_id) do
    if token_room == room_id do
      :ok
    else
      {:error, :room_mismatch}
    end
  end

  def require_host_token(_, _), do: {:error, :not_host_token}

  @doc false
  def require_http_pop(conn, claims) do
    body =
      case conn.assigns do
        %{raw_body: body} when is_binary(body) -> body
        _ -> ""
      end

    case HttpPop.verify(conn, claims, conn.method, conn.request_path, body) do
      :ok -> :ok
      {:error, _} -> {:error, :pop_required}
    end
  end

  @doc false
  def normalize_room_token_error(reason, log_ctx, extra \\ [])

  def normalize_room_token_error(:not_host_token, _log_ctx, _extra),
    do: {:error, :host_role_required}

  def normalize_room_token_error(:forbidden_host, _log_ctx, _extra),
    do: {:error, :host_role_forbidden}

  # x010e: kick deny-list on host mutating / ensure paths (renew before clear races).
  def normalize_room_token_error(:sub_denied, _log_ctx, _extra),
    do: {:error, :sub_denied}

  # Lease renew CAS lost (handover / takeover raced) — Token may still verify.
  def normalize_room_token_error(:conflict, _log_ctx, _extra),
    do: {:error, :host_lease_conflict}

  def normalize_room_token_error(:not_found, _log_ctx, _extra), do: {:error, :room_not_found}

  def normalize_room_token_error(reason, log_ctx, extra) do
    if reason in @room_token_passthrough or reason in extra do
      {:error, reason}
    else
      {:error, {:invalid_room_token, log_ctx, reason}}
    end
  end

  @doc false
  def verify_room_snapshot_ripple(room_id, actor_sub, operation, diff, params) do
    with {:ok, room} <- Rooms.get(room_id) do
      projected = Rooms.lease_view_public(room)

      ctx =
        diff
        |> Map.merge(%{
          operation: operation,
          actor_sub: actor_sub,
          owner_sub: room.owner_sub,
          editor_subs: Rooms.editor_subs(room),
          active_host_sub: projected.active_host_sub
        })
        |> maybe_put_op_chain_hash(params)

      Verifier.check_ripple(room_id, :room_snapshot, ctx)
    end
  end

  defp maybe_put_op_chain_hash(ctx, params) when is_map(params) do
    case Map.get(params, "op_chain_hash") do
      hash when is_binary(hash) and hash != "" -> Map.put(ctx, :op_chain_hash, hash)
      _ -> ctx
    end
  end
end
