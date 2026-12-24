defmodule World.Rooms.RoomKey.DenyList do
  @moduledoc """
  Room kick and deny-list management coupled with atomic epoch-CAS Room key rotation
  (x0105 / x010e).

  Guarantees: `kick_sub/3` and `set_denied_subs/3` update `denied_subs` and rotate
  `room_key_epoch` in one CAS (shrink-only keeps epoch via epoch-CAS), park the
  previous key in `World.Rooms.RoomKeyGrace`, and revoke any denied active host or
  handover candidate (failing closed on overlay stride headroom).

  Non-guarantees: owner/auth HTTP checks, social relation revokes, or periodic key rotation.

  Internal implementation unit for `World.Rooms.RoomKey`; external callers should use
  `World.Rooms` or `World.Rooms.RoomKey`.
  """

  require Logger

  import World.Rooms.Internal,
    only: [
      cleared_overlay_sql: 0,
      decode_editor_subs: 1,
      encode_denied_subs: 1,
      get_room: 1,
      overlay_clear_headroom_sql: 0,
      overlay_lacks_clear_headroom?: 1,
      owner_matches: 2,
      storage_error: 2
    ]

  alias World.Rooms.Room
  alias World.Rooms.RoomKey
  alias World.Rooms.RoomKeyGrace
  alias World.Verifier

  @type room_id :: String.t()
  @type owner_sub :: String.t()
  @type storage_error :: :storage_error

  @rotate_cas_attempts 8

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
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  def kick_sub(room_id, owner_sub, target_sub)
      when is_binary(room_id) and is_binary(owner_sub) and is_binary(target_sub) do
    with {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- owner_matches(room, owner_sub),
         :ok <- validate_kick_target(room.owner_sub, target_sub),
         :ok <-
           Verifier.check_ripple(room_id, :ownership, %{
             operation: :kick,
             actor_sub: owner_sub,
             owner_sub: room.owner_sub,
             owner_only: true,
             target_sub: target_sub,
             denied_subs: decode_editor_subs(room.denied_subs)
           }) do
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
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  def set_denied_subs(room_id, owner_sub, subs)
      when is_binary(room_id) and is_binary(owner_sub) and is_list(subs) do
    with {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- owner_matches(room, owner_sub),
         cleaned <- Enum.reject(Enum.uniq(subs), &(&1 == room.owner_sub or &1 == "")),
         {:ok, _json} <- encode_denied_subs(cleaned),
         :ok <-
           Verifier.check_ripple(room_id, :ownership, %{
             operation: :set_denied_subs,
             actor_sub: owner_sub,
             owner_sub: room.owner_sub,
             owner_only: true,
             from_denied_subs: decode_editor_subs(room.denied_subs),
             to_denied_subs: cleaned
           }) do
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
    new_key = RoomKey.generate_room_key_hex()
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
end
