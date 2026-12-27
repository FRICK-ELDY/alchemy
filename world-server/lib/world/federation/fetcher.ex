defmodule World.Federation.Fetcher do
  @moduledoc """
  A-side background periodic fetcher for federated exhibits (s-1115).

  Guarantees:
  - Polls only peers with `receive_exhibits == true` and `suspended == false` on a background
    schedule (default 60s), writing validated results to `World.Federation.ExhibitCache`
    without ever blocking `/api/v1/rooms`.
  - Enforces strict fail-closed limits on every fetch:
    - 3s timeout (`@timeout_ms = 3_000`)
    - `redirect: false` (`redirects(0)`)
    - Maximum 64 KiB (`65_536` bytes) uncompressed response body
    - Maximum 20 exhibits per peer
    - Strict origin match between each exhibit's `entry_endpoint` and the peer's registered
      `entry_endpoint`
    - `content_rating == "all_ages"` only
    - `expires_at` must be in the future and <= `now + 300s` (TTL <= 5 minutes)
    - Title sanitized and bounded to <= 64 chars
  - Sends dedicated S2S headers (`x-alchemy-federation-operator-id`, `x-alchemy-federation-token`);
    never sends `/internal/*` tokens or user Bearer JWTs.
  - On 401/403 (remote revoke/suspend), immediately purges cached exhibits for that peer and
    applies exponential backoff. On transient errors/timeouts, keeps existing cache until natural
    TTL expiry (never extending `expires_at`) and applies exponential backoff.
  - Polling failures and recoveries are logged per peer without secrets, and a changed ledger row
    is fetched on the next poll regardless of its backoff (`World.Federation.FetchBackoff`, s-1187).

  Non-guarantees:
  - Sub-second propagation of B-side exhibit updates (bounded by polling interval and 5-minute TTL).
  - Noticing that only the B side was fixed: without a ledger change on the A side, the next attempt
    waits for the backoff (up to 10 minutes). To retry on the next poll, run
    `mix world.federation.peer suspend` and then `resume` for that peer on the A side.
  """

  use GenServer

  alias World.Federation.Endpoint
  alias World.Federation.ExhibitCache
  alias World.Federation.ExhibitExport
  alias World.Federation.FetchBackoff
  alias World.Federation.Ledger
  alias World.Federation.Peer
  alias World.Operator
  alias World.Rooms.CatalogPreview

  @default_interval_ms 60_000
  @timeout_ms 3_000
  @max_body_bytes 65_536
  @max_exhibits 20
  @max_ttl_seconds 300
  @max_title_chars 64
  @max_id_bytes 128

  @type http_result ::
          {:ok, %{status: non_neg_integer(), body: binary()}}
          | {:error, term()}

  @type http_fun :: (String.t(), [{String.t(), String.t()}], keyword() -> http_result())

  @doc "Maximum response body size in bytes (64 KiB)."
  @spec max_body_bytes() :: pos_integer()
  def max_body_bytes, do: @max_body_bytes

  @doc "Starts the background fetcher GenServer."
  def start_link(opts \\ []) do
    GenServer.start_link(__MODULE__, opts, name: __MODULE__)
  end

  @doc """
  Triggers an immediate synchronous poll of all receivable peers, ignoring and restarting their
  backoff (useful in ops/tests).
  """
  @spec fetch_all_now(keyword()) :: :ok
  def fetch_all_now(opts \\ []) do
    GenServer.call(__MODULE__, {:fetch_all_now, opts}, 30_000)
  end

  @doc """
  Fetches and validates exhibits from a single `Peer` using `http_fun` (defaults to `Req`),
  updating or purging `ExhibitCache` accordingly.

  Returns `{:ok, exhibits}` on success or `{:error, reason}` on fail-closed rejection. Does not log:
  do not print `reason` as is, because a transport error may contain a request header value.
  """
  @spec fetch_peer(Peer.t(), keyword()) :: {:ok, [ExhibitCache.exhibit()]} | {:error, term()}
  def fetch_peer(peer, opts \\ [])

  def fetch_peer(%Peer{suspended: true} = peer, _opts) do
    ExhibitCache.purge_operator(peer.operator_id)
    {:error, :peer_suspended}
  end

  def fetch_peer(%Peer{receive_exhibits: false} = peer, _opts) do
    ExhibitCache.purge_operator(peer.operator_id)
    {:error, :receive_disabled}
  end

  def fetch_peer(%Peer{} = peer, opts) do
    now = Keyword.get(opts, :now, DateTime.utc_now())
    http_fun = Keyword.get(opts, :http_fun, &default_http_get/3)
    self_op_id = Keyword.get(opts, :self_operator_id, current_self_operator_id())

    with {:ok, token} <- require_outbound_token(peer),
         {:ok, op_id} <- require_self_operator_id(self_op_id) do
      headers = [
        {"accept", "application/json"},
        {"accept-encoding", "identity"},
        {"x-alchemy-federation-operator-id", op_id},
        {"x-alchemy-federation-token", token}
      ]

      case http_fun.(peer.exhibit_endpoint, headers,
             timeout_ms: @timeout_ms,
             max_body_bytes: @max_body_bytes
           ) do
        {:ok, %{status: 200, body: body}} when is_binary(body) ->
          handle_ok_body(body, peer, now)

        {:ok, %{status: status}} when status in [401, 403] ->
          ExhibitCache.purge_operator(peer.operator_id)
          {:error, {:remote_revoked, status}}

        {:ok, %{status: status}} when status in 300..399 ->
          {:error, :redirect_rejected}

        {:ok, %{status: status}} ->
          {:error, {:http_status, status}}

        {:error, :body_too_large} = err ->
          err

        {:error, reason} ->
          {:error, {:transport_error, reason}}
      end
    end
  end

  defp handle_ok_body(body, peer, now) do
    with {:ok, exhibits, slot_expires_at} <- validate_and_parse_response(body, peer, now) do
      ExhibitCache.put_exhibits(peer.operator_id, exhibits, now, slot_expires_at)
      {:ok, exhibits}
    end
  end

  @doc """
  Validates a raw JSON response body from `peer` at `now` with strict fail-closed checks.
  """
  @spec validate_and_parse_response(binary(), Peer.t(), DateTime.t()) ::
          {:ok, [ExhibitCache.exhibit()], DateTime.t()} | {:error, term()}
  def validate_and_parse_response(body, %Peer{} = peer, %DateTime{} = now)
      when is_binary(body) do
    if byte_size(body) > @max_body_bytes do
      {:error, :body_too_large}
    else
      with {:ok, decoded} <- decode_json(body),
           {:ok, env_exp} <- validate_envelope(decoded, peer, now),
           {:ok, exhibits, exhibits_exp} <- validate_exhibits(decoded["exhibits"], peer, now) do
        {:ok, exhibits, earlier_datetime(env_exp, exhibits_exp)}
      end
    end
  end

  # ── GenServer callbacks ─────────────────────────────────────────────────────

  @impl true
  def init(opts) do
    # `fetch_opts` are the `fetch_peer/2` options used by the periodic poll (empty in production).
    state = %{interval_ms: fetch_interval_ms(), backoff: %{}, timer_ref: nil, fetch_opts: opts}
    {:ok, state, {:continue, :seed_and_schedule}}
  end

  @impl true
  def handle_continue(:seed_and_schedule, state) do
    if Application.get_env(:world, :federation_seed_peers, []) != [] do
      Ledger.seed_from_config!()
    end

    state = schedule_next(state)
    {:noreply, state}
  end

  @impl true
  def handle_info(:poll, state) do
    state = %{state | timer_ref: nil}
    new_backoff = run_poll_cycle(state.backoff, state.interval_ms, state.fetch_opts)
    {:noreply, schedule_next(%{state | backoff: new_backoff})}
  end

  @impl true
  def handle_call({:fetch_all_now, opts}, _from, state) do
    released = FetchBackoff.release_all(state.backoff)
    {:reply, :ok, %{state | backoff: run_poll_cycle(released, state.interval_ms, opts)}}
  end

  defp schedule_next(%{interval_ms: ms} = state) when is_integer(ms) and ms > 0 do
    ref = Process.send_after(self(), :poll, ms)
    %{state | timer_ref: ref}
  end

  defp schedule_next(state), do: state

  defp run_poll_cycle(backoff, interval_ms, opts) do
    now_ms = System.monotonic_time(:millisecond)
    backoff = drop_deleted_peers(backoff)

    Ledger.list_receivable_peers()
    |> Enum.reduce(backoff, &poll_one_peer(&1, &2, now_ms, interval_ms, opts))
  end

  # A suspended peer keeps its entry so that the recovery after a later resume is still logged.
  defp drop_deleted_peers(backoff) when map_size(backoff) == 0, do: backoff

  defp drop_deleted_peers(backoff) do
    Map.take(backoff, Enum.map(Ledger.list_peers(), & &1.operator_id))
  end

  defp poll_one_peer(peer, backoff, now_ms, interval_ms, opts) do
    if FetchBackoff.due?(backoff, peer, now_ms) do
      case fetch_peer(peer, opts) do
        {:ok, _exhibits} ->
          FetchBackoff.record_success(backoff, peer)

        {:error, reason} ->
          FetchBackoff.record_failure(backoff, peer, reason, now_ms, interval_ms)
      end
    else
      backoff
    end
  end

  # ── Default HTTP transport (Req, no redirects, 3s timeout, 64 KiB cap) ──────

  defp default_http_get(url, headers, opts) do
    timeout_ms = Keyword.get(opts, :timeout_ms, @timeout_ms)
    max_bytes = Keyword.get(opts, :max_body_bytes, @max_body_bytes)

    into_fun = fn {:data, chunk}, {req, resp} ->
      acc = Req.Response.get_private(resp, :bounded_body, <<>>)
      next_size = byte_size(acc) + byte_size(chunk)

      if next_size > max_bytes do
        {:halt, {req, Req.Response.put_private(resp, :body_too_large, true)}}
      else
        {:cont, {req, Req.Response.put_private(resp, :bounded_body, acc <> chunk)}}
      end
    end

    case Req.get(url,
           headers: headers,
           redirect: false,
           retry: false,
           compressed: false,
           decode_body: false,
           receive_timeout: timeout_ms,
           connect_options: [timeout: timeout_ms],
           into: into_fun
         ) do
      {:ok, %Req.Response{} = resp} ->
        # An oversized error page must not hide a 401/403 or another status, whose body is unused.
        if resp.status == 200 and Req.Response.get_private(resp, :body_too_large, false) do
          {:error, :body_too_large}
        else
          body = Req.Response.get_private(resp, :bounded_body, <<>>)
          {:ok, %{status: resp.status, body: body}}
        end

      {:error, reason} ->
        {:error, reason}
    end
  end

  # ── Response validation helpers ─────────────────────────────────────────────

  defp decode_json(body) do
    case Jason.decode(body) do
      {:ok, map} when is_map(map) -> {:ok, map}
      _ -> {:error, :invalid_json}
    end
  end

  defp validate_envelope(decoded, %Peer{operator_id: expected_op}, now) do
    with :ok <- check_schema(decoded["schema"]),
         :ok <- check_equal(decoded["operator_id"], expected_op, :operator_id_mismatch),
         {:ok, exp_dt} <- validate_expires_at(decoded["expires_at"], now),
         true <- is_list(decoded["exhibits"]) || {:error, :invalid_exhibits_list} do
      if length(decoded["exhibits"]) > @max_exhibits do
        {:error, :too_many_exhibits}
      else
        {:ok, exp_dt}
      end
    end
  end

  defp check_schema(schema) do
    if schema == ExhibitExport.schema_version() do
      :ok
    else
      {:error, :invalid_schema}
    end
  end

  defp check_equal(actual, expected, err) do
    if actual == expected, do: :ok, else: {:error, err}
  end

  defp validate_exhibits([], _peer, _now) do
    {:ok, [], nil}
  end

  defp validate_exhibits(items, %Peer{} = peer, now) do
    items
    |> Enum.reduce_while(
      {:ok, [], MapSet.new(), nil},
      &accumulate_valid_exhibit(&1, &2, peer, now)
    )
    |> case do
      {:ok, rev, _seen, min_exp} -> {:ok, Enum.reverse(rev), min_exp}
      {:error, _} = err -> err
    end
  end

  defp accumulate_valid_exhibit(item, {:ok, acc, seen, min_exp}, peer, now) do
    case validate_single_exhibit(item, peer, now) do
      {:ok, exhibit, exp_dt} ->
        if MapSet.member?(seen, exhibit.exhibit_id) do
          {:halt, {:error, :duplicate_exhibit_id}}
        else
          next_seen = MapSet.put(seen, exhibit.exhibit_id)
          {:cont, {:ok, [exhibit | acc], next_seen, earlier_datetime(min_exp, exp_dt)}}
        end

      {:error, _} = err ->
        {:halt, err}
    end
  end

  defp earlier_datetime(nil, dt), do: dt
  defp earlier_datetime(dt, nil), do: dt

  defp earlier_datetime(prev, dt) do
    if DateTime.compare(dt, prev) == :lt, do: dt, else: prev
  end

  defp validate_single_exhibit(item, %Peer{} = peer, now) when is_map(item) do
    with :ok <- check_equal(item["operator_id"], peer.operator_id, :exhibit_operator_mismatch),
         {:ok, op_name} <-
           validate_text(item["operator_name"], @max_title_chars, :invalid_operator_name),
         {:ok, exhibit_id} <- validate_exhibit_id(item["exhibit_id"]),
         {:ok, title} <- validate_text(item["title"], @max_title_chars, :invalid_title),
         {:ok, entry_endpoint} <- validate_entry_endpoint(item["entry_endpoint"], peer),
         :ok <- check_equal(item["content_rating"], "all_ages", :invalid_content_rating),
         {:ok, updated_iso} <- validate_timestamp(item["updated_at"], :invalid_updated_at),
         {:ok, exp_dt} <- validate_expires_at(item["expires_at"], now) do
      {:ok,
       %{
         operator_id: peer.operator_id,
         operator_name: op_name,
         exhibit_id: exhibit_id,
         title: title,
         entry_endpoint: entry_endpoint,
         content_rating: "all_ages",
         updated_at: updated_iso,
         expires_at: DateTime.to_iso8601(DateTime.truncate(exp_dt, :second))
       }, exp_dt}
    end
  end

  defp validate_single_exhibit(_, _, _), do: {:error, :invalid_exhibit_item}

  defp validate_exhibit_id(id) when is_binary(id) do
    trimmed = String.trim(id)

    if trimmed != "" and byte_size(trimmed) <= @max_id_bytes and
         Regex.match?(~r/\A[A-Za-z0-9._-]+\z/, trimmed) do
      {:ok, trimmed}
    else
      {:error, :invalid_exhibit_id}
    end
  end

  defp validate_exhibit_id(_), do: {:error, :invalid_exhibit_id}

  defp validate_text(raw, max_chars, err) when is_binary(raw) do
    case CatalogPreview.sanitize_for_catalog(raw, max_chars) do
      clean when is_binary(clean) and clean != "" -> {:ok, clean}
      _ -> {:error, err}
    end
  end

  defp validate_text(_, _, err), do: {:error, err}

  defp validate_entry_endpoint(raw_url, %Peer{entry_endpoint: approved_entry})
       when is_binary(raw_url) do
    with {:ok, normalized} <- Endpoint.validate_url(raw_url, allow_path: false),
         true <- Endpoint.same_origin?(normalized, approved_entry) do
      {:ok, normalized}
    else
      _ -> {:error, :entry_endpoint_origin_mismatch}
    end
  end

  defp validate_entry_endpoint(_, _), do: {:error, :entry_endpoint_origin_mismatch}

  defp validate_timestamp(raw, err) when is_binary(raw) do
    case DateTime.from_iso8601(raw) do
      {:ok, dt, 0} -> {:ok, DateTime.to_iso8601(DateTime.truncate(dt, :second))}
      _ -> {:error, err}
    end
  end

  defp validate_timestamp(_, err), do: {:error, err}

  defp validate_expires_at(raw, now) when is_binary(raw) do
    case DateTime.from_iso8601(raw) do
      {:ok, exp_dt, 0} ->
        max_exp = DateTime.add(now, @max_ttl_seconds, :second)

        cond do
          DateTime.compare(exp_dt, now) != :gt ->
            {:error, :exhibit_expired}

          DateTime.compare(exp_dt, max_exp) == :gt ->
            {:error, :ttl_exceeded}

          true ->
            {:ok, exp_dt}
        end

      _ ->
        {:error, :invalid_expires_at}
    end
  end

  defp validate_expires_at(_, _), do: {:error, :invalid_expires_at}

  defp require_outbound_token(%Peer{outbound_token: token})
       when is_binary(token) and token != "" do
    {:ok, token}
  end

  defp require_outbound_token(_), do: {:error, :missing_outbound_token}

  defp require_self_operator_id(id) when is_binary(id) and id != "", do: {:ok, id}
  defp require_self_operator_id(_), do: {:error, :self_operator_unconfigured}

  defp current_self_operator_id do
    case Operator.info() do
      %{operator_id: id} when is_binary(id) -> id
      _ -> nil
    end
  end

  defp fetch_interval_ms do
    case Application.get_env(:world, :federation_fetch_interval_ms, @default_interval_ms) do
      ms when is_integer(ms) and ms >= 0 -> ms
      _ -> @default_interval_ms
    end
  end
end
