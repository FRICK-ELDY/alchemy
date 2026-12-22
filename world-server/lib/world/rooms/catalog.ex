defmodule World.Rooms.Catalog do
  @moduledoc """
  Room catalog listing under RoomAccess (x007c; x00d6 split from `World.Rooms`).

  Guarantees: summaries never contain `room_key`, `wire_cap`, or scene; ACL via `RoomAccess`;
  kick deny-list omits the viewer (#406 / x0105); active state is derived from an unexpired
  host lease; `minor` viewers never see `adult_social` / `nsfw` rows (x0146).

  Non-guarantees: friendship-graph-aware scan windows; auth of the viewer (caller supplies `viewer_sub`).

  Callers should use the `World.Rooms` facade; this module is the implementation unit.
  """

  import World.Rooms.Internal, only: [decode_editor_subs: 1, lease_valid?: 1, storage_error: 2]

  alias World.ContentRating
  alias World.Rooms.CatalogPreview

  @type room_id :: String.t()
  @type owner_sub :: String.t()
  @type storage_error :: :storage_error

  @doc """
  Catalog summaries visible to `viewer_sub` under RoomAccess (x007c).

  Does **not** include `room_key`, Token, `wire_cap`, or scene.
  `role_hint` is `owner` | `joinable` only (invisible / denied rooms are omitted).

  Guarantees: owned rooms (up to owned limit) and public candidates are not
  dropped by a global top-N of all rooms before ACL. Viewers on `denied_subs`
  do not see the room (#406).

  x0146: pass `age_tier: "adult" | "minor"` (from the auth JWT). Rooms rated above
  `all_ages` are dropped **in SQL per bucket** (so adult rooms cannot crowd out a minor's
  `all_ages` window) and again at the ACL filter; the viewer's own adult-rated rooms are
  also hidden from a minor. Omitted / unknown `age_tier` is treated as `"minor"` (fail-closed).

  Non-guarantees: social/lan candidates are still “newest N by visibility class”
  then ACL-filtered — a friend’s rarely-updated room may fall outside the social
  scan window (friendship-graph-aware scan is out of scope).
  """
  @type catalog_summary :: %{
          room_id: room_id(),
          visibility: String.t(),
          content_rating: String.t(),
          owner_sub: owner_sub(),
          role_hint: String.t(),
          state: String.t(),
          active_host_sub: owner_sub() | nil,
          display_name: String.t() | nil,
          description: String.t() | nil,
          thumbnail_uri: String.t() | nil
        }

  # Per-bucket caps: owned + public + social(+lan) candidates, then ACL filter.
  # Avoids "global ORDER BY LIMIT then filter" dropping older visible private/friends rooms.
  @catalog_owned_limit 200
  @catalog_public_limit 200
  @catalog_social_limit 200
  @catalog_result_limit 200

  @spec list_visible_summaries(Plug.Conn.t(), owner_sub(), keyword()) ::
          {:ok, [catalog_summary()]} | {:error, storage_error()}
  def list_visible_summaries(conn, viewer_sub, opts \\ [])

  def list_visible_summaries(conn, viewer_sub, opts)
      when is_binary(viewer_sub) and viewer_sub != "" and is_list(opts) do
    mine_only? = Keyword.get(opts, :mine_only, false) == true
    include_lan? = not mine_only? and WorldWeb.ClientIp.lan_eligible?(conn)
    # x0146: fail-closed — a missing / unknown tier lists `all_ages` only.
    age_tier = Keyword.get(opts, :age_tier)
    ratings = ContentRating.allowed_for(age_tier)

    case list_catalog_rows(viewer_sub, mine_only?, include_lan?, ratings) do
      {:ok, rows} ->
        summaries =
          rows
          |> Enum.filter(fn row -> catalog_visible?(conn, viewer_sub, age_tier, row) end)
          |> Enum.map(fn row -> catalog_summary(viewer_sub, row) end)
          |> Enum.take(@catalog_result_limit)

        {:ok, summaries}

      {:error, :storage_error} = err ->
        err
    end
  end

  def list_visible_summaries(_, _, _), do: {:error, :storage_error}

  # Test hooks: window sizes the SQL buckets / result are capped at.
  @doc false
  def public_limit, do: @catalog_public_limit

  @doc false
  def result_limit, do: @catalog_result_limit

  defp list_catalog_rows(viewer_sub, true, _include_lan?, ratings) do
    rating_ph = rating_placeholders(ratings)

    case World.Repo.query(
           """
           SELECT room_id, owner_sub, visibility, state, active_host_sub, host_lease_expires_at, denied_subs, content_rating, display_name, description, thumbnail_uri
           FROM rooms
           WHERE owner_sub = ?
             AND content_rating IN (#{rating_ph})
           ORDER BY updated_at DESC
           LIMIT ?
           """,
           [viewer_sub | ratings] ++ [@catalog_owned_limit]
         ) do
      {:ok, %{rows: rows}} -> {:ok, Enum.map(rows, &catalog_row/1)}
      {:error, error} -> storage_error(error, :list_catalog_rows)
    end
  rescue
    e in [RuntimeError, ArgumentError] ->
      storage_error(e, :list_catalog_rows)
  end

  defp list_catalog_rows(viewer_sub, false, include_lan?, ratings) do
    rating_ph = rating_placeholders(ratings)

    social_vis =
      if include_lan? do
        ["friends", "friends_plus", "followers", "followers_plus", "lan"]
      else
        ["friends", "friends_plus", "followers", "followers_plus"]
      end

    # Union owned ∪ public ∪ social/lan candidates (dedupe by room_id), newest first.
    # x0080: non-mine catalog is live sessions only (active + unexpired lease).
    # Visibility ACL (incl. social S2S) still applied in catalog_visible?/3.
    placeholders = Enum.map_join(social_vis, ",", fn _ -> "?" end)
    now = DateTime.utc_now() |> DateTime.truncate(:second)

    sql = """
    SELECT room_id, owner_sub, visibility, state, active_host_sub, host_lease_expires_at, denied_subs, content_rating, display_name, description, thumbnail_uri FROM (
      SELECT room_id, owner_sub, visibility, state, active_host_sub, host_lease_expires_at, denied_subs, content_rating, display_name, description, thumbnail_uri, updated_at, 0 AS pri FROM (
        SELECT room_id, owner_sub, visibility, state, active_host_sub, host_lease_expires_at, denied_subs, content_rating, display_name, description, thumbnail_uri, updated_at
        FROM rooms
        WHERE owner_sub = ?
          AND state = 'active'
          AND host_lease_expires_at IS NOT NULL
          AND host_lease_expires_at > ?
          AND content_rating IN (#{rating_ph})
        ORDER BY updated_at DESC
        LIMIT ?
      )
      UNION
      SELECT room_id, owner_sub, visibility, state, active_host_sub, host_lease_expires_at, denied_subs, content_rating, display_name, description, thumbnail_uri, updated_at, 1 AS pri FROM (
        SELECT room_id, owner_sub, visibility, state, active_host_sub, host_lease_expires_at, denied_subs, content_rating, display_name, description, thumbnail_uri, updated_at
        FROM rooms
        WHERE visibility = 'public' AND owner_sub != ?
          AND state = 'active'
          AND host_lease_expires_at IS NOT NULL
          AND host_lease_expires_at > ?
          AND content_rating IN (#{rating_ph})
        ORDER BY updated_at DESC
        LIMIT ?
      )
      UNION
      SELECT room_id, owner_sub, visibility, state, active_host_sub, host_lease_expires_at, denied_subs, content_rating, display_name, description, thumbnail_uri, updated_at, 2 AS pri FROM (
        SELECT room_id, owner_sub, visibility, state, active_host_sub, host_lease_expires_at, denied_subs, content_rating, display_name, description, thumbnail_uri, updated_at
        FROM rooms
        WHERE visibility IN (#{placeholders}) AND owner_sub != ?
          AND state = 'active'
          AND host_lease_expires_at IS NOT NULL
          AND host_lease_expires_at > ?
          AND content_rating IN (#{rating_ph})
        ORDER BY updated_at DESC
        LIMIT ?
      )
    )
    ORDER BY pri ASC, updated_at DESC
    """

    params =
      List.flatten([
        viewer_sub,
        now,
        ratings,
        @catalog_owned_limit,
        viewer_sub,
        now,
        ratings,
        @catalog_public_limit,
        social_vis,
        viewer_sub,
        now,
        ratings,
        @catalog_social_limit
      ])

    case World.Repo.query(sql, params) do
      {:ok, %{rows: rows}} -> {:ok, Enum.map(rows, &catalog_row/1)}
      {:error, error} -> storage_error(error, :list_catalog_rows)
    end
  rescue
    e in [RuntimeError, ArgumentError] ->
      storage_error(e, :list_catalog_rows)
  end

  defp catalog_row([
         room_id,
         owner_sub,
         visibility,
         state,
         active_host_sub,
         host_lease_expires_at,
         denied_subs,
         content_rating,
         display_name,
         description,
         thumbnail_uri
       ])
       when is_binary(room_id) and is_binary(owner_sub) and is_binary(visibility) and
              is_binary(state) and is_binary(content_rating) do
    %{
      room_id: room_id,
      owner_sub: owner_sub,
      visibility: visibility,
      state: state,
      active_host_sub: active_host_sub,
      host_lease_expires_at: host_lease_expires_at,
      denied_subs: denied_subs,
      content_rating: content_rating,
      display_name: display_name,
      description: description,
      thumbnail_uri: thumbnail_uri
    }
  end

  defp rating_placeholders(ratings), do: Enum.map_join(ratings, ",", fn _ -> "?" end)

  defp catalog_visible?(conn, viewer_sub, age_tier, %{
         owner_sub: owner_sub,
         visibility: visibility,
         denied_subs: denied_subs,
         content_rating: content_rating
       }) do
    # #406 / x0105: omit kick-denied viewers (same rule as Rooms.denied?/2 — owner never denied).
    # x0146: Hard AccessGate again after SQL (defense in depth; owner is not exempt).
    cond do
      ContentRating.authorize(content_rating, age_tier) != :ok ->
        false

      owner_sub != viewer_sub and viewer_sub in decode_editor_subs(denied_subs) ->
        false

      true ->
        visibility_ok?(conn, owner_sub, viewer_sub, visibility)
    end
  end

  defp visibility_ok?(conn, owner_sub, viewer_sub, visibility) do
    case World.RoomAccess.authorize(conn, owner_sub, viewer_sub, visibility) do
      :ok -> true
      # Fail closed for catalog: social outage / forbidden / lan → omit row.
      _ -> false
    end
  end

  defp catalog_summary(viewer_sub, row) do
    role_hint = if row.owner_sub == viewer_sub, do: "owner", else: "joinable"

    %{
      room_id: row.room_id,
      visibility: row.visibility,
      content_rating: row.content_rating,
      owner_sub: row.owner_sub,
      role_hint: role_hint,
      state: effective_catalog_state(row),
      active_host_sub: effective_catalog_active_host(row),
      display_name:
        CatalogPreview.sanitize_for_catalog(
          row.display_name,
          CatalogPreview.max_display_name_chars()
        ),
      description:
        CatalogPreview.sanitize_for_catalog(
          row.description,
          CatalogPreview.max_description_chars()
        ),
      thumbnail_uri: CatalogPreview.sanitize_thumbnail_uri_for_catalog(row.thumbnail_uri)
    }
  end

  defp effective_catalog_state(%{state: "active"} = row) do
    if lease_valid?(row.host_lease_expires_at), do: "active", else: "dormant"
  end

  defp effective_catalog_state(%{state: state}) when is_binary(state), do: state
  defp effective_catalog_state(_), do: "dormant"

  defp effective_catalog_active_host(%{state: "active"} = row) do
    if lease_valid?(row.host_lease_expires_at), do: row.active_host_sub, else: nil
  end

  defp effective_catalog_active_host(_), do: nil
end
