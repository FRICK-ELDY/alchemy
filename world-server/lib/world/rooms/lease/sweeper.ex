defmodule World.Rooms.Lease.Sweeper do
  @moduledoc """
  Durable sweeper for expired host leases, claimed-dormant host claims, and handover candidates.

  Guarantees:
  - Sweeps lease-expired active sessions to dormant, clears expired claimed-dormant host claims,
    and clears expired handover candidates (durable counterpart to `lease_view` projection).
  - Fails closed when overlay clear would exceed the revision stride headroom and reports
    blocked room counts in the returned `{ok_count, err_count}` tuple.
  - Preserves unexpired handover candidates even when an active host lease expires (#445).

  Non-guarantees: handover nomination/accept, manual takeover, or live heartbeat renewal.

  Internal implementation unit for `World.Rooms.Lease`; external callers should use
  `World.Rooms` or `World.Rooms.Lease`.
  """

  require Logger

  import World.Rooms.Internal,
    only: [
      cleared_overlay_sql: 0,
      overlay_clear_headroom_sql: 0,
      storage_error: 2
    ]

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
end
