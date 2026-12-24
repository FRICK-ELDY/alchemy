defmodule WorldWeb.RoomController do
  @moduledoc """
  Room HTTP API: catalog, CRUD, Room Token issuance, epoch probe, and owner
  moderation/settings (`visibility`, `content_rating`, `eligible_hosts`,
  `rotate_room_key`, `kick`, `denied`).

  Guarantees:
  - Actions return `Plug.Conn` on success and `{:error, reason}` on failure;
    `WorldWeb.FallbackController` renders the HTTP status + JSON `error`.
  - Token issuance delegates to `WorldWeb.RoomTokenIssuer`, enforcing ToS version,
    content rating, deny-list, visibility, and connection audit logging before
    returning credentials.

  Non-guarantees: host succession (`WorldWeb.RoomHostController`), scene/overlay
  mutation and ManifestSeal (`WorldWeb.RoomSceneController`), or PlaceRead/PlaceHashes
  (`WorldWeb.RoomPlaceController`).
  """

  use WorldWeb, :controller

  import WorldWeb.RoomAuthHelpers,
    only: [
      authorize_content_rating: 2,
      fetch_bearer: 1,
      normalize_owner_error: 1,
      normalize_room_lookup_error: 1,
      normalize_room_token_error: 2,
      require_room_token: 2,
      resolve_sub: 2,
      room_session_summary: 2,
      viewer_age_tier: 1
    ]

  alias World.ContentRating
  alias World.RoomAccess
  alias World.Rooms
  alias World.Rooms.CatalogPreview
  alias World.Token
  alias WorldWeb.RoomTokenIssuer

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
    # gets 403 before any 422 / 409 from `Rooms.create/5`.
    requested_rating = Map.get(params, "content_rating") || ContentRating.default()

    with {:ok, owner_sub} <- resolve_sub(conn, params),
         {:ok, rating} <- ContentRating.parse(requested_rating),
         # x0146: a minor cannot create an adult-rated room (Hard AccessGate; same as entry).
         :ok <- authorize_content_rating(conn, rating),
         {:ok, display_name} <- CatalogPreview.parse_display_name(Map.get(params, "display_name")),
         {:ok, description} <- CatalogPreview.parse_description(Map.get(params, "description")),
         {:ok, thumbnail_uri} <-
           CatalogPreview.parse_thumbnail_uri(Map.get(params, "thumbnail_uri")),
         {:ok, id, stored_visibility, wire_cap} <-
           Rooms.create(room_id, owner_sub, visibility, rating,
             display_name: display_name,
             description: description,
             thumbnail_uri: thumbnail_uri
           ) do
      conn
      |> put_status(:created)
      |> json(%{
        room_id: id,
        owner_sub: owner_sub,
        visibility: stored_visibility,
        content_rating: rating,
        display_name: display_name,
        description: description,
        thumbnail_uri: thumbnail_uri,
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
         {:ok, session_pub} <- decode_token_session_pub(params),
         {:ok, body} <- RoomTokenIssuer.issue(conn, room_id, role, sub, session_pub, csr_pem) do
      json(conn, body)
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
  s-1115: owner updates `allow_federated_exhibit` opt-in consent flag (default false).
  Body `%{"allow_federated_exhibit" => true | false}`.
  """
  def update_federated_exhibit(conn, %{"room_id" => room_id} = params) do
    allow = Map.get(params, "allow_federated_exhibit")

    with {:ok, sub} <- resolve_sub(conn, params),
         {:ok, stored} <-
           room_id
           |> Rooms.set_allow_federated_exhibit(sub, allow)
           |> normalize_owner_error() do
      json(conn, %{room_id: room_id, allow_federated_exhibit: stored})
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

  defp rotated_epoch(_room_id, epoch) when is_integer(epoch), do: {:ok, epoch}

  defp rotated_epoch(room_id, :noop) do
    with {:ok, room} <- Rooms.get(room_id) |> normalize_room_lookup_error() do
      {:ok, room.room_key_epoch}
    end
  end
end
