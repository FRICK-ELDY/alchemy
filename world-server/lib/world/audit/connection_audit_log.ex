defmodule World.Audit.ConnectionAuditLog do
  @moduledoc """
  x014c: connection-metadata audit log written when a Room Token is issued.

  Guarantees:

  - A row stores **only** issuance metadata: `user_id`, `room_id`, `room_jti`,
    `session_pub_spk` (`cnf.spk`), `room_key_epoch`, `client_ip`, `client_port`,
    `content_rating`, `cert_fingerprint`, `allocated_at`, `expires_at`. No voice / chat
    payload, `room_key`, raw JWT or private key ever reaches this module (the `record/1`
    field list is closed; extra keys are dropped).
  - `record/1` returns `:ok` only after the row is persisted; the caller must not return
    credentials on `{:error, :audit_log_failed}`.
  - Every issuance is its own row (a re-issue that changes `session_pub_spk` / epoch is
    never merged), and window queries return **all** overlapping rows.
  - Query functions (`list_issuances/4`, `list_issuances_for_key/4`) and `report_snapshot/1`
    expose **attribution fields only** (no IP / port / certificate fingerprint / rating).
    The remaining columns are reachable solely through `list_with_network_meta/4`.
  - `purge_older_than/2` deletes rows whose `allocated_at` is older than the retention
    (in bounded batches, so one purge never holds the SQLite writer for long).

  Non-guarantees: that the user actually joined, spoke or listened (issuance is not
  presence); packet-level evidence; restoration after purge; a strict single purger across
  nodes (SQLite, single writer per deployment); an exact client TCP port behind a reverse
  proxy (`client_port` is `nil` unless the connection is direct); that `user_id` is
  authenticated when `allow_anon_tokens` is on (it is then the caller-supplied `sub`);
  that the issued credentials reached the client (the row is written before the response);
  a retention longer than 90 days when `:connection_audit_retention_days` is raised;
  write availability (a locked SQLite writer makes `/tokens` fail closed with 503).
  """

  require Logger

  alias World.Repo

  @table "connection_audit_logs"

  @attribution_fields [
    :user_id,
    :room_id,
    :room_jti,
    :session_pub_spk,
    :room_key_epoch,
    :allocated_at,
    :expires_at
  ]

  @detail_fields [:client_ip, :client_port, :content_rating, :cert_fingerprint]

  @columns @attribution_fields ++ @detail_fields

  @default_retention_days 90
  @purge_batch 1_000

  @type attribution :: %{
          user_id: String.t(),
          room_id: String.t(),
          room_jti: String.t(),
          session_pub_spk: String.t(),
          room_key_epoch: non_neg_integer(),
          allocated_at: DateTime.t(),
          expires_at: DateTime.t()
        }

  @doc "Default retention (days) when `:connection_audit_retention_days` is unset / invalid."
  @spec default_retention_days() :: pos_integer()
  def default_retention_days, do: @default_retention_days

  @doc "Configured retention in days (`:world, :connection_audit_retention_days`)."
  @spec retention_days() :: pos_integer()
  def retention_days do
    case Application.get_env(:world, :connection_audit_retention_days, @default_retention_days) do
      n when is_integer(n) and n > 0 -> n
      _ -> @default_retention_days
    end
  end

  @doc """
  Persist one issuance row.

  Required: `:user_id`, `:room_id`, `:room_jti`, `:session_pub_spk`, `:client_ip`
  (non-empty binaries), `:room_key_epoch` (non-negative integer), `:content_rating`
  (binary), `:allocated_at` / `:expires_at` (`DateTime`). Optional: `:client_port`
  (`nil` or 0..65535), `:cert_fingerprint` (`nil` or binary). Unknown keys are ignored.
  """
  @spec record(map()) :: :ok | {:error, :audit_log_failed}
  def record(%{} = attrs) do
    with {:ok, params} <- insert_params(attrs),
         {:ok, %{num_rows: 1}} <-
           Repo.query(
             "INSERT INTO #{@table} (user_id, room_id, room_jti, session_pub_spk, " <>
               "room_key_epoch, client_ip, client_port, content_rating, cert_fingerprint, " <>
               "allocated_at, expires_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
             params
           ) do
      :ok
    else
      {:error, :invalid_attrs} ->
        Logger.error("connection audit log rejected: invalid attributes")
        {:error, :audit_log_failed}

      {:error, error} ->
        Logger.error("connection audit log insert failed: #{error_message(error)}")
        {:error, :audit_log_failed}

      _ ->
        Logger.error("connection audit log insert failed: unexpected result")
        {:error, :audit_log_failed}
    end
  rescue
    error ->
      Logger.error("connection audit log insert failed: #{Exception.message(error)}")
      {:error, :audit_log_failed}
  end

  @doc """
  Rows for `(user_id, room_id)` whose validity `[allocated_at, expires_at]` overlaps
  `[from, to]` (inclusive, compared at second precision: `from` rounds up, `to` rounds down),
  oldest first. Attribution fields only. An inverted window
  (`from` after `to`) matches nothing.
  """
  @spec list_issuances(String.t(), String.t(), DateTime.t(), DateTime.t()) ::
          {:ok, [attribution()]} | {:error, :storage_error}
  def list_issuances(user_id, room_id, %DateTime{} = from, %DateTime{} = to)
      when is_binary(user_id) and is_binary(room_id) do
    with {:ok, rows} <- select_window(user_id, room_id, from, to) do
      {:ok, Enum.map(rows, &attribution/1)}
    end
  end

  @doc """
  Rows issued for exactly `(user_id, room_id, session_pub_spk, room_key_epoch)`, oldest
  first (a client may reuse one `session_pub` across re-issues, so more than one row is
  possible). Attribution fields only.
  """
  @spec list_issuances_for_key(String.t(), String.t(), String.t(), non_neg_integer()) ::
          {:ok, [attribution()]} | {:error, :storage_error}
  def list_issuances_for_key(user_id, room_id, session_pub_spk, room_key_epoch)
      when is_binary(user_id) and is_binary(room_id) and is_binary(session_pub_spk) and
             is_integer(room_key_epoch) and room_key_epoch >= 0 do
    sql =
      "SELECT #{Enum.join(@columns, ", ")} FROM #{@table} " <>
        "WHERE user_id = ? AND room_id = ? AND session_pub_spk = ? AND room_key_epoch = ? " <>
        "ORDER BY allocated_at ASC, id ASC"

    with {:ok, rows} <- select(sql, [user_id, room_id, session_pub_spk, room_key_epoch]) do
      {:ok, Enum.map(rows, &attribution/1)}
    end
  end

  @doc """
  Same window as `list_issuances/4` but **with** the non-attribution columns (`client_ip`,
  `client_port`, `content_rating`, `cert_fingerprint`). Not for report snapshots; for
  authorized operator / legal-process lookups only.
  """
  @spec list_with_network_meta(String.t(), String.t(), DateTime.t(), DateTime.t()) ::
          {:ok, [map()]} | {:error, :storage_error}
  def list_with_network_meta(user_id, room_id, %DateTime{} = from, %DateTime{} = to)
      when is_binary(user_id) and is_binary(room_id) do
    select_window(user_id, room_id, from, to)
  end

  @doc """
  Projection copied into a voice-report case (x0153): attribution fields only, so IP,
  port and certificate fingerprint never enter a normal case snapshot.
  """
  @spec report_snapshot(map()) :: attribution()
  def report_snapshot(%{} = row), do: Map.take(row, @attribution_fields)

  @doc """
  Delete rows whose `allocated_at` is older than `days` (default `retention_days/0`)
  relative to `now`. A row exactly at the cutoff is kept.
  """
  @spec purge_older_than(DateTime.t(), pos_integer()) ::
          {:ok, non_neg_integer()} | {:error, :storage_error}
  def purge_older_than(%DateTime{} = now \\ DateTime.utc_now(), days \\ retention_days())
      when is_integer(days) and days > 0 do
    cutoff = format_dt(DateTime.add(now, -days * 86_400, :second))
    purge_batches(cutoff, 0)
  rescue
    _ -> {:error, :storage_error}
  end

  # -- internals --------------------------------------------------------------------

  # Bounded DELETEs so a large backlog never holds the SQLite writer in one statement.
  defp purge_batches(cutoff, deleted) do
    sql =
      "DELETE FROM #{@table} WHERE id IN " <>
        "(SELECT id FROM #{@table} WHERE allocated_at < ? ORDER BY id LIMIT #{@purge_batch})"

    case Repo.query(sql, [cutoff]) do
      {:ok, %{num_rows: n}} when is_integer(n) and n >= @purge_batch ->
        purge_batches(cutoff, deleted + n)

      {:ok, %{num_rows: n}} when is_integer(n) ->
        {:ok, deleted + n}

      _ ->
        {:error, :storage_error}
    end
  end

  defp select_window(user_id, room_id, from, to) do
    if DateTime.compare(from, to) == :gt do
      {:ok, []}
    else
      select_window_rows(user_id, room_id, from, to)
    end
  end

  defp select_window_rows(user_id, room_id, from, to) do
    sql =
      "SELECT #{Enum.join(@columns, ", ")} FROM #{@table} " <>
        "WHERE user_id = ? AND room_id = ? AND allocated_at <= ? AND expires_at >= ? " <>
        "ORDER BY allocated_at ASC, id ASC"

    # Rows are second-precision: `to` floors, `from` ceils, so only truly overlapping rows match.
    select(sql, [user_id, room_id, format_dt(to), format_dt_ceil(from)])
  end

  defp select(sql, params) do
    case Repo.query(sql, params) do
      {:ok, %{columns: columns, rows: rows}} ->
        keys = Enum.map(columns, &String.to_existing_atom/1)
        {:ok, Enum.map(rows, fn row -> keys |> Enum.zip(row) |> Map.new() |> decode_row() end)}

      {:error, _} ->
        {:error, :storage_error}
    end
  rescue
    _ -> {:error, :storage_error}
  end

  defp decode_row(row) do
    row
    |> Map.update!(:allocated_at, &parse_dt/1)
    |> Map.update!(:expires_at, &parse_dt/1)
  end

  defp attribution(row), do: Map.take(row, @attribution_fields)

  defp insert_params(attrs) do
    with {:ok, user_id} <- fetch_bin(attrs, :user_id),
         {:ok, room_id} <- fetch_bin(attrs, :room_id),
         {:ok, room_jti} <- fetch_bin(attrs, :room_jti),
         {:ok, spk} <- fetch_bin(attrs, :session_pub_spk),
         {:ok, epoch} <- fetch_epoch(attrs),
         {:ok, ip} <- fetch_bin(attrs, :client_ip),
         {:ok, port} <- fetch_port(attrs),
         {:ok, rating} <- fetch_bin(attrs, :content_rating),
         {:ok, fingerprint} <- fetch_optional_bin(attrs, :cert_fingerprint),
         {:ok, allocated_at} <- fetch_dt(attrs, :allocated_at),
         {:ok, expires_at} <- fetch_dt(attrs, :expires_at) do
      {:ok,
       [
         user_id,
         room_id,
         room_jti,
         spk,
         epoch,
         ip,
         port,
         rating,
         fingerprint,
         format_dt(allocated_at),
         format_dt(expires_at)
       ]}
    end
  end

  defp fetch_bin(attrs, key) do
    case Map.get(attrs, key) do
      v when is_binary(v) and v != "" -> {:ok, v}
      _ -> {:error, :invalid_attrs}
    end
  end

  defp fetch_optional_bin(attrs, key) do
    case Map.get(attrs, key) do
      nil -> {:ok, nil}
      v when is_binary(v) and v != "" -> {:ok, v}
      _ -> {:error, :invalid_attrs}
    end
  end

  defp fetch_epoch(attrs) do
    case Map.get(attrs, :room_key_epoch) do
      n when is_integer(n) and n >= 0 -> {:ok, n}
      _ -> {:error, :invalid_attrs}
    end
  end

  defp fetch_port(attrs) do
    case Map.get(attrs, :client_port) do
      nil -> {:ok, nil}
      n when is_integer(n) and n >= 0 and n <= 65_535 -> {:ok, n}
      _ -> {:error, :invalid_attrs}
    end
  end

  defp fetch_dt(attrs, key) do
    case Map.get(attrs, key) do
      %DateTime{} = dt -> {:ok, dt}
      _ -> {:error, :invalid_attrs}
    end
  end

  # UTC, second precision, `...Z`: identical shape for every write and comparison.
  defp format_dt(%DateTime{} = dt) do
    dt
    |> DateTime.to_unix()
    |> DateTime.from_unix!()
    |> DateTime.to_iso8601()
  end

  defp format_dt_ceil(%DateTime{microsecond: {0, _}} = dt), do: format_dt(dt)
  defp format_dt_ceil(%DateTime{} = dt), do: dt |> DateTime.add(1, :second) |> format_dt()

  defp parse_dt(iso) when is_binary(iso) do
    {:ok, dt, _offset} = DateTime.from_iso8601(iso)
    dt
  end

  defp error_message(%{message: message}) when is_binary(message), do: message
  defp error_message(other) when is_exception(other), do: Exception.message(other)
  defp error_message(_), do: "unknown"
end
