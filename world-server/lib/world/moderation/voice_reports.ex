defmodule World.Moderation.VoiceReports do
  @moduledoc """
  x0153: voice-report cases (`voice_reports`), quarantine storage and operator access audit.

  ## Guarantees

  - **Verify first, persist after.** `submit/1` stores nothing for a refused report
    (`World.Moderation.VoiceReportVerifier` + `World.Moderation.VoiceReportPort` run before the
    first write). A report without audio never creates an object.
  - **Accepted means durable.** A report with a clip is inserted `pending`, the clip is `put` into
    `World.Moderation.ClipStore`, and only then flipped to `accepted`. A partial failure
    (DB insert ok / store failed, or store ok / flip failed) is **never** reported as accepted:
    the caller gets an error, the row stays `pending`, a retry with the same `request_id` and the
    same content resumes it, and `purge/1` reclaims a `pending` row (and its object) after
    one hour.
  - **Idempotent.** `(reporter_sub, request_id)` is unique. Same content → the same result
    (accepted case returned as-is, pending case resumed); different content → `:request_id_conflict`.
    A retry never creates a second case **while the case exists**; a case closed by an operator
    answers `:report_closed` (never resurrected) until it is deleted. Purge claims a row
    (`closed_at`) before deleting it, so it cannot race a late accept.
  - **Metadata only in the DB.** Object key, `clip_blake3`, counts, declared window, gap
    statistics and an attribution snapshot (`ConnectionAuditLog.report_snapshot/1`: no IP / port /
    fingerprint). Never audio bytes.
  - **Retention.** `purge/1` deletes clip then row for: reports older than
    `:voice_report_retention_days` (default 180), closed reports, and stale `pending` rows. A
    failed object delete keeps the row so the next sweep retries (no orphan, no silent loss).
  - **Controlled reads.** `fetch_clip/2` (internal only; no HTTP route) writes the access-audit
    row (`operator`, `report_id`, time) **before** returning bytes and fails closed if it cannot.

  ## Non-guarantees

  Presence / hearing / speaking, verifier-blind confidentiality (the verifier reads the clip: not
  E2EE), access-audit retention (rows are kept; no purge in this slice), cross-node
  coordination (SQLite, single writer), recovery after purge, and idempotency **after deletion**
  (no tombstone is kept: once a case is closed / expired and deleted, the same `request_id` is
  simply a new report).
  """

  require Logger

  alias World.Moderation.{
    ClipStore,
    VoiceReportConfig,
    VoiceReportIntake,
    VoiceReportPort,
    VoiceReportVerifier
  }

  alias World.Repo

  @reasons ~w(grooming_minor extortion_crime harassment nsfw_in_all_ages)
  @pending_grace_seconds 3_600
  @purge_batch 1_000

  @columns ~w(report_id request_id reporter_sub target_sub room_id reason status
              request_fingerprint clip_key clip_blake3 clip_bytes frame_count window_start_ms
              window_end_ms missing_frames dtx_silent_ticks checkpoints_total
              checkpoints_verified checkpoints_incomplete verified_frames integrity
              created_at closed_at)

  @column_atoms Enum.map(@columns, &String.to_atom/1)

  @type submit_error ::
          :request_id_conflict
          | :no_shared_issuance
          | :intake_unavailable
          | :clip_store_unavailable
          | :storage_error
          | {:clip_rejected, String.t()}
          | atom()

  @doc "Accepted `reason` values."
  @spec reasons() :: [String.t()]
  def reasons, do: @reasons

  @doc """
  Receive one report.

  `attrs`: `:reporter_sub`, `:request_id`, `:room_id`, `:target_sub`, `:reason` (validated by the
  caller), `:body` (raw `VoiceReportClip` bytes; `""` = report without audio).
  Returns the public case view (`t:view/0`).
  """
  @spec submit(map()) :: {:ok, map()} | {:error, submit_error()}
  def submit(%{body: body} = attrs) when is_binary(body) do
    fingerprint = fingerprint(attrs)

    case lookup_by_request(attrs.reporter_sub, attrs.request_id) do
      {:ok, nil} -> create(attrs, fingerprint)
      {:ok, row} -> resolve_existing(row, fingerprint, body)
      {:error, _} -> {:error, :storage_error}
    end
  end

  @doc "Row view (internal / tests); `nil` when absent."
  @spec get(String.t()) :: {:ok, map() | nil} | {:error, :storage_error}
  def get(report_id) when is_binary(report_id) do
    select_one("SELECT #{Enum.join(@columns, ", ")} FROM voice_reports WHERE report_id = ?", [
      report_id
    ])
  end

  @doc """
  Operator read of the stored clip. Writes the access-audit row first; any failure to do so
  refuses the read. Not reachable over HTTP.
  """
  @spec fetch_clip(String.t(), String.t()) ::
          {:ok, binary(), map()}
          | {:error, :not_found | :invalid_operator | :audit_failed | :no_clip | term()}
  def fetch_clip(report_id, operator) do
    with :ok <- valid_operator(operator),
         {:ok, row} <- fetch_row(report_id),
         {:ok, key} <- readable(row),
         :ok <- log_access(report_id, operator, "fetch"),
         {:ok, bytes} <- ClipStore.get(key) do
      {:ok, bytes, view(row)}
    end
  end

  # Only an open, accepted, in-retention case is readable: a closed case (delete pending) or one
  # past retention (purge not run yet) behaves as already gone.
  defp readable(%{status: "accepted", closed_at: nil, clip_key: key, created_at: created_at}) do
    cutoff =
      format_dt(
        DateTime.add(DateTime.utc_now(), -VoiceReportConfig.retention_days() * 86_400, :second)
      )

    cond do
      created_at < cutoff -> {:error, :not_found}
      is_binary(key) -> {:ok, key}
      true -> {:error, :no_clip}
    end
  end

  defp readable(_row), do: {:error, :not_found}

  @doc """
  Close a case: records the access-audit row, marks `closed_at`, then deletes clip and row.
  `{:ok, :deleted}` or `{:ok, :pending_delete}` (object delete failed; the purge sweep retries).
  """
  @spec close(String.t(), String.t()) ::
          {:ok, :deleted | :pending_delete}
          | {:error, :not_found | :invalid_operator | :audit_failed}
  def close(report_id, operator) do
    with :ok <- valid_operator(operator),
         {:ok, row} <- fetch_row(report_id),
         :ok <- log_access(report_id, operator, "close"),
         {:ok, _} <-
           exec(
             "UPDATE voice_reports SET closed_at = ? WHERE report_id = ? AND closed_at IS NULL",
             [
               format_dt(DateTime.utc_now()),
               report_id
             ]
           ) do
      case delete_report(report_id, row.clip_key) do
        :ok -> {:ok, :deleted}
        {:error, _} -> {:ok, :pending_delete}
      end
    else
      {:error, _} = err -> err
    end
  end

  @doc """
  Delete expired / closed / stale-pending cases (clip first, then row). Returns counts; a failed
  object delete leaves the (closed) row for the next sweep.

  Every candidate is **claimed first** (`closed_at` set atomically): from then on a concurrent
  retry of the same `request_id` can no longer flip the row to `accepted` (it gets
  `:report_closed` and removes the object it just wrote), so a purge never races a late accept
  into "accepted but gone" or an object without a row. A stale `pending` row that was accepted
  between the scan and the claim is left alone.
  """
  @spec purge(DateTime.t()) ::
          {:ok, %{deleted: non_neg_integer(), failed: non_neg_integer()}}
          | {:error, :storage_error}
  def purge(%DateTime{} = now \\ DateTime.utc_now()) do
    retention_cutoff =
      format_dt(DateTime.add(now, -VoiceReportConfig.retention_days() * 86_400, :second))

    pending_cutoff = format_dt(DateTime.add(now, -@pending_grace_seconds, :second))

    sql =
      "SELECT report_id, clip_key, status, closed_at, created_at FROM voice_reports " <>
        "WHERE closed_at IS NOT NULL OR created_at < ? OR (status = 'pending' AND created_at < ?) " <>
        "ORDER BY id LIMIT #{@purge_batch}"

    case Repo.query(sql, [retention_cutoff, pending_cutoff]) do
      {:ok, %{rows: rows}} ->
        results =
          for [id, key, status, closed_at, created_at] <- rows,
              claim_for_purge(id, status, closed_at, created_at < retention_cutoff, now) == :ok,
              do: delete_report(id, key)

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
    case exec("UPDATE voice_reports SET closed_at = COALESCE(closed_at, ?) WHERE report_id = ?", [
           format_dt(now),
           id
         ]) do
      {:ok, _} -> :ok
      {:error, _} -> :skip
    end
  end

  defp claim_for_purge(id, "pending", nil, _expired?, now) do
    sql =
      "UPDATE voice_reports SET closed_at = ? " <>
        "WHERE report_id = ? AND status = 'pending' AND closed_at IS NULL"

    case Repo.query(sql, [format_dt(now), id]) do
      {:ok, %{num_rows: 1}} -> :ok
      _ -> :skip
    end
  end

  defp claim_for_purge(_id, _status, _closed_at, _expired?, _now), do: :skip
  # -- submit ---------------------------------------------------------------------------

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
    report_id = uuid4()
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
        clip_params(clip) ++ [integrity_label(clip), Jason.encode!(attribution), format_dt(now)]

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
          Logger.error("voice report insert failed: #{error_message(error)}")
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

  defp finish_insert(report_id, _key, _body, nil), do: respond(report_id)
  defp finish_insert(report_id, key, body, _clip), do: store_and_accept(report_id, key, body)

  defp resolve_race(attrs, fingerprint) do
    case lookup_by_request(attrs.reporter_sub, attrs.request_id) do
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
        {:ok, view(row)}

      %{status: "pending", clip_key: key} when is_binary(key) ->
        store_and_accept(row.report_id, key, body)

      _ ->
        {:error, :storage_error}
    end
  end

  defp resolve_existing(_row, _fingerprint, _body), do: {:error, :request_id_conflict}

  # The row is `pending`; make the object durable, then flip to `accepted`.
  defp store_and_accept(report_id, key, body) do
    case ClipStore.put(key, body) do
      :ok ->
        accept(report_id, key)

      {:error, reason} ->
        Logger.error("voice report clip store failed: #{inspect(reason)}")
        {:error, :clip_store_unavailable}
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
        respond(report_id)

      {:ok, _} ->
        settle_lost_flip(report_id, key)

      {:error, _} ->
        {:error, :storage_error}
    end
  rescue
    _ -> {:error, :storage_error}
  end

  defp settle_lost_flip(report_id, key) do
    case get(report_id) do
      {:ok, %{status: "accepted", closed_at: nil} = row} ->
        {:ok, view(row)}

      {:ok, nil} ->
        # Purged mid-flight: the object just written has no row any more.
        _ = ClipStore.delete(key)
        {:error, :storage_error}

      {:ok, %{closed_at: closed_at}} when is_binary(closed_at) ->
        # Closed (or claimed by a purge) mid-flight: a closed case must not keep an object. Delete
        # it here too, since the closer's own delete may already have run before this put.
        _ = ClipStore.delete(key)
        {:error, :report_closed}

      _ ->
        {:error, :storage_error}
    end
  end

  # Only an `accepted` row is ever returned as a success.
  defp respond(report_id) do
    case get(report_id) do
      {:ok, %{status: "accepted"} = row} -> {:ok, view(row)}
      _ -> {:error, :storage_error}
    end
  end

  defp view(row) do
    row
    |> Map.take([
      :report_id,
      :request_id,
      :status,
      :integrity,
      :clip_blake3,
      :clip_bytes,
      :frame_count,
      :window_start_ms,
      :window_end_ms,
      :missing_frames,
      :dtx_silent_ticks,
      :checkpoints_total,
      :checkpoints_verified,
      :checkpoints_incomplete,
      :verified_frames,
      :created_at
    ])
    |> Map.put(:has_clip, is_binary(row.clip_key))
  end

  defp fingerprint(%{room_id: room, target_sub: target, reason: reason, body: body}) do
    :sha256
    |> :crypto.hash([room, 0, target, 0, reason, 0, body])
    |> Base.encode16(case: :lower)
  end

  # -- delete / audit -------------------------------------------------------------------

  defp delete_report(report_id, clip_key) do
    with :ok <- delete_clip(clip_key),
         {:ok, _} <- exec("DELETE FROM voice_reports WHERE report_id = ?", [report_id]) do
      :ok
    else
      {:error, reason} ->
        Logger.warning("voice report delete deferred: #{inspect(reason)}")
        {:error, reason}
    end
  end

  defp delete_clip(nil), do: :ok
  defp delete_clip(key), do: ClipStore.delete(key)

  defp valid_operator(op) when is_binary(op) do
    if op != "" and byte_size(op) <= 128 and String.printable?(op),
      do: :ok,
      else: {:error, :invalid_operator}
  end

  defp valid_operator(_), do: {:error, :invalid_operator}

  defp log_access(report_id, operator, action) do
    case exec(
           "INSERT INTO voice_report_access_logs (report_id, operator, action, accessed_at) VALUES (?, ?, ?, ?)",
           [report_id, operator, action, format_dt(DateTime.utc_now())]
         ) do
      {:ok, _} -> :ok
      {:error, _} -> {:error, :audit_failed}
    end
  end

  defp fetch_row(report_id) do
    if uuid?(report_id) do
      case get(report_id) do
        {:ok, nil} -> {:error, :not_found}
        {:ok, row} -> {:ok, row}
        {:error, _} = err -> err
      end
    else
      {:error, :not_found}
    end
  end

  # -- sql helpers ----------------------------------------------------------------------

  defp lookup_by_request(reporter_sub, request_id) do
    select_one(
      "SELECT #{Enum.join(@columns, ", ")} FROM voice_reports WHERE reporter_sub = ? AND request_id = ?",
      [reporter_sub, request_id]
    )
  end

  defp select_one(sql, params) do
    case Repo.query(sql, params) do
      {:ok, %{rows: []}} ->
        {:ok, nil}

      {:ok, %{rows: [row | _]}} ->
        # Select lists are always `@columns` (fixed order), so zip with the fixed atoms.
        {:ok, @column_atoms |> Enum.zip(row) |> Map.new()}

      {:error, _} ->
        {:error, :storage_error}
    end
  rescue
    _ -> {:error, :storage_error}
  end

  defp exec(sql, params) do
    case Repo.query(sql, params) do
      {:ok, _} = ok -> ok
      {:error, _} -> {:error, :storage_error}
    end
  rescue
    _ -> {:error, :storage_error}
  end

  defp unique_violation?(%{message: message}) when is_binary(message),
    do: String.contains?(message, "UNIQUE constraint failed")

  defp unique_violation?(_), do: false

  defp error_message(%{message: message}) when is_binary(message), do: message
  defp error_message(other) when is_exception(other), do: Exception.message(other)
  defp error_message(_), do: "unknown"

  # UTC, second precision, `...Z` (same shape as `ConnectionAuditLog`).
  defp format_dt(%DateTime{} = dt) do
    dt |> DateTime.to_unix() |> DateTime.from_unix!() |> DateTime.to_iso8601()
  end

  defp uuid?(id) when is_binary(id),
    do: Regex.match?(~r/\A[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\z/, id)

  defp uuid?(_), do: false

  defp uuid4 do
    <<a::32, b::16, c::16, d::16, e::48>> = :crypto.strong_rand_bytes(16)
    c = Bitwise.bor(Bitwise.band(c, 0x0FFF), 0x4000)
    d = Bitwise.bor(Bitwise.band(d, 0x3FFF), 0x8000)

    :io_lib.format("~8.16.0b-~4.16.0b-~4.16.0b-~4.16.0b-~12.16.0b", [a, b, c, d, e])
    |> IO.iodata_to_binary()
  end
end
