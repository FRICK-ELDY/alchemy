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
  - **Orphan objects are retried until gone.** Clip PUT is preceded by a `put_pending` tombstone
    (`voice_report_clip_tombstones`: object key, coarse reason, attempt count, timestamps; no
    audio, no identity). If the DB is unavailable for that pre-record, the object is **never**
    written. When an accept loses its race (row purged or closed mid-flight) the same table is
    bumped (`row_gone` / `closed_mid_flight`) if an immediate delete fails. Every `purge/1` sweep
    retries object deletes for tombstones that have **no open owning row** (`closed_at IS NULL`)
    until the delete succeeds, then removes the tombstone. The tombstone is keyed by object key,
    so it survives the row. A successful accept clears the tombstone (best-effort); while an open
    row still owns the key the sweep skips so a live clip is never deleted by a stale
    `put_pending` marker.
  - **Controlled reads.** `fetch_clip/2` (internal only; no HTTP route) writes the access-audit
    row (`operator`, `report_id`, time) **before** returning bytes and fails closed if it cannot.

  ## Non-guarantees

  Presence / hearing / speaking, verifier-blind confidentiality (the verifier reads the clip: not
  E2EE), access-audit retention (rows are kept; no purge in this slice), cross-node
  coordination (SQLite, single writer), recovery after purge, idempotency **after deletion**
  (a clip tombstone only schedules an object delete; it is not an idempotency record: once a case
  is closed / expired and deleted, the same `request_id` is simply a new report), and refusing a
  clip write when the pre-PUT tombstone itself cannot be persisted (caller sees `:storage_error`;
  no object is created). Accept-flip DB errors after a durable PUT leave the pre-recorded
  tombstone for the sweep once no open row owns the key.

  ## Submodules

  - `World.Moderation.VoiceReports.Intake` — submission verification, idempotent insert, clip PUT, and accept flip
  - `World.Moderation.VoiceReports.Purge` — retention sweeper and orphan-clip tombstone retries
  """

  require Logger

  alias World.Moderation.{ClipStore, VoiceReportConfig}
  alias World.Moderation.VoiceReports.{Intake, Purge}
  alias World.Repo

  @reasons ~w(grooming_minor extortion_crime harassment nsfw_in_all_ages)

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

  @doc "Submit a voice report (verify-first, idempotent). See `World.Moderation.VoiceReports.Intake.submit/1`."
  @spec submit(map()) :: {:ok, map()} | {:error, submit_error()}
  defdelegate submit(attrs), to: Intake

  @doc "Purge expired, closed, and stale-pending reports plus orphan tombstones. See `World.Moderation.VoiceReports.Purge.purge/1`."
  @spec purge(DateTime.t()) ::
          {:ok,
           %{
             deleted: non_neg_integer(),
             failed: non_neg_integer(),
             orphans_deleted: non_neg_integer(),
             orphans_failed: non_neg_integer()
           }}
          | {:error, :storage_error}
  defdelegate purge(now \\ DateTime.utc_now()), to: Purge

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

  # Only an `accepted` row is ever returned as a success.
  @doc false
  def respond(report_id) do
    case get(report_id) do
      {:ok, %{status: "accepted"} = row} -> {:ok, view(row)}
      _ -> {:error, :storage_error}
    end
  end

  @doc false
  def view(row) do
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

  @doc false
  def delete_report(report_id, clip_key) do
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

  @doc false
  def lookup_by_request(reporter_sub, request_id) do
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

  @doc false
  def exec(sql, params) do
    case Repo.query(sql, params) do
      {:ok, _} = ok -> ok
      {:error, _} -> {:error, :storage_error}
    end
  rescue
    _ -> {:error, :storage_error}
  end

  @doc false
  def error_message(%{message: message}) when is_binary(message), do: message
  def error_message(other) when is_exception(other), do: Exception.message(other)
  def error_message(_), do: "unknown"

  # UTC, second precision, `...Z` (same shape as `ConnectionAuditLog`).
  @doc false
  def format_dt(%DateTime{} = dt) do
    dt |> DateTime.to_unix() |> DateTime.from_unix!() |> DateTime.to_iso8601()
  end

  defp uuid?(id) when is_binary(id),
    do: Regex.match?(~r/\A[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\z/, id)

  defp uuid?(_), do: false

  @doc false
  def uuid4 do
    <<a::32, b::16, c::16, d::16, e::48>> = :crypto.strong_rand_bytes(16)
    c = Bitwise.bor(Bitwise.band(c, 0x0FFF), 0x4000)
    d = Bitwise.bor(Bitwise.band(d, 0x3FFF), 0x8000)

    :io_lib.format("~8.16.0b-~4.16.0b-~4.16.0b-~4.16.0b-~12.16.0b", [a, b, c, d, e])
    |> IO.iodata_to_binary()
  end
end
