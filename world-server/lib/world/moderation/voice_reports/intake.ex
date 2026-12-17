defmodule World.Moderation.VoiceReports.Intake do
  @moduledoc """
  Voice-report submission, verification, idempotent insert, clip storage, and accept flip
  for `World.Moderation.VoiceReports` (x0153).

  Guarantees: verify-before-persist, pre-PUT tombstone recording, idempotent
  `(reporter_sub, request_id)` race resolution, and fail-closed accept flip.
  Non-guarantees: retention purge sweeps or operator clip reads.

  Internal implementation unit for `World.Moderation.VoiceReports`; external callers should
  use `World.Moderation.VoiceReports`.
  """

  require Logger

  alias World.Moderation.{
    ClipStore,
    VoiceReportIntake,
    VoiceReportPort,
    VoiceReports,
    VoiceReportVerifier
  }

  alias World.Moderation.VoiceReports.Purge
  alias World.Repo

  @doc """
  Receive one report.

  `attrs`: `:reporter_sub`, `:request_id`, `:room_id`, `:target_sub`, `:reason` (validated by the
  caller), `:body` (raw `VoiceReportClip` bytes; `""` = report without audio).
  Returns the public case view map.
  """
  @spec submit(map()) :: {:ok, map()} | {:error, VoiceReports.submit_error()}
  def submit(%{body: body} = attrs) when is_binary(body) do
    fingerprint = fingerprint(attrs)

    case VoiceReports.lookup_by_request(attrs.reporter_sub, attrs.request_id) do
      {:ok, nil} -> create(attrs, fingerprint)
      {:ok, row} -> resolve_existing(row, fingerprint, body)
      {:error, _} -> {:error, :storage_error}
    end
  end

  defp create(attrs, fingerprint) do
    with {:ok, shared} <-
           VoiceReportVerifier.check_shared_issuance(
             attrs.room_id,
             attrs.reporter_sub,
             attrs.target_sub
           ),
         {:ok, clip} <- verify_body(attrs, shared) do
      insert_case(attrs, fingerprint, shared.snapshots, clip)
    end
  end

  defp verify_body(%{body: ""}, _shared), do: {:ok, nil}

  defp verify_body(%{body: body} = attrs, shared) do
    with {:ok, reply} <- intake(body),
         {:ok, parsed} <- parse_reply(reply),
         {:ok, summary} <-
           VoiceReportVerifier.verify_clip(parsed, %{
             room_id: attrs.room_id,
             reporter: attrs.reporter_sub,
             target: attrs.target_sub,
             shared: shared
           }) do
      {:ok, Map.merge(summary, %{clip_blake3: parsed.clip_blake3, clip_bytes: byte_size(body)})}
    end
  end

  defp intake(body) do
    case VoiceReportPort.intake(body) do
      {:ok, reply} -> {:ok, reply}
      {:error, {:rejected, code}} -> {:error, {:clip_rejected, code}}
      {:error, _} -> {:error, :intake_unavailable}
    end
  end

  defp parse_reply(reply) do
    case VoiceReportIntake.parse(reply) do
      {:ok, parsed} -> {:ok, parsed}
      {:error, :bad_reply} -> {:error, :intake_unavailable}
    end
  end

  defp insert_case(attrs, fingerprint, shared, clip) do
    report_id = VoiceReports.uuid4()
    now = DateTime.utc_now()

    attribution =
      (shared ++ if(clip, do: clip.attribution, else: [])) |> Enum.uniq_by(& &1.room_jti)

    status = if clip, do: "pending", else: "accepted"
    key = if clip, do: ClipStore.key_for(report_id)

    params =
      [
        report_id,
        attrs.request_id,
        attrs.reporter_sub,
        attrs.target_sub,
        attrs.room_id,
        attrs.reason,
        status,
        fingerprint,
        key
      ] ++
        clip_params(clip) ++
        [integrity_label(clip), Jason.encode!(attribution), VoiceReports.format_dt(now)]

    sql =
      "INSERT INTO voice_reports (report_id, request_id, reporter_sub, target_sub, room_id, " <>
        "reason, status, request_fingerprint, clip_key, clip_blake3, clip_bytes, frame_count, " <>
        "window_start_ms, window_end_ms, missing_frames, dtx_silent_ticks, checkpoints_total, " <>
        "checkpoints_verified, checkpoints_incomplete, verified_frames, integrity, attribution, " <>
        "created_at) VALUES (#{Enum.map_join(1..23, ", ", fn _ -> "?" end)})"

    case Repo.query(sql, params) do
      {:ok, %{num_rows: 1}} ->
        finish_insert(report_id, key, attrs.body, clip)

      {:error, error} ->
        if unique_violation?(error) do
          # Concurrent identical retry won the insert: resolve against the winner.
          resolve_race(attrs, fingerprint)
        else
          Logger.error("voice report insert failed: #{VoiceReports.error_message(error)}")
          {:error, :storage_error}
        end

      _ ->
        {:error, :storage_error}
    end
  rescue
    error ->
      Logger.error("voice report insert failed: #{Exception.message(error)}")
      {:error, :storage_error}
  end

  defp clip_params(nil), do: List.duplicate(nil, 11)

  defp clip_params(clip) do
    [
      clip.clip_blake3,
      clip.clip_bytes,
      clip.frame_count,
      clip.window_start_ms,
      clip.window_end_ms,
      clip.missing_frames,
      clip.dtx_silent_ticks,
      clip.checkpoints_total,
      clip.checkpoints_verified,
      clip.checkpoints_incomplete,
      clip.verified_frames
    ]
  end

  defp integrity_label(nil), do: "none"
  defp integrity_label(%{integrity: integrity}), do: Atom.to_string(integrity)

  defp finish_insert(report_id, _key, _body, nil), do: VoiceReports.respond(report_id)
  defp finish_insert(report_id, key, body, _clip), do: store_and_accept(report_id, key, body)

  defp resolve_race(attrs, fingerprint) do
    case VoiceReports.lookup_by_request(attrs.reporter_sub, attrs.request_id) do
      {:ok, nil} -> {:error, :storage_error}
      {:ok, row} -> resolve_existing(row, fingerprint, attrs.body)
      {:error, _} -> {:error, :storage_error}
    end
  end

  # A case an operator already closed is being deleted: a retry must never resurrect it.
  defp resolve_existing(%{closed_at: closed_at}, _fingerprint, _body) when is_binary(closed_at),
    do: {:error, :report_closed}

  defp resolve_existing(%{request_fingerprint: fp} = row, fp, body) do
    case row do
      %{status: "accepted"} ->
        # A prior accept may have left a `put_pending` marker if `clear_tombstone` failed.
        case row do
          %{clip_key: key} when is_binary(key) -> _ = Purge.clear_tombstone(key)
          _ -> :ok
        end

        {:ok, VoiceReports.view(row)}

      %{status: "pending", clip_key: key} when is_binary(key) ->
        store_and_accept(row.report_id, key, body)

      _ ->
        {:error, :storage_error}
    end
  end

  defp resolve_existing(_row, _fingerprint, _body), do: {:error, :request_id_conflict}

  # The row is `pending`. Record a delete obligation **before** the object write, then PUT, then
  # flip to `accepted`. Pre-recording means a later accept / DB outage cannot leave an object
  # with no purge path; refuse the PUT when that obligation cannot be persisted.
  defp store_and_accept(report_id, key, body) do
    case Purge.record_tombstone(key, "put_pending") do
      :ok ->
        case ClipStore.put(key, body) do
          :ok ->
            accept(report_id, key)

          {:error, reason} ->
            _ = Purge.clear_tombstone(key)
            Logger.error("voice report clip store failed: #{inspect(reason)}")
            {:error, :clip_store_unavailable}
        end

      {:error, _} ->
        Logger.error("voice report put_pending tombstone not written: #{key}")
        {:error, :storage_error}
    end
  end

  # Flip `pending` → `accepted` only for a row that is still open. When no row was updated the
  # case was purged / closed (or a concurrent identical retry already accepted it) while the
  # object was being written: an accepted-and-open row is a plain success, anything else must
  # not leave the object behind (no orphan) and is never reported as accepted.
  defp accept(report_id, key) do
    sql =
      "UPDATE voice_reports SET status = 'accepted' " <>
        "WHERE report_id = ? AND status = 'pending' AND closed_at IS NULL"

    case Repo.query(sql, [report_id]) do
      {:ok, %{num_rows: 1}} ->
        _ = Purge.clear_tombstone(key)
        VoiceReports.respond(report_id)

      {:ok, _} ->
        settle_lost_flip(report_id, key)

      {:error, _} ->
        # Pre-PUT tombstone remains; sweep deletes once no open row owns the key.
        log_unsettled_object(report_id, key)
        {:error, :storage_error}
    end
  rescue
    _ ->
      log_unsettled_object(report_id, key)
      {:error, :storage_error}
  end

  # Accept flip / row lookup failed after the object was made durable. A `put_pending` tombstone
  # was recorded before the PUT, so `purge/1` can still reclaim the object once no open row owns
  # the key. The error trail names the key for operators while that catch-up is pending.
  defp log_unsettled_object(report_id, key) do
    Logger.error(
      "voice report accept could not be settled after object write: report_id=#{report_id} key=#{key} (put_pending tombstone retained for sweep)"
    )
  end

  defp settle_lost_flip(report_id, key) do
    case VoiceReports.get(report_id) do
      {:ok, %{status: "accepted", closed_at: nil} = row} ->
        _ = Purge.clear_tombstone(key)
        {:ok, VoiceReports.view(row)}

      {:ok, nil} ->
        # Purged mid-flight: the object just written has no row any more, so no purge would ever
        # find it. A failed delete is tombstoned (retried by `purge/1`); the pre-PUT marker is
        # bumped to `row_gone` so the sweep reason stays accurate.
        _ = Purge.discard_orphan_object(key, "row_gone")
        {:error, :storage_error}

      {:ok, %{closed_at: closed_at}} when is_binary(closed_at) ->
        # Closed (or claimed by a purge) mid-flight: a closed case must not keep an object. Delete
        # it here too, since the closer's own delete may already have run before this put. The
        # row may be deleted before our delete succeeds, so a failure is tombstoned as well.
        _ = Purge.discard_orphan_object(key, "closed_mid_flight")
        {:error, :report_closed}

      _ ->
        log_unsettled_object(report_id, key)
        {:error, :storage_error}
    end
  end

  defp fingerprint(%{room_id: room, target_sub: target, reason: reason, body: body}) do
    :sha256
    |> :crypto.hash([room, 0, target, 0, reason, 0, body])
    |> Base.encode16(case: :lower)
  end

  defp unique_violation?(%{message: message}) when is_binary(message),
    do: String.contains?(message, "UNIQUE constraint failed")

  defp unique_violation?(_), do: false
end
