defmodule World.Rooms.Lease.Succession do
  @moduledoc """
  Host succession and expiry sweeper: `handover/3`, `accept_handover/2`,
  `takeover/2`, and `expire_due_host_leases/0`.

  Guarantees: make-before-break handover nomination, claim-TTL accept/takeover CAS,
  and durable sweeper cleanup of expired leases, claims, and handover candidates
  (failing closed on overlay stride headroom).

  Non-guarantees: live host heartbeat (`World.Rooms.Lease.renew_host_lease/2`),
  `host_generation` claim, or Room key rotation.

  Internal implementation unit for `World.Rooms.Lease`; external callers should use
  `World.Rooms` or `World.Rooms.Lease`.
  """

  require Logger

  import World.Rooms.Internal,
    only: [
      get_room: 1,
      storage_error: 2,
      validate_room_id: 1,
      decode_editor_subs: 1,
      cleared_overlay_sql: 0,
      overlay_clear_headroom_sql: 0,
      miss_after_overlay_clear: 1
    ]

  alias World.Rooms.Lease
  alias World.Rooms.Room
  alias World.Rooms.RoomKey

  @type room_id :: String.t()
  @type owner_sub :: String.t()
  @type storage_error :: :storage_error

  @doc """
  x0080 / x00a1 / #308 / **#445**: Graceful Handover stage A. Caller must be live/claimed
  `active_host_sub` or `owner_sub`.

  `target_sub` binary → record `handover_candidate_sub` only (**keep** current
  `active_host_sub` / `state` / live or claim lease — make-before-break; no host gap on
  nominate). Target must be `owner_sub` or listed in `eligible_host_subs`
  (denied → `:invalid_target`). While a candidate is already pending, another
  `target_sub` **replaces** it (re-nominate; cancel via `nil` is not required first).
  `nil` → dormant and clear candidate / claim. Does not change `owner_sub`.
  Live Public lease after cutover is via host mutating proof (`activate_as_host` / renew)
  following `accept_handover/2` claim (or owner resume / takeover claim).
  """
  @spec handover(room_id(), owner_sub(), owner_sub() | nil) ::
          {:ok, Room.t()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :invalid_target
             | :conflict
             | :invalid_revision
             | storage_error()}
  def handover(room_id, caller_sub, target_sub)

  def handover(room_id, caller_sub, target_sub)
      when is_binary(room_id) and is_binary(caller_sub) and caller_sub != "" and
             (is_nil(target_sub) or (is_binary(target_sub) and target_sub != "")) do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- authorize_handover_caller(room, caller_sub),
         :ok <- reject_denied_handover_target(room, target_sub) do
      case target_sub do
        nil -> cas_write_dormant(room_id, caller_sub)
        target -> cas_handover_nominate(room_id, caller_sub, target)
      end
    end
  end

  def handover(_, _, _), do: {:error, :invalid_target}

  # x0105: do not nominate a denied sub (accept would always fail).
  # Nominate only owner ∪ eligible_host_subs (and never denied). Leaves default to nil.
  defp reject_denied_handover_target(_room, nil), do: :ok

  defp reject_denied_handover_target(%Room{} = room, target)
       when is_binary(target) and target != "" do
    cond do
      RoomKey.denied?(room, target) ->
        {:error, :invalid_target}

      room.owner_sub == target ->
        :ok

      target in decode_editor_subs(room.eligible_host_subs) ->
        :ok

      true ->
        {:error, :invalid_target}
    end
  end

  @doc """
  x00a1 / #308 / **#445**: Handover stage B — caller must equal unexpired
  `handover_candidate_sub`.

  CAS records claimed host (`active_host_sub`) while staying **dormant**, including when
  the previous host was still **live** (cutover steal). Sets `host_lease_expires_at` as a
  **claim TTL** (`:host_claim_ttl_seconds`, default 900; Public still requires
  `state=active`). Expired claims are projected clear on read and swept.
  """
  @spec accept_handover(room_id(), owner_sub()) ::
          {:ok, Room.t()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :conflict
             | :invalid_revision
             | storage_error()}
  def accept_handover(room_id, caller_sub)
      when is_binary(room_id) and is_binary(caller_sub) and caller_sub != "" do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- authorize_handover_accept(room, caller_sub) do
      cas_handover_accept(room_id, caller_sub)
    end
  end

  def accept_handover(_, _), do: {:error, :invalid_room_id}

  defp authorize_handover_accept(%Room{} = room, caller_sub) do
    now = DateTime.utc_now() |> DateTime.truncate(:second)

    cond do
      # x0105: denied subs cannot accept handover (owner never denied).
      RoomKey.denied?(room, caller_sub) ->
        {:error, :forbidden_host}

      room.handover_candidate_sub != caller_sub ->
        {:error, :forbidden_host}

      match?(%DateTime{}, room.handover_candidate_expires_at) and
          DateTime.compare(room.handover_candidate_expires_at, now) != :gt ->
        {:error, :forbidden_host}

      true ->
        :ok
    end
  end

  @doc """
  x0080 / x009e / #308: Manual Takeover CAS — unclaimed dormant or lease/claim-expired, and
  caller is `owner_sub` or listed in `eligible_host_subs`.

  Records claimed host while staying **dormant**, with `host_lease_expires_at` as claim TTL
  (Public still requires `state=active`). Crash before first mutate → TTL / sweeper frees the claim.
  """
  @spec takeover(room_id(), owner_sub()) ::
          {:ok, Room.t()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :conflict
             | :invalid_revision
             | storage_error()}
  def takeover(room_id, caller_sub)
      when is_binary(room_id) and is_binary(caller_sub) and caller_sub != "" do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- get_room(room_id),
         room = Lease.lease_view_public(room),
         :ok <- authorize_takeover_caller(room, caller_sub),
         :ok <- reject_pending_handover_steal(room) do
      now = DateTime.utc_now() |> DateTime.truncate(:second)
      claim_expires = DateTime.add(now, Lease.host_claim_ttl_seconds(), :second)

      # Host identity change: clear overlay (bump revision) so prior host inventory
      # cannot leak into the new host's composed scene — even if sweeper has not run.
      # x00a1: refuse while unexpired candidate remains (SQL also gates).
      # #308: claim + claim TTL — Public live only after host mutating API.
      # x010e: SQL also refuses denied callers (closes read→kick→claim race).
      sql = """
      UPDATE rooms
      SET active_host_sub = ?,
          state = 'dormant',
          host_lease_expires_at = ?,
          handover_candidate_sub = NULL,
          handover_candidate_expires_at = NULL,
          session_overlay = #{cleared_overlay_sql()},
          updated_at = CURRENT_TIMESTAMP
      WHERE room_id = ?
        AND (
          (state = 'dormant' AND active_host_sub IS NULL)
          OR (host_lease_expires_at IS NOT NULL AND host_lease_expires_at <= ?)
        )
        AND (
          handover_candidate_sub IS NULL
          OR handover_candidate_expires_at IS NULL
          OR handover_candidate_expires_at <= ?
        )
        AND NOT EXISTS (
          SELECT 1 FROM json_each(COALESCE(denied_subs, '[]')) WHERE value = ?
        )
        AND #{overlay_clear_headroom_sql()}
      """

      case World.Repo.query(sql, [caller_sub, claim_expires, room_id, now, now, caller_sub]) do
        {:ok, %{num_rows: 1}} -> get_room(room_id)
        {:ok, %{num_rows: 0}} -> miss_after_overlay_clear(room_id)
        {:error, error} -> storage_error(error, :takeover)
      end
    end
  end

  def takeover(_, _), do: {:error, :invalid_room_id}

  defp reject_pending_handover_steal(%Room{} = room) do
    if Lease.pending_handover_candidate?(room), do: {:error, :conflict}, else: :ok
  end

  defp authorize_takeover_caller(%Room{} = room, sub) do
    cond do
      # x0105: denied before owner/eligible allow (owner never denied).
      RoomKey.denied?(room, sub) -> {:error, :forbidden_host}
      room.owner_sub == sub -> :ok
      sub in decode_editor_subs(room.eligible_host_subs) -> :ok
      true -> {:error, :forbidden_host}
    end
  end

  @doc """
  x0080 / x009e / x00a1 / #308: sweep lease-expired **active** sessions to dormant,
  clear expired **claimed-dormant** host claims, and clear expired handover candidates
  (durable counterpart to `lease_view` projection).

  Returns `{ok_count, err_count}`. `err_count` includes stride-ceiling skips
  (due but cannot clear overlay without GenRev regression) so zombies are visible
  in sweeper metrics.
  """
  @spec expire_due_host_leases() :: {non_neg_integer(), non_neg_integer()}
  def expire_due_host_leases do
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    _ = expire_due_handover_candidates(now)
    {claim_cleared, claim_blocked} = expire_due_host_claims(now)

    # #445: do not clear unexpired handover_candidate_* here — nominate may keep a
    # live host; lease expiry must leave the candidate for accept. Candidate TTL is
    # expire_due_handover_candidates/1.
    sql = """
    UPDATE rooms
    SET active_host_sub = NULL,
        state = 'dormant',
        host_lease_expires_at = NULL,
        session_overlay = #{cleared_overlay_sql()},
        updated_at = CURRENT_TIMESTAMP
    WHERE state = 'active'
      AND (host_lease_expires_at IS NULL OR host_lease_expires_at <= ?)
      AND #{overlay_clear_headroom_sql()}
    """

    case World.Repo.query(sql, [now]) do
      {:ok, %{num_rows: n}} when is_integer(n) ->
        blocked = count_due_overlay_stride_blocked(now) + claim_blocked

        if blocked > 0 do
          Logger.warning(
            "host lease sweep: #{blocked} due room(s) blocked by overlay stride ceiling"
          )
        end

        {n + claim_cleared, blocked}

      {:ok, _} ->
        {claim_cleared, count_due_overlay_stride_blocked(now) + claim_blocked}

      {:error, error} ->
        _ = storage_error(error, :expire_due_host_leases)
        {claim_cleared, 1 + claim_blocked}
    end
  end

  # #308: free expired claims. Empty overlay → no revision bump; non-empty → clear+bump.
  defp expire_due_host_claims(now) do
    emptied = expire_due_host_claims_keep_overlay(now)
    cleared = expire_due_host_claims_clear_overlay(now)
    total = emptied + cleared

    if total > 0 do
      Logger.info("host claim sweep: expired=#{total}")
    end

    {total, count_due_claim_overlay_stride_blocked(now)}
  end

  defp expire_due_host_claims_keep_overlay(now) do
    sql = """
    UPDATE rooms
    SET active_host_sub = NULL,
        host_lease_expires_at = NULL,
        updated_at = CURRENT_TIMESTAMP
    WHERE state = 'dormant'
      AND active_host_sub IS NOT NULL
      AND (host_lease_expires_at IS NULL OR host_lease_expires_at <= ?)
      AND COALESCE(json_array_length(json_extract(session_overlay, '$.entries')), 0) = 0
    """

    case World.Repo.query(sql, [now]) do
      {:ok, %{num_rows: n}} when is_integer(n) ->
        n

      {:ok, _} ->
        0

      {:error, error} ->
        _ = storage_error(error, :expire_due_host_claims)
        0
    end
  end

  defp expire_due_host_claims_clear_overlay(now) do
    sql = """
    UPDATE rooms
    SET active_host_sub = NULL,
        host_lease_expires_at = NULL,
        session_overlay = #{cleared_overlay_sql()},
        updated_at = CURRENT_TIMESTAMP
    WHERE state = 'dormant'
      AND active_host_sub IS NOT NULL
      AND (host_lease_expires_at IS NULL OR host_lease_expires_at <= ?)
      AND COALESCE(json_array_length(json_extract(session_overlay, '$.entries')), 0) > 0
      AND #{overlay_clear_headroom_sql()}
    """

    case World.Repo.query(sql, [now]) do
      {:ok, %{num_rows: n}} when is_integer(n) ->
        n

      {:ok, _} ->
        0

      {:error, error} ->
        _ = storage_error(error, :expire_due_host_claims)
        0
    end
  end

  defp count_due_claim_overlay_stride_blocked(now) do
    sql = """
    SELECT COUNT(*) AS c
    FROM rooms
    WHERE state = 'dormant'
      AND active_host_sub IS NOT NULL
      AND (host_lease_expires_at IS NULL OR host_lease_expires_at <= ?)
      AND COALESCE(json_array_length(json_extract(session_overlay, '$.entries')), 0) > 0
      AND NOT (#{overlay_clear_headroom_sql()})
    """

    case World.Repo.query(sql, [now]) do
      {:ok, %{rows: [[c]]}} when is_integer(c) -> c
      _ -> 0
    end
  end

  defp expire_due_handover_candidates(now) do
    sql = """
    UPDATE rooms
    SET handover_candidate_sub = NULL,
        handover_candidate_expires_at = NULL,
        updated_at = CURRENT_TIMESTAMP
    WHERE handover_candidate_sub IS NOT NULL
      AND (handover_candidate_expires_at IS NULL OR handover_candidate_expires_at <= ?)
    """

    case World.Repo.query(sql, [now]) do
      {:ok, %{num_rows: n}} when is_integer(n) and n > 0 ->
        Logger.info("handover candidate sweep: expired=#{n}")
        n

      {:ok, _} ->
        0

      {:error, error} ->
        _ = storage_error(error, :expire_due_handover_candidates)
        0
    end
  end

  defp count_due_overlay_stride_blocked(now) do
    sql = """
    SELECT COUNT(*) AS c
    FROM rooms
    WHERE state = 'active'
      AND (host_lease_expires_at IS NULL OR host_lease_expires_at <= ?)
      AND NOT (#{overlay_clear_headroom_sql()})
    """

    case World.Repo.query(sql, [now]) do
      {:ok, %{rows: [[c]]}} when is_integer(c) -> c
      _ -> 0
    end
  end

  defp authorize_handover_caller(%Room{} = room, caller_sub) do
    room = Lease.lease_view_public(room)

    cond do
      room.state == "active" and room.active_host_sub == caller_sub -> :ok
      # #308: claimed-not-live host may cancel / re-nominate before first mutate.
      room.state == "dormant" and room.active_host_sub == caller_sub -> :ok
      room.owner_sub == caller_sub -> :ok
      true -> {:error, :forbidden_host}
    end
  end

  defp cas_handover_nominate(room_id, caller_sub, target_sub) do
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    cand_expires = DateTime.add(now, Lease.host_lease_ttl_seconds(), :second)

    sql = """
    UPDATE rooms
    SET handover_candidate_sub = ?,
        handover_candidate_expires_at = ?,
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND (
        (state = 'active' AND active_host_sub = ?)
        OR (state = 'dormant' AND active_host_sub = ?)
        OR owner_sub = ?
      )
    """

    case World.Repo.query(sql, [
           target_sub,
           cand_expires,
           room_id,
           caller_sub,
           caller_sub,
           caller_sub
         ]) do
      {:ok, %{num_rows: 1}} -> get_room(room_id)
      {:ok, %{num_rows: 0}} -> {:error, :conflict}
      {:error, error} -> storage_error(error, :handover)
    end
  end

  # #308: accept claims host credential — dormant + claim TTL (Public stays empty).
  # #445: may steal from a still-live previous host (cutover after nominate keep-alive).
  # x010e: refuse if caller landed on denied_subs between authorize and CAS.
  defp cas_handover_accept(room_id, caller_sub) do
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    claim_expires = DateTime.add(now, Lease.host_claim_ttl_seconds(), :second)

    sql = """
    UPDATE rooms
    SET active_host_sub = ?,
        state = 'dormant',
        host_lease_expires_at = ?,
        handover_candidate_sub = NULL,
        handover_candidate_expires_at = NULL,
        session_overlay = #{cleared_overlay_sql()},
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND handover_candidate_sub = ?
      AND handover_candidate_expires_at IS NOT NULL
      AND handover_candidate_expires_at > ?
      AND NOT EXISTS (
        SELECT 1 FROM json_each(COALESCE(denied_subs, '[]')) WHERE value = ?
      )
      AND #{overlay_clear_headroom_sql()}
    """

    case World.Repo.query(sql, [
           caller_sub,
           claim_expires,
           room_id,
           caller_sub,
           now,
           caller_sub
         ]) do
      {:ok, %{num_rows: 1}} -> get_room(room_id)
      {:ok, %{num_rows: 0}} -> miss_after_overlay_clear(room_id)
      {:error, error} -> storage_error(error, :accept_handover)
    end
  end

  defp cas_write_dormant(room_id, caller_sub) do
    sql = """
    UPDATE rooms
    SET active_host_sub = NULL,
        state = 'dormant',
        host_lease_expires_at = NULL,
        handover_candidate_sub = NULL,
        handover_candidate_expires_at = NULL,
        session_overlay = #{cleared_overlay_sql()},
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND (
        (state = 'active' AND active_host_sub = ?)
        OR (state = 'dormant' AND active_host_sub = ?)
        OR owner_sub = ?
      )
      AND #{overlay_clear_headroom_sql()}
    """

    case World.Repo.query(sql, [room_id, caller_sub, caller_sub, caller_sub]) do
      {:ok, %{num_rows: 1}} -> get_room(room_id)
      {:ok, %{num_rows: 0}} -> miss_after_overlay_clear(room_id)
      {:error, error} -> storage_error(error, :handover)
    end
  end
end
