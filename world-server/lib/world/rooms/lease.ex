defmodule World.Rooms.Lease do
  @moduledoc """
  Host lease, handover, takeover and `host_generation` claim (x0080 / x00a1 / x009e / **x010e**;
  x00d6 split from `World.Rooms`).

  Guarantees: lease transitions are SQL CAS on `rooms`; expired leases project as dormant on read
  (`lease_view_public/1`) and are durably cleared by `expire_due_host_leases/0`; overlay clear on
  host change fails closed at the revision stride.
  **x010e**: `renew_host_lease/2`, `ensure_active_host/2`, and `authorize_host_role/2` reject
  `denied_subs` (`:sub_denied`) so a kicked former host cannot keep heartbeat / host-token
  mutating paths alive after deny+rotate cleared the claim.

  Non-guarantees: scene mutation semantics, Room key rotation, catalog listing.

  Callers should use the `World.Rooms` facade; this module is the implementation unit.
  """

  require Logger

  import World.Rooms.Internal,
    only: [
      get_room: 1,
      storage_error: 2,
      lease_valid?: 1,
      validate_room_id: 1,
      decode_editor_subs: 1,
      cleared_overlay_sql: 0,
      overlay_clear_headroom_sql: 0,
      miss_after_overlay_clear: 1
    ]

  alias World.Rooms.Room
  alias World.Rooms.RoomKey

  @type room_id :: String.t()
  @type owner_sub :: String.t()
  @type storage_error :: :storage_error

  @host_lease_ttl_default_seconds 300
  @host_claim_ttl_default_seconds 900

  @doc "Public lease view for HTTP session summaries (expired → dormant projection)."
  @spec lease_view_public(Room.t()) :: Room.t()
  def lease_view_public(%Room{} = room), do: lease_view(room)

  @doc """
  x0080: re-read room with **read-only** lease view (expired active looks dormant).

  Does not write DB — durable expiry is `expire_due_host_leases/0` (sweeper).
  """
  @spec get_session(room_id()) ::
          {:ok, Room.t()} | {:error, :invalid_room_id | :not_found | storage_error()}
  def get_session(room_id) when is_binary(room_id) do
    with {:ok, %Room{} = room} <- get_room(room_id) do
      {:ok, lease_view(room)}
    end
  end

  def get_session(_), do: {:error, :invalid_room_id}

  @doc """
  x0080 / x00a1 / #308: whether `sub` may receive `role=host` Room Token.

  Allowed when:
  - live session (`state = active`, lease valid) and `sub == active_host_sub`, or
  - claimed-but-not-live (`state = dormant`, `active_host_sub == sub`) after
    takeover / accept, or
  - unclaimed dormant (or lease-expired projection), **no unexpired handover candidate**,
    `active_host_sub` empty, and `sub == owner_sub` (owner resume).
  Pending candidate blocks owner resume — owner cancels with `handover(nil)` first
  (explicit reclaim; never via renew/activate side effects).
  Token success does **not** make Public `active`; first host mutating API does.
  """
  @spec authorize_host_role(Room.t(), owner_sub()) ::
          :ok | {:error, :forbidden_host | :sub_denied}
  def authorize_host_role(%Room{} = room, sub) when is_binary(sub) and sub != "" do
    room = lease_view(room)

    cond do
      # x010e: deny-list before live/claimed/resume allow (owner never denied).
      RoomKey.denied?(room, sub) -> {:error, :sub_denied}
      host_role_allowed?(room, sub) -> :ok
      true -> {:error, :forbidden_host}
    end
  end

  def authorize_host_role(_, _), do: {:error, :forbidden_host}

  defp host_role_allowed?(%Room{} = room, sub) do
    live_host?(room, sub) or claimed_host?(room, sub) or owner_resume_unclaimed?(room, sub)
  end

  defp live_host?(%Room{} = room, sub),
    do: room.state == "active" and room.active_host_sub == sub

  defp claimed_host?(%Room{} = room, sub),
    do: room.state == "dormant" and room.active_host_sub == sub

  @doc """
  x0080 / x00a1 / #308: mark `sub` as live compute host and renew lease.

  Called from host **mutating** HTTP (host_keys / scene write / seal / overlay), not from
  Host Token issue. CAS: renew only if already live `active_host_sub`, or promote from
  dormant / lease-expired **without** an unexpired handover candidate.
  Candidate must `accept_handover/2` first; owner cancels with `handover(nil)` before resume.
  """
  @spec activate_as_host(room_id(), owner_sub()) ::
          {:ok, Room.t()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :sub_denied
             | :conflict
             | :invalid_revision
             | storage_error()}
  def activate_as_host(room_id, sub) when is_binary(room_id) and is_binary(sub) and sub != "" do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- get_room(room_id),
         room = lease_view(room),
         :ok <- authorize_host_role(room, sub) do
      cas_activate_host_token(room_id, sub)
    end
  end

  def activate_as_host(_, _), do: {:error, :invalid_room_id}

  defp pending_handover_candidate?(%Room{} = room) do
    is_binary(room.handover_candidate_sub) and room.handover_candidate_sub != "" and
      match?(%DateTime{}, room.handover_candidate_expires_at) and
      DateTime.compare(room.handover_candidate_expires_at, DateTime.utc_now()) == :gt
  end

  @doc false
  @spec activate_as_host_cas(room_id(), owner_sub()) ::
          {:ok, Room.t()}
          | {:error,
             :invalid_room_id | :not_found | :conflict | :invalid_revision | storage_error()}
  def activate_as_host_cas(room_id, sub)
      when is_binary(room_id) and is_binary(sub) and sub != "" do
    with :ok <- validate_room_id(room_id) do
      cas_activate_host_token(room_id, sub)
    end
  end

  def activate_as_host_cas(_, _), do: {:error, :invalid_room_id}

  @doc """
  x0080 / #308: renew live lease, or promote authorized dormant/claimed host to live
  (heartbeat / seal / host_keys / scene write). Host Token issue does not call this.
  """
  @spec renew_host_lease(room_id(), owner_sub()) ::
          :ok
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :sub_denied
             | :conflict
             | :invalid_revision
             | storage_error()}
  def renew_host_lease(room_id, sub) when is_binary(room_id) and is_binary(sub) and sub != "" do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- reject_denied_host(room, sub) do
      case cas_renew_active_host(room_id, sub) do
        {:ok, _} ->
          :ok

        {:error, :conflict} ->
          renew_or_promote_after_conflict(room_id, sub)

        other ->
          other
      end
    end
  end

  def renew_host_lease(_, _), do: {:error, :invalid_room_id}

  # x010e: kicked hosts must not renew/promote even if a stale claim row remains.
  defp reject_denied_host(%Room{} = room, sub) do
    if RoomKey.denied?(room, sub), do: {:error, :sub_denied}, else: :ok
  end

  # Live under another host → :conflict (TOCTOU). Otherwise promote dormant/claim.
  defp renew_or_promote_after_conflict(room_id, sub) do
    with {:ok, %Room{} = room} <- get_room(room_id),
         room = lease_view(room),
         :ok <- reject_live_other_host(room, sub) do
      activate_as_host_result(room_id, sub)
    end
  end

  defp reject_live_other_host(%Room{state: "active", active_host_sub: other}, sub)
       when is_binary(other) and other != sub,
       do: {:error, :conflict}

  defp reject_live_other_host(_, _), do: :ok

  defp activate_as_host_result(room_id, sub) do
    case activate_as_host(room_id, sub) do
      {:ok, _} -> :ok
      {:error, _} = err -> err
    end
  end

  @doc """
  x0080 / #308: host **credential** gate for host HTTP (name kept for callers).

  Passes when `sub` may act as compute host now:
  - live (`state=active` + valid lease + `active_host_sub`), or
  - claimed-not-live (dormant + unexpired claim deadline on `host_lease_expires_at`), or
  - unclaimed dormant owner resume (`owner_resume_unclaimed?/2`).

  Does **not** mint a Public live lease by itself — mutating paths call `renew_host_lease/2`.
  GET scene uses this gate without activating (Public stays empty until mutate).
  """
  @spec ensure_active_host(room_id(), owner_sub()) ::
          :ok
          | {:error,
             :not_found | :forbidden_host | :sub_denied | :invalid_room_id | storage_error()}
  def ensure_active_host(room_id, sub) when is_binary(room_id) and is_binary(sub) do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- reject_denied_host(room, sub) do
      room = lease_view(room)

      cond do
        room.state == "active" and room.active_host_sub == sub ->
          :ok

        room.state == "dormant" and room.active_host_sub == sub ->
          :ok

        owner_resume_unclaimed?(room, sub) ->
          :ok

        true ->
          {:error, :forbidden_host}
      end
    end
  end

  def ensure_active_host(_, _), do: {:error, :invalid_room_id}

  defp owner_resume_unclaimed?(%Room{} = room, sub) do
    room.state == "dormant" and is_nil(room.active_host_sub) and room.owner_sub == sub and
      is_nil(room.handover_candidate_sub)
  end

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
         room = lease_view(room),
         :ok <- authorize_takeover_caller(room, caller_sub),
         :ok <- reject_pending_handover_steal(room) do
      now = DateTime.utc_now() |> DateTime.truncate(:second)
      claim_expires = DateTime.add(now, host_claim_ttl_seconds(), :second)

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
    if pending_handover_candidate?(room), do: {:error, :conflict}, else: :ok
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
    room = lease_view(room)

    cond do
      room.state == "active" and room.active_host_sub == caller_sub -> :ok
      # #308: claimed-not-live host may cancel / re-nominate before first mutate.
      room.state == "dormant" and room.active_host_sub == caller_sub -> :ok
      room.owner_sub == caller_sub -> :ok
      true -> {:error, :forbidden_host}
    end
  end

  # Read-only: expired live lease / claim TTL look unclaimed dormant; expired handover
  # candidate cleared without writing (GET / Waiting poll safe). Durable clear is sweeper.
  defp lease_view(%Room{} = room) do
    room =
      cond do
        room.state == "active" and not lease_valid?(room.host_lease_expires_at) ->
          %{room | state: "dormant", active_host_sub: nil, host_lease_expires_at: nil}

        # #308: claimed-dormant with past/missing claim TTL → unclaimed for authorize / CTA.
        room.state == "dormant" and is_binary(room.active_host_sub) and
            not lease_valid?(room.host_lease_expires_at) ->
          %{room | active_host_sub: nil, host_lease_expires_at: nil}

        true ->
          room
      end

    clear_expired_candidate_projection(room)
  end

  defp clear_expired_candidate_projection(%Room{} = room) do
    now = DateTime.utc_now()

    expired? =
      is_binary(room.handover_candidate_sub) and
        (not match?(%DateTime{}, room.handover_candidate_expires_at) or
           DateTime.compare(room.handover_candidate_expires_at, now) != :gt)

    if expired? do
      %{room | handover_candidate_sub: nil, handover_candidate_expires_at: nil}
    else
      room
    end
  end

  # Mutating activate path: renew self OR promote dormant/claim OR take expired other host.
  # Self / unclaimed promote keeps overlay (no revision bump) so GET→mutate stays coherent (#308).
  # Expired-other / host-change claim clears+bumps (x009e).
  # x00a1: claim SQL refuses unexpired handover_candidate (owner resume cannot wipe nominate).
  defp cas_activate_host_token(room_id, sub) do
    case cas_renew_active_host_while_lease_valid(room_id, sub) do
      {:ok, _} = ok ->
        ok

      {:error, :conflict} ->
        case cas_promote_self_or_unclaimed(room_id, sub) do
          {:ok, _} = ok -> ok
          {:error, :conflict} -> cas_claim_host_clearing_overlay(room_id, sub)
          {:error, _} = err -> err
        end

      {:error, _} = err ->
        err
    end
  end

  # #308: first live proof from durable dormant (unclaimed or unexpired self-claim) — keep overlay.
  # Lease-expired `state=active` rows still go through clear-overlay claim (x009e session end).
  # x010e: refuse denied callers at SQL (kick race after authorize_host_role).
  defp cas_promote_self_or_unclaimed(room_id, sub) do
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    expires = DateTime.add(now, host_lease_ttl_seconds(), :second)

    sql = """
    UPDATE rooms
    SET active_host_sub = ?,
        state = 'active',
        host_lease_expires_at = ?,
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND state = 'dormant'
      AND (
        active_host_sub IS NULL
        OR (
          active_host_sub = ?
          AND host_lease_expires_at IS NOT NULL
          AND host_lease_expires_at > ?
        )
      )
      AND (
        handover_candidate_sub IS NULL
        OR handover_candidate_expires_at IS NULL
        OR handover_candidate_expires_at <= ?
      )
      AND NOT EXISTS (
        SELECT 1 FROM json_each(COALESCE(denied_subs, '[]')) WHERE value = ?
      )
    """

    case World.Repo.query(sql, [sub, expires, room_id, sub, now, now, sub]) do
      {:ok, %{num_rows: 1}} -> get_room(room_id)
      {:ok, %{num_rows: 0}} -> {:error, :conflict}
      {:error, error} -> storage_error(error, :activate_as_host)
    end
  end

  # Unlike heartbeat `cas_renew_active_host/2`, refuse expired leases so activate
  # falls through to clear-overlay claim (session effectively ended).
  defp cas_renew_active_host_while_lease_valid(room_id, sub) do
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    expires = DateTime.add(now, host_lease_ttl_seconds(), :second)

    sql = """
    UPDATE rooms
    SET host_lease_expires_at = ?,
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND state = 'active'
      AND active_host_sub = ?
      AND host_lease_expires_at IS NOT NULL
      AND host_lease_expires_at > ?
    """

    case World.Repo.query(sql, [expires, room_id, sub, now]) do
      {:ok, %{num_rows: 1}} -> get_room(room_id)
      {:ok, %{num_rows: 0}} -> {:error, :conflict}
      {:error, error} -> storage_error(error, :activate_as_host)
    end
  end

  defp cas_claim_host_clearing_overlay(room_id, sub) do
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    expires = DateTime.add(now, host_lease_ttl_seconds(), :second)

    # #308: promote unclaimed / self-claim / lease-expired only — never steal a live claim.
    # x010e: refuse denied callers at SQL.
    sql = """
    UPDATE rooms
    SET active_host_sub = ?,
        state = 'active',
        host_lease_expires_at = ?,
        handover_candidate_sub = NULL,
        handover_candidate_expires_at = NULL,
        session_overlay = #{cleared_overlay_sql()},
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND (
        active_host_sub IS NULL
        OR active_host_sub = ?
        OR (host_lease_expires_at IS NOT NULL AND host_lease_expires_at <= ?)
      )
      AND (
        state = 'dormant'
        OR host_lease_expires_at IS NULL
        OR host_lease_expires_at <= ?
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

    case World.Repo.query(sql, [sub, expires, room_id, sub, now, now, now, sub]) do
      {:ok, %{num_rows: 1}} -> get_room(room_id)
      {:ok, %{num_rows: 0}} -> miss_after_overlay_clear(room_id)
      {:error, error} -> storage_error(error, :activate_as_host)
    end
  end

  defp cas_renew_active_host(room_id, sub) do
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    expires = DateTime.add(now, host_lease_ttl_seconds(), :second)

    sql = """
    UPDATE rooms
    SET host_lease_expires_at = ?,
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND state = 'active'
      AND active_host_sub = ?
    """

    case World.Repo.query(sql, [expires, room_id, sub]) do
      {:ok, %{num_rows: 1}} -> get_room(room_id)
      {:ok, %{num_rows: 0}} -> {:error, :conflict}
      {:error, error} -> storage_error(error, :renew_host_lease)
    end
  end

  # #445: nominate records candidate only — keep live/claimed host (make-before-break).
  # Overlay stays until accept (host identity unchanged on nominate).
  defp cas_handover_nominate(room_id, caller_sub, target_sub) do
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    cand_expires = DateTime.add(now, host_lease_ttl_seconds(), :second)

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
    claim_expires = DateTime.add(now, host_claim_ttl_seconds(), :second)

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

  defp host_lease_ttl_seconds do
    case Application.get_env(:world, :host_lease_ttl_seconds, @host_lease_ttl_default_seconds) do
      n when is_integer(n) and n > 0 -> n
      _ -> @host_lease_ttl_default_seconds
    end
  end

  # #308: longer than live lease by default — cold host spawn must finish before claim frees.
  defp host_claim_ttl_seconds do
    case Application.get_env(:world, :host_claim_ttl_seconds, @host_claim_ttl_default_seconds) do
      n when is_integer(n) and n > 0 -> n
      _ -> @host_claim_ttl_default_seconds
    end
  end

  # Concurrent host_keys (owner dual-start overlap) must not mint the same generation
  # for two different pubs — optimistic CAS + retry (x003a).
  @claim_host_generation_attempts 8

  @doc """
  x003a: assign / reuse `host_generation` for an attested host_pub.

  Same pub → keep generation (CAS confirm). Different pub (or first claim) → bump via CAS.
  Returns generation >= 1. Safe under concurrent `host_keys` for the same room.
  """
  @spec claim_host_generation(room_id(), binary()) ::
          {:ok, pos_integer()}
          | {:error, :invalid_room_id | :not_found | :invalid_host_pub | storage_error()}
  def claim_host_generation(room_id, host_pub)
      when is_binary(room_id) and is_binary(host_pub) and byte_size(host_pub) == 32 do
    with :ok <- validate_room_id(room_id) do
      encoded = Base.url_encode64(host_pub, padding: false)
      claim_host_generation_cas(room_id, encoded, @claim_host_generation_attempts)
    end
  end

  def claim_host_generation(_, host_pub) when is_binary(host_pub), do: {:error, :invalid_host_pub}
  def claim_host_generation(_, _), do: {:error, :invalid_room_id}

  @doc """
  x003a: seal path — attestation `(host_pub, host_generation)` must match Room ledger.
  Rejects TTL-valid but superseded attestations.
  """
  @spec match_claimed_host(room_id(), binary(), pos_integer()) ::
          :ok
          | {:error,
             :invalid_room_id
             | :not_found
             | :invalid_host_pub
             | :stale_host_attestation
             | storage_error()}
  def match_claimed_host(room_id, host_pub, host_generation)
      when is_binary(room_id) and is_binary(host_pub) and byte_size(host_pub) == 32 and
             is_integer(host_generation) and host_generation >= 1 do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- get_room(room_id) do
      encoded = Base.url_encode64(host_pub, padding: false)

      if room.attested_host_pub == encoded and room.host_generation == host_generation do
        :ok
      else
        {:error, :stale_host_attestation}
      end
    end
  end

  def match_claimed_host(_, host_pub, _) when is_binary(host_pub), do: {:error, :invalid_host_pub}
  def match_claimed_host(_, _, _), do: {:error, :invalid_room_id}

  defp claim_host_generation_cas(_room_id, _encoded, 0) do
    Logger.error("World.Rooms.claim_host_generation CAS exhausted")
    {:error, :storage_error}
  end

  defp claim_host_generation_cas(room_id, encoded, attempts_left) do
    case get_room(room_id) do
      {:ok, %Room{} = room} ->
        case try_claim_once(room_id, room, encoded) do
          {:ok, gen} ->
            {:ok, gen}

          :conflict ->
            claim_host_generation_cas(room_id, encoded, attempts_left - 1)

          {:error, error} ->
            storage_error(error, :claim_host_generation)
        end

      other ->
        other
    end
  end

  defp try_claim_once(room_id, %Room{} = room, encoded) do
    gen = room.host_generation || 0

    if same_claimed_host?(room, encoded, gen) do
      map_cas_result(cas_confirm_same_host(room_id, gen, encoded), gen)
    else
      next = max(gen, 0) + 1
      map_cas_result(cas_bump_host(room_id, gen, room.attested_host_pub, next, encoded), next)
    end
  end

  defp same_claimed_host?(%Room{attested_host_pub: pub}, encoded, gen)
       when pub == encoded and is_integer(gen) and gen >= 1,
       do: true

  defp same_claimed_host?(_, _, _), do: false

  defp map_cas_result(:ok, gen), do: {:ok, gen}
  defp map_cas_result(:conflict, _gen), do: :conflict
  defp map_cas_result({:error, error}, _gen), do: {:error, error}

  # Touch-update only succeeds while (generation, pub) still match — concurrent bump loses.
  defp cas_confirm_same_host(room_id, expected_gen, encoded) do
    sql = """
    UPDATE rooms
    SET updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND host_generation = ?
      AND attested_host_pub = ?
    """

    case World.Repo.query(sql, [room_id, expected_gen, encoded]) do
      {:ok, %{num_rows: 1}} -> :ok
      {:ok, %{num_rows: 0}} -> :conflict
      {:error, error} -> {:error, error}
    end
  end

  defp cas_bump_host(room_id, expected_gen, expected_pub, next_gen, new_pub) do
    {sql, params} =
      if is_nil(expected_pub) do
        {"""
         UPDATE rooms
         SET host_generation = ?, attested_host_pub = ?, updated_at = CURRENT_TIMESTAMP
         WHERE room_id = ?
           AND host_generation = ?
           AND attested_host_pub IS NULL
         """, [next_gen, new_pub, room_id, expected_gen]}
      else
        {"""
         UPDATE rooms
         SET host_generation = ?, attested_host_pub = ?, updated_at = CURRENT_TIMESTAMP
         WHERE room_id = ?
           AND host_generation = ?
           AND attested_host_pub = ?
         """, [next_gen, new_pub, room_id, expected_gen, expected_pub]}
      end

    case World.Repo.query(sql, params) do
      {:ok, %{num_rows: 1}} -> :ok
      {:ok, %{num_rows: 0}} -> :conflict
      {:error, error} -> {:error, error}
    end
  end
end
