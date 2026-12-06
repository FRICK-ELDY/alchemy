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

  Callers should use the `World.Rooms` facade; this module is the implementation unit.
  """

  require Logger

  import Ecto.Query, only: [from: 2]

  import World.Rooms.Internal,
    only: [
      cleared_overlay_sql: 0,
      decode_editor_subs: 1,
      encode_denied_subs: 1,
      get_room: 1,
      overlay_clear_headroom_sql: 0,
      overlay_lacks_clear_headroom?: 1,
      owner_matches: 2,
      set_visibility_only: 2,
      storage_error: 2
    ]

  alias World.ContentRating
  alias World.RelationEvents
  alias World.Rooms.Room
  alias World.Rooms.RoomKeyGrace
  alias World.Visibility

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
          | {:error, :invalid_room_id | :not_found | :forbidden_host | storage_error()}
  def rotate_room_key(room_id, sub) when is_binary(room_id) and is_binary(sub) do
    with {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- owner_matches(room, sub) do
      do_rotate_room_key(room)
    end
  end

  def rotate_room_key(_, _), do: {:error, :invalid_room_id}

  @doc """
  x0105: whether `sub` is on the room deny-list. Owner is never denied (even if listed).
  """
  @spec denied?(Room.t(), owner_sub()) :: boolean()
  def denied?(%Room{owner_sub: owner} = room, sub)
      when is_binary(sub) and sub != "" and is_binary(owner) do
    owner != sub and sub in decode_editor_subs(room.denied_subs)
  end

  def denied?(_, _), do: false

  @doc """
  x0105 / **x010e**: owner kick — append `target_sub` to `denied_subs` and rotate key in
  **one** epoch CAS. When `target_sub` is the current `active_host_sub` (live or claimed),
  the same CAS clears host lease/claim, goes dormant, and clears session overlay.

  Already-denied targets are **idempotent**: returns current epoch + list without rotating,
  but still clears a leftover active-host claim / handover candidate for the target.
  """
  @spec kick_sub(room_id(), owner_sub(), owner_sub()) ::
          {:ok, non_neg_integer(), [owner_sub()]}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :invalid_target
             | :invalid_denied
             | :invalid_revision
             | storage_error()}
  def kick_sub(room_id, owner_sub, target_sub)
      when is_binary(room_id) and is_binary(owner_sub) and is_binary(target_sub) do
    with {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- owner_matches(room, owner_sub),
         :ok <- validate_kick_target(room.owner_sub, target_sub) do
      finish_kick(room, target_sub)
    end
  end

  def kick_sub(_, _, _), do: {:error, :invalid_room_id}

  defp finish_kick(%Room{} = room, target_sub) do
    current = decode_editor_subs(room.denied_subs)

    if target_sub in current do
      idempotent_kick_result(room, current, target_sub)
    else
      cas_deny_with_rotate(room, [target_sub], :merge, @rotate_cas_attempts)
    end
  end

  defp idempotent_kick_result(%Room{} = room, current, target_sub) do
    with :ok <- clear_handover_candidate_if(room, target_sub),
         :ok <- clear_active_host_if_target(room.room_id, target_sub) do
      {:ok, room.room_key_epoch, current}
    end
  end

  defp validate_kick_target(owner_sub, target_sub) do
    cond do
      target_sub == "" -> {:error, :invalid_target}
      target_sub == owner_sub -> {:error, :invalid_target}
      true -> :ok
    end
  end

  @doc """
  x0105: owner **replaces** `denied_subs`. New additions rotate in the same CAS; shrink-only
  updates the column without bumping epoch (still epoch-CAS so concurrent kick cannot be
  silently overwritten). Owner is stripped from the list.
  """
  @spec set_denied_subs(room_id(), owner_sub(), [owner_sub()]) ::
          {:ok, [owner_sub()]}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :invalid_denied
             | :invalid_revision
             | storage_error()}
  def set_denied_subs(room_id, owner_sub, subs)
      when is_binary(room_id) and is_binary(owner_sub) and is_list(subs) do
    with {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- owner_matches(room, owner_sub),
         cleaned <- Enum.reject(Enum.uniq(subs), &(&1 == room.owner_sub or &1 == "")),
         {:ok, _json} <- encode_denied_subs(cleaned) do
      apply_set_denied(room, cleaned, @rotate_cas_attempts)
    end
  end

  def set_denied_subs(_, _, _), do: {:error, :invalid_denied}

  defp apply_set_denied(_room, _cleaned, 0) do
    Logger.error("World.Rooms.set_denied_subs CAS exhausted")
    {:error, :storage_error}
  end

  defp apply_set_denied(%Room{} = room, cleaned, attempts_left) do
    prev = MapSet.new(decode_editor_subs(room.denied_subs))
    next = MapSet.new(cleaned)

    if MapSet.subset?(next, prev) do
      shrink_denied_with_retry(room, cleaned, attempts_left)
    else
      rotate_replace_denied(room, cleaned, attempts_left)
    end
  end

  defp shrink_denied_with_retry(%Room{} = room, cleaned, attempts_left) do
    case try_replace_denied_once(room, cleaned) do
      {:ok, _} = ok -> ok
      :conflict -> retry_set_denied_after_conflict(room.room_id, cleaned, attempts_left - 1)
      {:error, :invalid_denied} = err -> err
      {:error, error} -> storage_error(error, :set_denied_subs)
    end
  end

  defp rotate_replace_denied(%Room{} = room, cleaned, attempts_left) do
    case cas_deny_with_rotate(room, cleaned, :replace, attempts_left) do
      {:ok, _epoch, denied} -> {:ok, denied}
      {:error, _} = err -> err
    end
  end

  defp retry_set_denied_after_conflict(room_id, cleaned, attempts_left) do
    case get_room(room_id) do
      {:ok, %Room{} = fresh} -> apply_set_denied(fresh, cleaned, attempts_left)
      other -> other
    end
  end

  # Shrink-only path: epoch CAS so a concurrent kick (epoch bump) forces re-read.
  defp try_replace_denied_once(%Room{} = room, cleaned) do
    with {:ok, json} <- encode_denied_subs(cleaned) do
      expected_epoch = room.room_key_epoch

      sql = """
      UPDATE rooms
      SET denied_subs = ?, updated_at = CURRENT_TIMESTAMP
      WHERE room_id = ?
        AND room_key_epoch = ?
      """

      case World.Repo.query(sql, [json, room.room_id, expected_epoch]) do
        {:ok, %{num_rows: 1}} -> {:ok, cleaned}
        {:ok, %{num_rows: 0}} -> :conflict
        {:error, error} -> {:error, error}
      end
    end
  end

  # `:merge` — kick: write `fresh.denied ∪ adds`; conflict retries with same adds.
  # `:replace` — set_denied: write absolute `denied`; conflict retries with same absolute list.
  defp cas_deny_with_rotate(_room, _adds_or_absolute, _mode, 0) do
    Logger.error("World.Rooms.kick_sub / set_denied_subs CAS exhausted")
    {:error, :storage_error}
  end

  defp cas_deny_with_rotate(%Room{} = room, adds_or_absolute, :merge, attempts_left) do
    if merge_already_applied?(room, adds_or_absolute) do
      finish_merge_already_applied(room, adds_or_absolute)
    else
      rotate_deny_list(room, adds_or_absolute, :merge, attempts_left)
    end
  end

  defp cas_deny_with_rotate(%Room{} = room, absolute, :replace, attempts_left) do
    rotate_deny_list(room, absolute, :replace, attempts_left)
  end

  defp finish_merge_already_applied(%Room{} = room, adds) do
    denied = decode_editor_subs(room.denied_subs)

    with :ok <- clear_handover_candidates_in(room, adds),
         :ok <- clear_active_hosts_in(room.room_id, adds) do
      {:ok, room.room_key_epoch, denied}
    end
  end

  defp rotate_deny_list(%Room{} = room, adds_or_absolute, mode, attempts_left) do
    write_list = deny_write_list(room, adds_or_absolute, mode)

    case try_deny_rotate_once(room, write_list) do
      {:ok, epoch} ->
        {:ok, epoch, write_list}

      :conflict ->
        retry_deny_rotate_after_conflict(room.room_id, adds_or_absolute, mode, attempts_left - 1)

      {:error, :invalid_denied} = err ->
        err

      {:error, :invalid_revision} = err ->
        err

      {:error, error} ->
        storage_error(error, :kick_sub)
    end
  end

  defp retry_deny_rotate_after_conflict(room_id, adds_or_absolute, mode, attempts_left) do
    case get_room(room_id) do
      {:ok, %Room{} = fresh} -> cas_deny_with_rotate(fresh, adds_or_absolute, mode, attempts_left)
      other -> other
    end
  end

  defp merge_already_applied?(%Room{} = room, adds) when is_list(adds) do
    current = MapSet.new(decode_editor_subs(room.denied_subs))
    Enum.all?(adds, &MapSet.member?(current, &1))
  end

  defp deny_write_list(%Room{} = room, adds, :merge) do
    Enum.uniq(decode_editor_subs(room.denied_subs) ++ adds)
  end

  defp deny_write_list(_room, absolute, :replace), do: absolute

  defp try_deny_rotate_once(%Room{} = room, denied) do
    with {:ok, json} <- encode_denied_subs(denied) do
      exec_deny_rotate_sql(room, json)
    end
  end

  defp exec_deny_rotate_sql(%Room{} = room, json) do
    expected_epoch = room.room_key_epoch
    new_key = generate_room_key_hex()
    new_epoch = expected_epoch + 1
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    prev_key = room.room_key
    prev_epoch = room.room_key_epoch

    # Clear pending handover when DB candidate ∈ deny list (json_each; not in-memory snap).
    # expires_at is assigned **before** sub so left-to-right engines still see the original
    # candidate when deciding whether to null expires.
    # x010e: when active_host_sub ∈ deny list, same CAS goes dormant + clears lease/claim
    # and overlay (RHS sees pre-UPDATE column values). Headroom gate fail-closes.
    sql = """
    UPDATE rooms
    SET denied_subs = ?, room_key = ?, room_key_epoch = ?, room_key_rotated_at = ?,
        handover_candidate_expires_at = CASE
          WHEN handover_candidate_sub IN (SELECT value FROM json_each(?)) THEN NULL
          ELSE handover_candidate_expires_at
        END,
        handover_candidate_sub = CASE
          WHEN handover_candidate_sub IN (SELECT value FROM json_each(?)) THEN NULL
          ELSE handover_candidate_sub
        END,
        host_lease_expires_at = CASE
          WHEN active_host_sub IN (SELECT value FROM json_each(?)) THEN NULL
          ELSE host_lease_expires_at
        END,
        state = CASE
          WHEN active_host_sub IN (SELECT value FROM json_each(?)) THEN 'dormant'
          ELSE state
        END,
        session_overlay = CASE
          WHEN active_host_sub IN (SELECT value FROM json_each(?))
            THEN #{cleared_overlay_sql()}
          ELSE session_overlay
        END,
        active_host_sub = CASE
          WHEN active_host_sub IN (SELECT value FROM json_each(?)) THEN NULL
          ELSE active_host_sub
        END,
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND room_key_epoch = ?
      AND (
        active_host_sub IS NULL
        OR active_host_sub NOT IN (SELECT value FROM json_each(?))
        OR #{overlay_clear_headroom_sql()}
      )
    """

    case World.Repo.query(sql, [
           json,
           new_key,
           new_epoch,
           now,
           json,
           json,
           json,
           json,
           json,
           json,
           room.room_id,
           expected_epoch,
           json
         ]) do
      {:ok, %{num_rows: 1}} ->
        RoomKeyGrace.put(room.room_id, prev_key, prev_epoch)
        {:ok, new_epoch}

      {:ok, %{num_rows: 0}} ->
        deny_rotate_miss(room, json)

      {:error, error} ->
        {:error, error}
    end
  end

  # Epoch race → :conflict (retry). Active-host overlay stride ceiling → :invalid_revision.
  defp deny_rotate_miss(%Room{} = room, denied_json) when is_binary(denied_json) do
    case get_room(room.room_id) do
      {:ok, %Room{} = fresh} ->
        cond do
          fresh.room_key_epoch != room.room_key_epoch ->
            :conflict

          active_host_in_denied_json?(fresh, denied_json) and
              overlay_lacks_clear_headroom?(fresh) ->
            {:error, :invalid_revision}

          true ->
            :conflict
        end

      {:error, _} = err ->
        err
    end
  end

  defp active_host_in_denied_json?(%Room{active_host_sub: sub}, _json)
       when not is_binary(sub) or sub == "",
       do: false

  defp active_host_in_denied_json?(%Room{active_host_sub: sub}, json) do
    case Jason.decode(json) do
      {:ok, list} when is_list(list) -> sub in list
      _ -> false
    end
  end

  defp clear_handover_candidate_if(%Room{} = room, target_sub)
       when is_binary(target_sub) and target_sub != "" do
    clear_handover_candidates_in(room, [target_sub])
  end

  # Always compare DB column to target list — do not gate on in-memory candidate.
  defp clear_handover_candidates_in(%Room{} = room, targets) when is_list(targets) do
    targets = Enum.filter(targets, &(is_binary(&1) and &1 != ""))
    do_clear_handover_candidates(room.room_id, targets)
  end

  defp do_clear_handover_candidates(_room_id, []), do: :ok

  defp do_clear_handover_candidates(room_id, targets) do
    with {:ok, json} <- encode_denied_subs(targets) do
      sql = """
      UPDATE rooms
      SET handover_candidate_sub = NULL,
          handover_candidate_expires_at = NULL,
          updated_at = CURRENT_TIMESTAMP
      WHERE room_id = ?
        AND handover_candidate_sub IN (SELECT value FROM json_each(?))
      """

      case World.Repo.query(sql, [room_id, json]) do
        {:ok, _} -> :ok
        {:error, error} -> storage_error(error, :clear_handover_candidate)
      end
    end
  end

  # x010e: idempotent kick / already-applied merge — clear leftover active-host claim.
  defp clear_active_host_if_target(room_id, target_sub)
       when is_binary(room_id) and is_binary(target_sub) and target_sub != "" do
    clear_active_hosts_in(room_id, [target_sub])
  end

  defp clear_active_hosts_in(_room_id, []), do: :ok

  defp clear_active_hosts_in(room_id, targets) when is_list(targets) do
    targets = Enum.filter(targets, &(is_binary(&1) and &1 != ""))

    case targets do
      [] -> :ok
      list -> do_clear_active_hosts(room_id, list)
    end
  end

  defp do_clear_active_hosts(room_id, targets) do
    with {:ok, json} <- encode_denied_subs(targets) do
      # Only clear if the host is still on the durable deny list (TOCTOU vs shrink).
      sql = """
      UPDATE rooms
      SET active_host_sub = NULL,
          state = 'dormant',
          host_lease_expires_at = NULL,
          session_overlay = #{cleared_overlay_sql()},
          updated_at = CURRENT_TIMESTAMP
      WHERE room_id = ?
        AND active_host_sub IN (SELECT value FROM json_each(?))
        AND active_host_sub IN (
          SELECT value FROM json_each(COALESCE(denied_subs, '[]'))
        )
        AND #{overlay_clear_headroom_sql()}
      """

      case World.Repo.query(sql, [room_id, json]) do
        {:ok, %{num_rows: n}} when n in [0, 1] ->
          maybe_active_host_clear_miss(room_id, json, n)

        {:ok, _} ->
          :ok

        {:error, error} ->
          storage_error(error, :clear_active_host)
      end
    end
  end

  defp maybe_active_host_clear_miss(_room_id, _json, 1), do: :ok

  defp maybe_active_host_clear_miss(room_id, target_json, 0) do
    case get_room(room_id) do
      {:ok, %Room{} = room} ->
        # Require durable deny still lists the host (same as clear UPDATE WHERE).
        still_denied_host? =
          is_binary(room.active_host_sub) and room.active_host_sub != "" and
            room.active_host_sub in decode_editor_subs(room.denied_subs) and
            active_host_in_denied_json?(room, target_json)

        if still_denied_host? and overlay_lacks_clear_headroom?(room) do
          {:error, :invalid_revision}
        else
          # Cleared, undenied via shrink race, or host changed — ok for kick path.
          :ok
        end

      {:error, _} = err ->
        err
    end
  end

  @doc """
  x00a0 / x00d7: after auth friendship/follow revoke, rotate social-visibility rooms owned by
  `affected_owner_subs` (defaults to either party). Optional `event_id` is recorded **after**
  a successful rotate batch (so 503 / partial failure stays retriable); already-recorded ids
  return `{:ok, :already_applied}`. Idempotent “epoch が二重に進まない” holds **only after
  record succeeds**; check-then-act races before record may over-rotate (safe). Mid-batch
  storage failure leaves the event unrecorded — auth outbox retry closes the rest.
  """
  @spec rotate_for_relation_change(owner_sub(), owner_sub()) ::
          {:ok,
           [%{room_id: room_id(), room_key_epoch: non_neg_integer() | :noop}] | :already_applied}
          | {:error, storage_error()}
  def rotate_for_relation_change(sub_a, sub_b), do: rotate_for_relation_change(sub_a, sub_b, [])

  @spec rotate_for_relation_change(owner_sub(), owner_sub(), keyword()) ::
          {:ok,
           [%{room_id: room_id(), room_key_epoch: non_neg_integer() | :noop}] | :already_applied}
          | {:error, storage_error()}
  def rotate_for_relation_change(sub_a, sub_b, opts)
      when is_binary(sub_a) and sub_a != "" and is_binary(sub_b) and sub_b != "" and is_list(opts) do
    owners = relation_affected_owners(opts, sub_a, sub_b)
    event_id = Keyword.get(opts, :event_id)
    rotate_relation_if_new(event_id, owners)
  end

  def rotate_for_relation_change(_, _, _), do: {:ok, []}

  defp relation_affected_owners(opts, sub_a, sub_b) do
    case Keyword.get(opts, :affected_owner_subs) do
      list when is_list(list) and list != [] ->
        list
        |> Enum.filter(&(is_binary(&1) and &1 != ""))
        |> Enum.uniq()

      _ ->
        [sub_a, sub_b]
    end
  end

  defp rotate_relation_if_new(event_id, owners) do
    case RelationEvents.applied?(event_id) do
      true -> {:ok, :already_applied}
      {:error, :storage_error} -> {:error, :storage_error}
      false -> rotate_and_record(event_id, owners)
    end
  end

  defp rotate_and_record(event_id, owners) do
    case rotate_social_rooms_for_owners(owners) do
      {:ok, rotated} -> record_relation_event(event_id, rotated)
      {:error, _} = err -> err
    end
  end

  defp record_relation_event(event_id, rotated) do
    case RelationEvents.record(event_id) do
      :ok ->
        {:ok, rotated}

      :already_applied ->
        # Concurrent deliver finished recording; rotate work already done this call.
        {:ok, rotated}

      {:error, :storage_error} ->
        # Leave unrecorded so auth retry can close; may over-rotate.
        {:error, :storage_error}
    end
  end

  defp rotate_social_rooms_for_owners([]), do: {:ok, []}

  defp rotate_social_rooms_for_owners(owners) when is_list(owners) do
    query =
      from r in Room,
        where: r.owner_sub in ^owners

    try do
      rooms = World.Repo.all(query)

      rooms
      |> Enum.filter(&Visibility.needs_social?(&1.visibility))
      |> Enum.reduce_while([], &accumulate_relation_rotate/2)
      |> finalize_relation_rotate()
    rescue
      error -> storage_error(error, :rotate_for_relation_change)
    end
  end

  # Test inject is compiled only under MIX_ENV=test — absent from prod/dev beams.
  if Mix.env() == :test do
    defp accumulate_relation_rotate(room, acc) do
      case Application.get_env(:world, :relation_rotate_fail_after) do
        n when is_integer(n) and n >= 0 and length(acc) >= n ->
          {:halt, {:error, :storage_error}}

        _ ->
          do_accumulate_relation_rotate(room, acc)
      end
    end
  else
    defp accumulate_relation_rotate(room, acc),
      do: do_accumulate_relation_rotate(room, acc)
  end

  defp do_accumulate_relation_rotate(room, acc) do
    case do_rotate_room_key(room) do
      {:ok, epoch} ->
        {:cont, [%{room_id: room.room_id, room_key_epoch: epoch} | acc]}

      {:error, :storage_error} ->
        # Do not record event_id (caller); auth retry re-runs the batch (over-rotate OK).
        {:halt, {:error, :storage_error}}

      {:error, _} ->
        {:cont, acc}
    end
  end

  defp finalize_relation_rotate({:error, _} = err), do: err
  defp finalize_relation_rotate(list) when is_list(list), do: {:ok, Enum.reverse(list)}

  @doc """
  Visibility narrow + room key rotate in one epoch CAS (x007e). `vis` is an already-parsed,
  narrower-than-current level; the caller (`World.Rooms.set_visibility/3`) owns parsing and
  owner authorization.
  """
  @spec narrow_visibility_with_rotate(Room.t(), String.t()) ::
          {:ok, String.t()} | {:error, storage_error() | :not_found | :invalid_room_id}
  def narrow_visibility_with_rotate(%Room{} = room, vis) when is_binary(vis) do
    cas_visibility_narrow_rotate(room, vis, @rotate_cas_attempts)
  end

  defp cas_visibility_narrow_rotate(_room, _vis, 0) do
    Logger.error("World.Rooms.set_visibility narrow+rotate CAS exhausted")
    {:error, :storage_error}
  end

  defp cas_visibility_narrow_rotate(%Room{} = room, vis, attempts_left) do
    case try_narrow_rotate_once(room, vis) do
      {:ok, _} = ok -> ok
      :conflict -> retry_narrow_after_conflict(room.room_id, vis, attempts_left - 1)
      {:error, error} -> storage_error(error, :set_visibility)
    end
  end

  defp try_narrow_rotate_once(%Room{} = room, vis) do
    expected_epoch = room.room_key_epoch
    new_key = generate_room_key_hex()
    new_epoch = expected_epoch + 1
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    prev_key = room.room_key
    prev_epoch = room.room_key_epoch

    sql = """
    UPDATE rooms
    SET visibility = ?, room_key = ?, room_key_epoch = ?, room_key_rotated_at = ?,
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND room_key_epoch = ?
    """

    case World.Repo.query(sql, [vis, new_key, new_epoch, now, room.room_id, expected_epoch]) do
      {:ok, %{num_rows: 1}} ->
        RoomKeyGrace.put(room.room_id, prev_key, prev_epoch)
        {:ok, vis}

      {:ok, %{num_rows: 0}} ->
        :conflict

      {:error, error} ->
        {:error, error}
    end
  end

  defp retry_narrow_after_conflict(room_id, vis, attempts_left) do
    case get_room(room_id) do
      {:ok, %Room{} = fresh} -> continue_narrow_after_conflict(fresh, vis, attempts_left)
      other -> other
    end
  end

  defp continue_narrow_after_conflict(%Room{} = fresh, vis, attempts_left) do
    cond do
      fresh.visibility == vis ->
        {:ok, vis}

      Visibility.narrower?(vis, fresh.visibility) ->
        cas_visibility_narrow_rotate(fresh, vis, attempts_left)

      true ->
        set_visibility_only(fresh, vis)
    end
  end

  @doc """
  x0147: owner **promotes** `content_rating` (stricter band only) and rotates `room_key` /
  `room_key_epoch` in **one** epoch CAS, parking the previous key in `RoomKeyGrace` (same
  mechanics as visibility narrow). Existing Room Token key material is therefore stale;
  re-issue goes through the x0146 AccessGate, which refuses a `"minor"` caller.

  Returns `{:ok, stored_rating, epoch}`. Same rating is **idempotent** (no rotate, current
  epoch); a concurrent promote that already reached `rating` or stricter during CAS retry also
  returns `{:ok, stored, epoch}`. Demotion on the first read is refused with
  `:rating_demote_forbidden`. Does not touch `denied_subs`, the active host lease, or the
  handover candidate.

  Non-guarantee: a host / guest already holding the old key may still open traffic with the
  **previous** key during the host-side prev grace (≈ Token TTL, `RoomKeyGrace` / `room_aead`);
  closing that window for a minor is host-side work (not world).
  """
  @spec promote_content_rating(room_id(), owner_sub(), term()) ::
          {:ok, String.t(), non_neg_integer()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :invalid_content_rating
             | :rating_demote_forbidden
             | storage_error()}
  def promote_content_rating(room_id, sub, rating) when is_binary(room_id) and is_binary(sub) do
    with {:ok, target} <- ContentRating.parse(rating),
         {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- owner_matches(room, sub) do
      cas_promote_rating(room, target, @rotate_cas_attempts)
    end
  end

  def promote_content_rating(_, _, _), do: {:error, :invalid_room_id}

  defp cas_promote_rating(_room, _target, 0) do
    Logger.error("World.Rooms.promote_content_rating CAS exhausted")
    {:error, :storage_error}
  end

  defp cas_promote_rating(%Room{content_rating: current} = room, target, _attempts_left)
       when current == target,
       do: {:ok, target, room.room_key_epoch}

  defp cas_promote_rating(%Room{} = room, target, attempts_left) do
    if ContentRating.promotion?(room.content_rating, target) do
      case try_promote_rating_once(room, target) do
        {:ok, epoch} -> {:ok, target, epoch}
        :conflict -> retry_promote_after_conflict(room.room_id, target, attempts_left - 1)
        {:error, error} -> storage_error(error, :promote_content_rating)
      end
    else
      {:error, :rating_demote_forbidden}
    end
  end

  # A concurrent promote may already have reached `target` or stricter: the caller's goal is
  # met, so succeed with the **stored** rating (never a spurious demote error / CAS exhaustion).
  defp retry_promote_after_conflict(room_id, target, attempts_left) do
    case get_room(room_id) do
      {:ok, %Room{content_rating: current} = fresh} ->
        if ContentRating.rank(current) >= ContentRating.rank(target) do
          {:ok, current, fresh.room_key_epoch}
        else
          cas_promote_rating(fresh, target, attempts_left)
        end

      other ->
        other
    end
  end

  # `content_rating = expected` guards a lost write even if epoch were ever reused.
  defp try_promote_rating_once(%Room{} = room, target) do
    expected_epoch = room.room_key_epoch
    new_key = generate_room_key_hex()
    new_epoch = expected_epoch + 1
    now = DateTime.utc_now() |> DateTime.truncate(:second)

    sql = """
    UPDATE rooms
    SET content_rating = ?, room_key = ?, room_key_epoch = ?, room_key_rotated_at = ?,
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND room_key_epoch = ?
      AND content_rating = ?
    """

    case World.Repo.query(sql, [
           target,
           new_key,
           new_epoch,
           now,
           room.room_id,
           expected_epoch,
           room.content_rating
         ]) do
      {:ok, %{num_rows: 1}} ->
        RoomKeyGrace.put(room.room_id, room.room_key, expected_epoch)
        {:ok, new_epoch}

      {:ok, %{num_rows: 0}} ->
        :conflict

      {:error, error} ->
        {:error, error}
    end
  end

  # Owner / narrow: always retry on CAS miss. Periodic due: pass `due_cutoff:` so a
  # concurrent rotate that already refreshed `room_key_rotated_at` past the cutoff
  # does not bump another epoch (extra KeyStale).
  defp do_rotate_room_key(%Room{} = room, opts \\ []) do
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
