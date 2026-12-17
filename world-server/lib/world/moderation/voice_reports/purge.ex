defmodule World.Moderation.VoiceReports.Purge do
  @moduledoc """
  Retention sweeper and orphan-clip tombstone retry management for `World.Moderation.VoiceReports`
  (x0153).

  Guarantees: claims rows (`closed_at`) before deleting clip then row; keeps row on failed
  object delete; retries tombstones only when no open row owns the clip key.
  Non-guarantees: report intake verification or operator read audit.

  Internal implementation unit for `World.Moderation.VoiceReports`; external callers should
  use `World.Moderation.VoiceReports`.
  """

  require Logger

  alias World.Moderation.{ClipStore, VoiceReportConfig, VoiceReports}
  alias World.Repo

  @pending_grace_seconds 3_600
  @purge_batch 1_000

  @doc """
  Purge expired, closed, and stale `pending` reports, and retry orphan-clip tombstones.
  """
  @spec purge(DateTime.t()) ::
          {:ok,
           %{
             deleted: non_neg_integer(),
             failed: non_neg_integer(),
             orphans_deleted: non_neg_integer(),
             orphans_failed: non_neg_integer()
           }}
          | {:error, :storage_error}
  def purge(%DateTime{} = now \\ DateTime.utc_now()) do
    with {:ok, cases} <- purge_cases(now),
         {:ok, orphans} <- sweep_tombstones(now) do
      {:ok, Map.merge(cases, orphans)}
    end
  end

  defp purge_cases(now) do
    retention_cutoff =
      VoiceReports.format_dt(
        DateTime.add(now, -VoiceReportConfig.retention_days() * 86_400, :second)
      )

    pending_cutoff = VoiceReports.format_dt(DateTime.add(now, -@pending_grace_seconds, :second))

    sql =
      "SELECT report_id, clip_key, status, closed_at, created_at FROM voice_reports " <>
        "WHERE closed_at IS NOT NULL OR created_at < ? OR (status = 'pending' AND created_at < ?) " <>
        "ORDER BY id LIMIT #{@purge_batch}"

    case Repo.query(sql, [retention_cutoff, pending_cutoff]) do
      {:ok, %{rows: rows}} ->
        results =
          for [id, key, status, closed_at, created_at] <- rows,
              claim_for_purge(id, status, closed_at, created_at < retention_cutoff, now) == :ok,
              do: VoiceReports.delete_report(id, key)

        {:ok,
         %{deleted: Enum.count(results, &(&1 == :ok)), failed: Enum.count(results, &(&1 != :ok))}}

      {:error, _} ->
        {:error, :storage_error}
    end
  rescue
    _ -> {:error, :storage_error}
  end

  # Closed or expired rows: mark closed (keeping an earlier `closed_at`). A row that is only a
  # stale `pending`: claim it only while it is still `pending` and open.
  defp claim_for_purge(id, _status, closed_at, expired?, now)
       when is_binary(closed_at) or expired? do
    case VoiceReports.exec(
           "UPDATE voice_reports SET closed_at = COALESCE(closed_at, ?) WHERE report_id = ?",
           [
             VoiceReports.format_dt(now),
             id
           ]
         ) do
      {:ok, _} -> :ok
      {:error, _} -> :skip
    end
  end

  defp claim_for_purge(id, "pending", nil, _expired?, now) do
    sql =
      "UPDATE voice_reports SET closed_at = ? " <>
        "WHERE report_id = ? AND status = 'pending' AND closed_at IS NULL"

    case Repo.query(sql, [VoiceReports.format_dt(now), id]) do
      {:ok, %{num_rows: 1}} -> :ok
      _ -> :skip
    end
  end

  defp claim_for_purge(_id, _status, _closed_at, _expired?, _now), do: :skip

  # -- orphan-object tombstones -----------------------------------------------------------

  # Retry the object delete of every tombstone until it succeeds. An object key embeds a fresh
  # report UUID, so no *other* report can ever write the same key: deleting a tombstoned key is
  # always safe. An absent object is `:ok` (idempotent), which also finishes a tombstone whose
  # delete had in fact gone through. Least recently attempted first, so a run of keys that keep
  # failing cannot starve the rest of the batch.
  defp sweep_tombstones(now) do
    sql =
      "SELECT clip_key, revision FROM voice_report_clip_tombstones " <>
        "ORDER BY COALESCE(last_attempt_at, ''), id LIMIT #{@purge_batch}"

    case Repo.query(sql, []) do
      {:ok, %{rows: rows}} ->
        results = for [key, revision] <- rows, do: retry_tombstone(key, revision, now)

        {:ok,
         %{
           orphans_deleted: Enum.count(results, &(&1 == :ok)),
           # `:skipped_owned` is neither success nor failure — an open row still needs the clip.
           orphans_failed: Enum.count(results, &match?({:error, _}, &1))
         }}

      {:error, _} ->
        {:error, :storage_error}
    end
  rescue
    _ -> {:error, :storage_error}
  end

  # The tombstone is removed only while its `revision` is the one read before the object delete.
  # A concurrent identical retry of a `pending` case can write the same key again and tombstone it
  # again (revision bumped) after our delete: that newer delete obligation must survive.
  # An open `voice_reports` row (`closed_at IS NULL`) still owns the object: skip so a live
  # `put_pending` marker never deletes a clip the case still needs.
  defp retry_tombstone(key, revision, now) do
    if open_clip_owner?(key) do
      # Rotate owned markers off the front of `ORDER BY COALESCE(last_attempt_at, '')`
      # so a stuck `put_pending` cannot starve real orphans for the whole `@purge_batch`.
      # Bound by `revision` so a concurrent re-tombstone (NULL last_attempt_at) is not pushed back.
      _ =
        VoiceReports.exec(
          "UPDATE voice_report_clip_tombstones SET last_attempt_at = ? " <>
            "WHERE clip_key = ? AND revision = ?",
          [VoiceReports.format_dt(now), key, revision]
        )

      :skipped_owned
    else
      with :ok <- ClipStore.delete(key),
           :ok <- remove_tombstone(key, revision) do
        :ok
      else
        {:error, :tombstone_superseded} ->
          # A newer obligation (not yet attempted by any sweep) replaced the one we read: leave its
          # attempt metadata alone so it keeps its place at the front of the next sweep.
          {:error, :tombstone_superseded}

        {:error, reason} ->
          Logger.warning("voice report orphan object delete deferred: #{inspect(reason)}")

          _ =
            VoiceReports.exec(
              "UPDATE voice_report_clip_tombstones SET attempts = attempts + 1, " <>
                "last_attempt_at = ? WHERE clip_key = ? AND revision = ?",
              [VoiceReports.format_dt(now), key, revision]
            )

          {:error, reason}
      end
    end
  end

  # Fail-closed: any storage / unexpected result means "treat as owned" so a live clip is never
  # deleted while we cannot prove there is no open row.
  defp open_clip_owner?(key) do
    sql = "SELECT 1 FROM voice_reports WHERE clip_key = ? AND closed_at IS NULL LIMIT 1"

    case Repo.query(sql, [key]) do
      {:ok, %{rows: [_]}} -> true
      {:ok, %{rows: []}} -> false
      _ -> true
    end
  rescue
    _ -> true
  end

  defp remove_tombstone(key, revision) do
    sql = "DELETE FROM voice_report_clip_tombstones WHERE clip_key = ? AND revision = ?"

    case Repo.query(sql, [key, revision]) do
      {:ok, %{num_rows: 1}} -> :ok
      {:ok, _} -> {:error, :tombstone_superseded}
      {:error, _} -> {:error, :storage_error}
    end
  rescue
    _ -> {:error, :storage_error}
  end

  # Delete an object that has no row driving a purge any more. If that fails, bump / persist a
  # tombstone so `purge/1` keeps retrying; losing the object silently is never an option.
  # A successful delete also clears any pre-PUT `put_pending` marker.
  @doc false
  def discard_orphan_object(key, reason) do
    case ClipStore.delete(key) do
      :ok ->
        _ = clear_tombstone(key)
        :ok

      {:error, delete_error} ->
        Logger.warning("voice report orphan object delete failed: #{inspect(delete_error)}")
        record_tombstone(key, reason)
    end
  end

  @doc false
  def record_tombstone(key, reason) do
    sql =
      "INSERT INTO voice_report_clip_tombstones (clip_key, reason, attempts, created_at) " <>
        "VALUES (?, ?, 1, ?) ON CONFLICT (clip_key) DO UPDATE SET revision = revision + 1, " <>
        "reason = excluded.reason, last_attempt_at = NULL"

    case VoiceReports.exec(sql, [key, reason, VoiceReports.format_dt(DateTime.utc_now())]) do
      {:ok, _} ->
        :ok

      {:error, _} ->
        Logger.error("voice report orphan object tombstone not written: #{key}")
        {:error, :storage_error}
    end
  end

  # Best-effort: a successful accept (or concurrent identical accept) owns the object, so the
  # pre-PUT `put_pending` marker must not drive a later sweep delete while the row is open.
  # Failure is safe — `retry_tombstone/3` skips keys with an open owner.
  @doc false
  def clear_tombstone(key) do
    case VoiceReports.exec("DELETE FROM voice_report_clip_tombstones WHERE clip_key = ?", [key]) do
      {:ok, _} -> :ok
      {:error, _} -> {:error, :storage_error}
    end
  end
end
