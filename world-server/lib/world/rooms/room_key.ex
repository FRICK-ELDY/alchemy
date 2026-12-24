defmodule World.Rooms.RoomKey do
  @moduledoc """
  Room key rotation (x007e / x00a0 / **x00d7** / **x0105** / **x010e**; x00d6 split from `World.Rooms`).

  Guarantees: rotate / visibility-narrow / periodic due rotate bump `room_key_epoch` via epoch CAS
  (lost races retry) and park the previous key in `RoomKeyGrace`. Relation revoke rotates
  `needs_social?` rooms owned by `affected_owner_subs` (2hop upper bound from auth) with
  optional `event_id` idempotency via `World.RelationEvents`.
  **x0105**: `kick_sub/3` adds target to `denied_subs` + rotates in **one** epoch CAS
  (already-denied / concurrent same-target merge is idempotent — no second rotate);
  clears `handover_candidate` when DB candidate is in the deny set (bind deny list, not a
  stale in-memory cand). `set_denied_subs/3` is absolute replace (adds → same CAS rotate;
  shrink-only → **epoch-CAS** column update).
  **x010e**: same deny+rotate CAS (and idempotent already-denied paths) revoke
  `active_host_sub` when it is in the written deny list — dormant + lease/claim clear +
  overlay clear (stride headroom fail-closed → `:invalid_revision`).

  **x0147**: `promote_content_rating/3` raises `content_rating` (promote-only) and rotates in
  one epoch CAS; demote is refused, same rating is idempotent.

  `promote_content_rating/3` does **not** decide age-tier access (HTTP layer), clear the active
  host lease, or close the host-side prev-grace window for the old key.

  Non-guarantees: owner/auth policy beyond `owner_matches/2` on `rotate_room_key/2`; visibility
  parsing (`World.Rooms.set_visibility/3` orchestrates and calls `narrow_visibility_with_rotate/2`);
  already-issued Room Token JWT immediate revoke (host mutating paths re-check `denied?/2`).

  Submodules:
  - `World.Rooms.RoomKey.DenyList` — kick and deny-list management coupled with atomic epoch-CAS rotation
  - `World.Rooms.RoomKey.PolicyRotate` — social relation revoke, visibility narrowing, and content-rating promotion rotations

  Callers should use the `World.Rooms` facade; this module handles core/periodic key rotation and
  delegates deny-list and policy-driven rotations to its submodules.
  """

  require Logger

  import World.Rooms.Internal,
    only: [
      get_room: 1,
      owner_matches: 2,
      storage_error: 2
    ]

  alias World.Rooms.Room
  alias World.Rooms.RoomKeyGrace
  alias World.Verifier

  @type room_id :: String.t()
  @type owner_sub :: String.t()
  @type storage_error :: :storage_error

  # Same budget as host_generation CAS (x003a) — concurrent rotate / narrow must not
  # overwrite an intermediate epoch without parking its key in grace.
  @rotate_cas_attempts 8

  @doc """
  Owner-driven Room key revoke (x007e / x00a0). Same effect as visibility narrow without
  changing visibility. HTTP: `POST …/room_key/rotate`.
  """
  @spec rotate_room_key(room_id(), owner_sub()) ::
          {:ok, non_neg_integer() | :noop}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  def rotate_room_key(room_id, sub) when is_binary(room_id) and is_binary(sub) do
    with {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- owner_matches(room, sub),
         :ok <-
           Verifier.check_ripple(room_id, :ownership, %{
             operation: :rotate_room_key,
             actor_sub: sub,
             owner_sub: room.owner_sub,
             owner_only: true,
             room_key_epoch: room.room_key_epoch
           }) do
      do_rotate_room_key(room)
    end
  end

  def rotate_room_key(_, _), do: {:error, :invalid_room_id}

  @doc "True when `sub` is in `room.denied_subs` (owner is never denied). See `World.Rooms.RoomKey.DenyList.denied?/2`."
  @spec denied?(Room.t(), owner_sub()) :: boolean()
  defdelegate denied?(room, sub), to: World.Rooms.RoomKey.DenyList

  @doc "x0105 / x010e: add `target_sub` to `denied_subs` and rotate Room key in one CAS. See `World.Rooms.RoomKey.DenyList.kick_sub/3`."
  @spec kick_sub(room_id(), owner_sub(), owner_sub()) ::
          {:ok, non_neg_integer(), [owner_sub()]}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :invalid_target
             | :invalid_denied
             | :invalid_revision
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  defdelegate kick_sub(room_id, owner_sub, target_sub), to: World.Rooms.RoomKey.DenyList

  @doc "x0105 / x010e: replace `denied_subs` (adds rotate in one CAS; shrink-only keeps epoch). See `World.Rooms.RoomKey.DenyList.set_denied_subs/3`."
  @spec set_denied_subs(room_id(), owner_sub(), [owner_sub()]) ::
          {:ok, [owner_sub()]}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :invalid_denied
             | :invalid_revision
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  defdelegate set_denied_subs(room_id, owner_sub, subs), to: World.Rooms.RoomKey.DenyList

  @doc "x00a0 / x00d7: rotate social rooms after auth relation revoke. See `World.Rooms.RoomKey.PolicyRotate.rotate_for_relation_change/2`."
  @spec rotate_for_relation_change(owner_sub(), owner_sub()) ::
          {:ok,
           [%{room_id: room_id(), room_key_epoch: non_neg_integer() | :noop}] | :already_applied}
          | {:error, storage_error()}
  defdelegate rotate_for_relation_change(sub_a, sub_b), to: World.Rooms.RoomKey.PolicyRotate

  @doc "x00a0 / x00d7: rotate social rooms after auth relation revoke with options. See `World.Rooms.RoomKey.PolicyRotate.rotate_for_relation_change/3`."
  @spec rotate_for_relation_change(owner_sub(), owner_sub(), keyword()) ::
          {:ok,
           [%{room_id: room_id(), room_key_epoch: non_neg_integer() | :noop}] | :already_applied}
          | {:error, storage_error()}
  defdelegate rotate_for_relation_change(sub_a, sub_b, opts), to: World.Rooms.RoomKey.PolicyRotate

  @doc "x00a0: narrow visibility and rotate Room key in one CAS. See `World.Rooms.RoomKey.PolicyRotate.narrow_visibility_with_rotate/2`."
  @spec narrow_visibility_with_rotate(Room.t(), String.t()) ::
          {:ok, String.t()} | {:error, storage_error() | :not_found | :invalid_room_id}
  defdelegate narrow_visibility_with_rotate(room, vis), to: World.Rooms.RoomKey.PolicyRotate

  @doc "x0147: promote `content_rating` and rotate Room key in one CAS. See `World.Rooms.RoomKey.PolicyRotate.promote_content_rating/3`."
  @spec promote_content_rating(room_id(), owner_sub(), term()) ::
          {:ok, String.t(), non_neg_integer()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :invalid_content_rating
             | :rating_demote_forbidden
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  defdelegate promote_content_rating(room_id, sub, rating), to: World.Rooms.RoomKey.PolicyRotate

  # Owner / narrow: always retry on CAS miss. Periodic due: pass `due_cutoff:` so a
  # concurrent rotate that already refreshed `room_key_rotated_at` past the cutoff
  # does not bump another epoch (extra KeyStale).
  @doc false
  def do_rotate_room_key(%Room{} = room, opts \\ []) do
    due_cutoff = Keyword.get(opts, :due_cutoff)
    do_rotate_room_key_cas(room, @rotate_cas_attempts, due_cutoff)
  end

  defp do_rotate_room_key_cas(_room, 0, _due_cutoff) do
    Logger.error("World.Rooms.rotate_room_key CAS exhausted")
    {:error, :storage_error}
  end

  defp do_rotate_room_key_cas(%Room{} = room, attempts_left, due_cutoff) do
    case try_rotate_once(room) do
      {:ok, _} = ok -> ok
      :conflict -> retry_rotate_after_conflict(room.room_id, attempts_left - 1, due_cutoff)
      {:error, error} -> storage_error(error, :rotate_room_key)
    end
  end

  defp try_rotate_once(%Room{} = room) do
    expected_epoch = room.room_key_epoch
    new_key = generate_room_key_hex()
    new_epoch = expected_epoch + 1
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    prev_key = room.room_key
    prev_epoch = room.room_key_epoch

    sql = """
    UPDATE rooms
    SET room_key = ?, room_key_epoch = ?, room_key_rotated_at = ?,
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND room_key_epoch = ?
    """

    case World.Repo.query(sql, [new_key, new_epoch, now, room.room_id, expected_epoch]) do
      {:ok, %{num_rows: 1}} ->
        RoomKeyGrace.put(room.room_id, prev_key, prev_epoch)
        {:ok, new_epoch}

      {:ok, %{num_rows: 0}} ->
        :conflict

      {:error, error} ->
        {:error, error}
    end
  end

  defp retry_rotate_after_conflict(room_id, attempts_left, due_cutoff) do
    case get_room(room_id) do
      {:ok, %Room{} = fresh} -> maybe_retry_rotate_cas(fresh, attempts_left, due_cutoff)
      other -> other
    end
  end

  defp maybe_retry_rotate_cas(%Room{} = fresh, attempts_left, due_cutoff) do
    if room_key_still_due_for_cas?(fresh, due_cutoff) do
      do_rotate_room_key_cas(fresh, attempts_left, due_cutoff)
    else
      # Concurrent rotate already satisfied the periodic window.
      {:ok, :noop}
    end
  end

  # `due_cutoff == nil` → owner / narrow revoke: always retry.
  defp room_key_still_due_for_cas?(_room, nil), do: true

  defp room_key_still_due_for_cas?(%Room{room_key_rotated_at: %DateTime{} = at}, cutoff) do
    DateTime.compare(at, cutoff) != :gt
  end

  defp room_key_still_due_for_cas?(%Room{room_key_rotated_at: nil}, _cutoff), do: false

  @doc """
  Rotate every room whose `room_key_rotated_at` is older than `hours` (x007e periodic).

  Returns `{rotated_count, errors}`. Hours `<= 0` skips (disabled).

  Null `room_key_rotated_at` is stamped to now **without** rotating (deploy baseline —
  do not treat `inserted_at` as due, which would KeyStale every pre-migration room at once).
  """
  @spec rotate_due_room_keys(pos_integer() | non_neg_integer()) ::
          {non_neg_integer(), non_neg_integer()}
  def rotate_due_room_keys(hours) when is_integer(hours) and hours <= 0, do: {0, 0}

  def rotate_due_room_keys(hours) when is_integer(hours) and hours > 0 do
    cutoff = DateTime.add(DateTime.utc_now(), -hours * 3600, :second)
    _ = stamp_null_room_key_rotated_at()

    case due_rooms_for_key_rotate(cutoff) do
      {:ok, rooms} ->
        Enum.reduce(rooms, {0, 0}, &accumulate_due_rotate(&1, &2, cutoff))

      {:error, _} ->
        {0, 1}
    end
  end

  defp stamp_null_room_key_rotated_at do
    now = DateTime.utc_now() |> DateTime.truncate(:second)

    case World.Repo.query(
           """
           UPDATE rooms
           SET room_key_rotated_at = ?, updated_at = CURRENT_TIMESTAMP
           WHERE room_key_rotated_at IS NULL
           """,
           [now]
         ) do
      {:ok, _} ->
        :ok

      {:error, error} ->
        _ = storage_error(error, :stamp_room_key_rotated_at)
        :error
    end
  end

  defp due_rooms_for_key_rotate(cutoff) do
    sql = """
    SELECT room_id FROM rooms
    WHERE room_key_rotated_at IS NOT NULL
      AND room_key_rotated_at <= ?
    """

    case World.Repo.query(sql, [cutoff]) do
      {:ok, %{rows: rows}} ->
        {:ok, load_rooms_by_id_rows(rows)}

      {:error, error} ->
        storage_error(error, :rotate_due_room_keys)
    end
  end

  defp load_rooms_by_id_rows(rows) do
    Enum.flat_map(rows, &load_room_row/1)
  end

  defp load_room_row([room_id]) do
    case get_room(room_id) do
      {:ok, %Room{} = room} -> [room]
      _ -> []
    end
  end

  defp accumulate_due_rotate(room, {ok_n, err_n}, cutoff) do
    case do_rotate_room_key(room, due_cutoff: cutoff) do
      {:ok, :noop} -> {ok_n, err_n}
      {:ok, _epoch} -> {ok_n + 1, err_n}
      {:error, _} -> {ok_n, err_n + 1}
    end
  end

  # x0069: 32 random bytes → 64 hex chars (Token JSON uses URL-safe base64 of raw bytes).
  def generate_room_key_hex do
    Base.encode16(:crypto.strong_rand_bytes(32), case: :lower)
  end

  @doc """
  Encode stored hex `room_key` to URL-safe base64 (no padding) for Token JSON.
  """
  def room_key_for_token(hex) when is_binary(hex) do
    case Base.decode16(hex, case: :lower) do
      {:ok, <<_::binary-size(32)>> = raw} ->
        {:ok, Base.url_encode64(raw, padding: false)}

      {:ok, _} ->
        {:error, :invalid_room_key}

      :error ->
        {:error, :invalid_room_key}
    end
  end
end
