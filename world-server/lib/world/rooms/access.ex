defmodule World.Rooms.Access do
  @moduledoc """
  Room ownership, scene-writer / eligible-host / deny-list accessors, and visibility management.

  Guarantees:
  - Existence and authorization checks distinguish `:not_found`, `:forbidden_*`,
    `:invalid_room_id`, and `:storage_error` (never collapsing storage errors to booleans).
  - Visibility narrowing triggers `World.Rooms.RoomKey.narrow_visibility_with_rotate/2`
    so closed visibility immediately rotates the Room key.

  Non-guarantees: Room creation (`World.Rooms.Create`), kick/deny-list mutation
  (`World.Rooms.RoomKey`), host lease transitions (`World.Rooms.Lease`), or scene mutation.

  Internal implementation unit for `World.Rooms`; external callers should use `World.Rooms`.
  """

  import World.Rooms.Internal,
    only: [
      decode_editor_subs: 1,
      encode_editor_subs: 1,
      encode_eligible_subs: 1,
      get_room: 1,
      map_read_error: 2,
      owner_matches: 2,
      set_visibility_only: 2,
      storage_error: 2,
      validate_room_id: 1
    ]

  alias World.Rooms.Room
  alias World.Rooms.RoomKey
  alias World.Verifier
  alias World.Visibility

  @type room_id :: String.t()
  @type owner_sub :: String.t()
  @type storage_error :: :storage_error

  @doc """
  Validate `room_id` and confirm the room was created (owner already assigned).
  Does not create rooms.
  """
  @spec require_existing(room_id()) ::
          :ok | {:error, :invalid_room_id | :not_found | storage_error()}
  def require_existing(room_id) when is_binary(room_id) do
    with :ok <- validate_room_id(room_id) do
      case Room.get_by_room_id(room_id) do
        {:ok, %Room{}} -> :ok
        {:ok, nil} -> {:error, :not_found}
        {:error, error} -> map_read_error(error, :require_existing)
      end
    end
  end

  def require_existing(_), do: {:error, :invalid_room_id}

  @doc "Return the owner sub for an existing room."
  @spec owner(room_id()) ::
          {:ok, owner_sub()} | {:error, :invalid_room_id | :not_found | storage_error()}
  def owner(room_id) when is_binary(room_id) do
    with :ok <- validate_room_id(room_id) do
      case Room.get_by_room_id(room_id) do
        {:ok, %Room{owner_sub: sub}} -> {:ok, sub}
        {:ok, nil} -> {:error, :not_found}
        {:error, error} -> map_read_error(error, :owner)
      end
    end
  end

  def owner(_), do: {:error, :invalid_room_id}

  @doc "Confirm `sub` owns the room. Distinguishes not-found / storage from mismatch."
  @spec ensure_owner(room_id(), owner_sub()) ::
          :ok | {:error, :not_found | :forbidden_host | :invalid_room_id | storage_error()}
  def ensure_owner(room_id, sub) when is_binary(room_id) and is_binary(sub) do
    with :ok <- validate_room_id(room_id) do
      case Room.get_by_room_id(room_id) do
        {:ok, %Room{owner_sub: ^sub}} ->
          :ok

        {:ok, %Room{}} ->
          {:error, :forbidden_host}

        {:ok, nil} ->
          {:error, :not_found}

        {:error, error} ->
          map_read_error(error, :ensure_owner)
      end
    end
  end

  def ensure_owner(_, _), do: {:error, :invalid_room_id}

  @doc """
  x009d: `sub` may mutate canonical scene (append/delete) when they are `owner_sub`
  or listed in `editor_subs` (Builder). Distinct from `ensure_active_host/2` (compute).
  """
  @spec ensure_scene_writer(room_id(), owner_sub()) ::
          :ok
          | {:error, :not_found | :forbidden_scene_writer | :invalid_room_id | storage_error()}
  def ensure_scene_writer(room_id, sub)
      when is_binary(room_id) and is_binary(sub) and sub != "" do
    with :ok <- validate_room_id(room_id) do
      case Room.get_by_room_id(room_id) do
        {:ok, %Room{owner_sub: ^sub}} ->
          :ok

        {:ok, %Room{} = room} ->
          authorize_editor_sub(room, sub)

        {:ok, nil} ->
          {:error, :not_found}

        {:error, error} ->
          map_read_error(error, :ensure_scene_writer)
      end
    end
  end

  def ensure_scene_writer(_, _), do: {:error, :invalid_room_id}

  defp authorize_editor_sub(%Room{} = room, sub) do
    if sub in editor_subs(room) do
      :ok
    else
      {:error, :forbidden_scene_writer}
    end
  end

  @doc """
  Decoded `editor_subs` list from the JSON text column (x009d / x00b5).

  Guarantees: same decode as `ensure_scene_writer/2`. Never returns the raw JSON string.
  """
  @spec editor_subs(Room.t() | term()) :: [owner_sub()]
  def editor_subs(%Room{editor_subs: raw}), do: decode_editor_subs(raw)
  def editor_subs(_), do: []

  @doc """
  x009d Phase 2: owner replaces `editor_subs` (Builder list). Empty list = owner-only writers.
  """
  @spec set_editor_subs(room_id(), owner_sub(), [owner_sub()]) ::
          :ok
          | {:error,
             :not_found
             | :forbidden_host
             | :invalid_room_id
             | :invalid_editors
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  def set_editor_subs(room_id, owner_sub, editors)
      when is_binary(room_id) and is_binary(owner_sub) and is_list(editors) do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- owner_matches(room, owner_sub),
         {:ok, json} <- encode_editor_subs(editors),
         :ok <-
           Verifier.check_ripple(room_id, :ownership, %{
             operation: :set_editor_subs,
             actor_sub: owner_sub,
             owner_sub: room.owner_sub,
             owner_only: true,
             from_editor_subs: decode_editor_subs(room.editor_subs),
             to_editor_subs: Enum.uniq(editors)
           }) do
      sql = """
      UPDATE rooms
      SET editor_subs = ?, updated_at = CURRENT_TIMESTAMP
      WHERE room_id = ? AND owner_sub = ?
      """

      case World.Repo.query(sql, [json, room_id, owner_sub]) do
        {:ok, %{num_rows: 1}} -> :ok
        {:ok, %{num_rows: 0}} -> {:error, :not_found}
        {:error, error} -> storage_error(error, :set_editor_subs)
      end
    end
  end

  def set_editor_subs(_, _, _), do: {:error, :invalid_editors}

  @doc """
  x009e: owner replaces `eligible_host_subs` (takeover allow-list). Empty = owner-only.
  """
  @spec set_eligible_host_subs(room_id(), owner_sub(), [owner_sub()]) ::
          {:ok, [owner_sub()]}
          | {:error,
             :not_found
             | :forbidden_host
             | :invalid_room_id
             | :invalid_eligible
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  def set_eligible_host_subs(room_id, owner_sub, subs)
      when is_binary(room_id) and is_binary(owner_sub) and is_list(subs) do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- owner_matches(room, owner_sub),
         {:ok, json} <- encode_eligible_subs(subs),
         :ok <-
           Verifier.check_ripple(room_id, :ownership, %{
             operation: :set_eligible_hosts,
             actor_sub: owner_sub,
             owner_sub: room.owner_sub,
             owner_only: true,
             from_eligible_host_subs: decode_editor_subs(room.eligible_host_subs),
             to_eligible_host_subs: Enum.uniq(subs)
           }) do
      sql = """
      UPDATE rooms
      SET eligible_host_subs = ?, updated_at = CURRENT_TIMESTAMP
      WHERE room_id = ? AND owner_sub = ?
      """

      case World.Repo.query(sql, [json, room_id, owner_sub]) do
        {:ok, %{num_rows: 1}} -> read_eligible_host_subs(room_id)
        {:ok, %{num_rows: 0}} -> {:error, :not_found}
        {:error, error} -> storage_error(error, :set_eligible_host_subs)
      end
    end
  end

  def set_eligible_host_subs(_, _, _), do: {:error, :invalid_eligible}

  defp read_eligible_host_subs(room_id) do
    case get_room(room_id) do
      {:ok, room} -> {:ok, decode_editor_subs(room.eligible_host_subs)}
      {:error, _} = err -> err
    end
  end

  @doc """
  Decoded `denied_subs` list from the JSON text column (x0105).
  """
  @spec denied_subs(Room.t() | term()) :: [owner_sub()]
  def denied_subs(%Room{denied_subs: raw}), do: decode_editor_subs(raw)
  def denied_subs(_), do: []

  @doc "Return visibility for an existing room (x0034)."
  @spec visibility(room_id()) ::
          {:ok, String.t()} | {:error, :invalid_room_id | :not_found | storage_error()}
  def visibility(room_id) when is_binary(room_id) do
    with :ok <- validate_room_id(room_id) do
      case Room.get_by_room_id(room_id) do
        {:ok, %Room{visibility: vis}} when is_binary(vis) -> {:ok, vis}
        {:ok, nil} -> {:error, :not_found}
        {:error, error} -> map_read_error(error, :visibility)
      end
    end
  end

  def visibility(_), do: {:error, :invalid_room_id}

  @doc """
  Owner updates visibility (x0034).

  x007e: when the new level is **narrower** (more closed) than the previous, rotates
  `room_key` / `room_key_epoch` in the same update and parks the previous key in
  `RoomKeyGrace`.
  """
  @spec set_visibility(room_id(), owner_sub(), String.t()) ::
          {:ok, String.t()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :invalid_visibility
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  def set_visibility(room_id, sub, visibility)
      when is_binary(room_id) and is_binary(sub) and is_binary(visibility) do
    with {:ok, vis} <- Visibility.parse(visibility),
         {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- owner_matches(room, sub),
         :ok <-
           Verifier.check_ripple(room_id, :ownership, %{
             operation: :set_visibility,
             actor_sub: sub,
             owner_sub: room.owner_sub,
             owner_only: true,
             from_visibility: room.visibility,
             to_visibility: vis
           }) do
      apply_visibility_change(room, vis)
    end
  end

  def set_visibility(_, _, _), do: {:error, :invalid_room_id}

  defp apply_visibility_change(%Room{} = room, vis) do
    if Visibility.narrower?(vis, room.visibility) do
      RoomKey.narrow_visibility_with_rotate(room, vis)
    else
      set_visibility_only(room, vis)
    end
  end

  @doc """
  s-1115: owner updates `allow_federated_exhibit` opt-in consent flag (boolean).

  Setting `true` on a non-`public` or non-`all_ages` room is stored as owner intent,
  but `World.Federation.ExhibitExport` still fail-closed excludes any room that is not
  both `visibility == "public"` and `content_rating == "all_ages"`.
  """
  @spec set_allow_federated_exhibit(room_id(), owner_sub(), boolean()) ::
          {:ok, boolean()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :invalid_federated_exhibit
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  def set_allow_federated_exhibit(room_id, owner_sub, allow)
      when is_binary(room_id) and is_binary(owner_sub) and is_boolean(allow) do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- owner_matches(room, owner_sub),
         :ok <-
           Verifier.check_ripple(room_id, :ownership, %{
             operation: :set_allow_federated_exhibit,
             actor_sub: owner_sub,
             owner_sub: room.owner_sub,
             owner_only: true,
             from_allow_federated_exhibit: room.allow_federated_exhibit,
             to_allow_federated_exhibit: allow
           }) do
      flag = if allow, do: 1, else: 0

      sql = """
      UPDATE rooms
      SET allow_federated_exhibit = ?, updated_at = CURRENT_TIMESTAMP
      WHERE room_id = ? AND owner_sub = ?
      """

      case World.Repo.query(sql, [flag, room_id, owner_sub]) do
        {:ok, %{num_rows: 1}} -> {:ok, allow}
        {:ok, %{num_rows: 0}} -> {:error, :not_found}
        {:error, error} -> storage_error(error, :set_allow_federated_exhibit)
      end
    end
  end

  def set_allow_federated_exhibit(_, _, _), do: {:error, :invalid_federated_exhibit}
end
