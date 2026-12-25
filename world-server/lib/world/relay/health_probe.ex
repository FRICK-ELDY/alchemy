defmodule World.Relay.HealthProbe do
  @moduledoc """
  HTTP `/health` probe execution, fail-closed response classification, and backoff helpers (s-1118).

  Guarantees:
  - Performs bounded HTTP GET probes (configurable timeout, `redirect: false`, `retry: false`,
    4 KiB response body ceiling).
  - Classifies HTTP `200` responses fail-closed: only JSON objects with `"ok": true` (and without
    `"overloaded": true` / `"capacity_exceeded": true`) are accepted as `:healthy`.
  - Classifies HTTP `429` or overload markers as `:overloaded` honoring clamped `Retry-After`
    seconds (`1..300s`), and all other statuses/errors as `:unhealthy` with exponential backoff
    capped at 60s.

  Non-guarantees:
  - GenServer scheduling or ETS snapshot management (handled by `World.Relay.HealthMonitor`).
  """

  alias World.Relay.Node

  require Logger

  @default_interval_ms 10_000
  @default_timeout_ms 2_000
  @max_backoff_ms 60_000
  @max_body_bytes 4_096
  @min_retry_after_secs 1
  @max_retry_after_secs 300
  @default_retry_after_secs 5

  @type http_response :: %{
          required(:status) => non_neg_integer(),
          optional(:body) => binary(),
          optional(:headers) => map() | [{String.t(), String.t()}],
          optional(:latency_ms) => non_neg_integer()
        }

  @type http_fun :: (String.t(), keyword() -> {:ok, http_response()} | {:error, term()})

  @doc "Default probe timeout in milliseconds."
  @spec default_timeout_ms() :: pos_integer()
  def default_timeout_ms, do: @default_timeout_ms

  @doc "Default probe interval in milliseconds."
  @spec default_interval_ms() :: pos_integer()
  def default_interval_ms, do: @default_interval_ms

  @doc "Default Retry-After fallback in seconds."
  @spec default_retry_after_secs() :: pos_integer()
  def default_retry_after_secs, do: @default_retry_after_secs

  @doc "Clamps a Retry-After value in seconds into `1..300`."
  @spec clamp_retry_after(term()) :: pos_integer()
  def clamp_retry_after(secs) when is_integer(secs) do
    secs |> max(@min_retry_after_secs) |> min(@max_retry_after_secs)
  end

  def clamp_retry_after(_), do: @default_retry_after_secs

  @doc "Computes exponential backoff in ms capped at 60_000ms."
  @spec compute_backoff_ms(pos_integer(), pos_integer()) :: pos_integer()
  def compute_backoff_ms(base_ms, failures) when is_integer(base_ms) and failures >= 1 do
    shift = min(failures - 1, 4)
    min(max(base_ms, 1_000) * Bitwise.bsl(1, shift), @max_backoff_ms)
  end

  @doc """
  Probes a single relay node and returns its updated status map.
  """
  @spec probe_one(
          Node.t(),
          map(),
          integer(),
          pos_integer(),
          pos_integer(),
          boolean(),
          http_fun()
        ) :: map()
  def probe_one(%Node{enabled: false}, prev, _now_ms, _timeout_ms, _base_ms, _force, _http_fun) do
    %{prev | status: :disabled}
  end

  def probe_one(%Node{health_url: nil}, prev, _now_ms, _timeout_ms, _base_ms, _force, _http_fun) do
    prev
  end

  def probe_one(node, prev, now_ms, timeout_ms, base_ms, force, http_fun) do
    if not force and is_integer(prev.next_check_ms) and now_ms < prev.next_check_ms do
      prev
    else
      execute_probe(node, prev, now_ms, timeout_ms, base_ms, http_fun)
    end
  end

  @doc "Default bounded HTTP GET transport using `Req` (no redirects, 4 KiB body cap)."
  @spec default_http_get(String.t(), keyword()) :: {:ok, http_response()} | {:error, term()}
  def default_http_get(url, opts \\ []) do
    timeout_ms = Keyword.get(opts, :timeout_ms, @default_timeout_ms)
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
           headers: [{"accept", "application/json"}, {"accept-encoding", "identity"}],
           redirect: false,
           retry: false,
           compressed: false,
           decode_body: false,
           receive_timeout: timeout_ms,
           connect_options: [timeout: timeout_ms],
           into: into_fun
         ) do
      {:ok, %Req.Response{} = resp} ->
        if Req.Response.get_private(resp, :body_too_large, false) do
          {:error, :body_too_large}
        else
          body = Req.Response.get_private(resp, :bounded_body, <<>>)
          {:ok, %{status: resp.status, body: body, headers: resp.headers}}
        end

      {:error, reason} ->
        {:error, reason}
    end
  end

  @doc """
  Classifies an HTTP 200 `/health` JSON body fail-closed.
  Only `%{"ok" => true}` (without overload flags) returns `:healthy`.
  """
  @spec parse_health_body(term()) :: :healthy | :overloaded | :unhealthy
  def parse_health_body(body) when is_binary(body) do
    case Jason.decode(body) do
      {:ok, %{"overloaded" => true}} -> :overloaded
      {:ok, %{"capacity_exceeded" => true}} -> :overloaded
      {:ok, %{"ok" => true}} -> :healthy
      _ -> :unhealthy
    end
  end

  def parse_health_body(_), do: :unhealthy

  defp execute_probe(node, prev, now_ms, timeout_ms, base_ms, http_fun) do
    started = System.monotonic_time(:millisecond)

    case http_fun.(node.health_url, timeout_ms: timeout_ms, max_body_bytes: @max_body_bytes) do
      {:ok, %{status: 200} = resp} ->
        latency_ms = resolve_latency_ms(resp, started)
        classify_200_response(node, prev, resp, latency_ms, now_ms, base_ms)

      {:ok, %{status: 429} = resp} ->
        retry_secs = extract_retry_after_secs(resp, prev.failures + 1, base_ms)
        mark_overloaded(node, prev, retry_secs, now_ms, {:http_status, 429})

      {:ok, %{status: status}} when status in 300..399 ->
        mark_unhealthy(node, prev, now_ms, base_ms, :redirect_rejected)

      {:ok, %{status: status}} ->
        mark_unhealthy(node, prev, now_ms, base_ms, {:http_status, status})

      {:error, reason} ->
        mark_unhealthy(node, prev, now_ms, base_ms, {:transport_error, reason})
    end
  end

  defp resolve_latency_ms(resp, started) do
    Map.get_lazy(resp, :latency_ms, fn ->
      max(System.monotonic_time(:millisecond) - started, 0)
    end)
  end

  defp classify_200_response(node, prev, resp, latency_ms, now_ms, base_ms) do
    case parse_health_body(Map.get(resp, :body, "")) do
      :healthy ->
        %{
          prev
          | status: :healthy,
            latency_ms: latency_ms,
            failures: 0,
            next_check_ms: nil,
            cooldown_until_ms: nil,
            last_error: nil,
            last_checked_ms: now_ms
        }

      :overloaded ->
        retry_secs = extract_retry_after_secs(resp, prev.failures + 1, base_ms)
        mark_overloaded(node, prev, retry_secs, now_ms, :health_overloaded)

      :unhealthy ->
        mark_unhealthy(node, prev, now_ms, base_ms, :health_not_ok)
    end
  end

  defp mark_overloaded(node, prev, retry_secs, now_ms, reason) do
    Logger.warning(
      "world.relay.health_monitor: relay #{node.relay_id} overloaded (#{inspect(reason)}), retry_after=#{retry_secs}s"
    )

    %{
      prev
      | status: :overloaded,
        failures: prev.failures + 1,
        cooldown_until_ms: now_ms + retry_secs * 1_000,
        next_check_ms: now_ms + retry_secs * 1_000,
        last_error: reason,
        last_checked_ms: now_ms
    }
  end

  defp mark_unhealthy(node, prev, now_ms, base_ms, reason) do
    failures = prev.failures + 1
    delay_ms = compute_backoff_ms(base_ms, failures)

    Logger.warning(
      "world.relay.health_monitor: relay #{node.relay_id} unhealthy (#{inspect(reason)}), failures=#{failures}, backoff=#{delay_ms}ms"
    )

    %{
      prev
      | status: :unhealthy,
        failures: failures,
        next_check_ms: now_ms + delay_ms,
        last_error: reason,
        last_checked_ms: now_ms
    }
  end

  defp extract_retry_after_secs(resp, failures, base_ms) do
    headers = Map.get(resp, :headers, %{})

    case find_retry_after_header(headers) do
      {:ok, secs} ->
        clamp_retry_after(secs)

      :miss ->
        backoff_secs = div(compute_backoff_ms(base_ms, failures), 1_000)
        clamp_retry_after(max(backoff_secs, @default_retry_after_secs))
    end
  end

  defp find_retry_after_header(headers) when is_map(headers) do
    Enum.find_value(headers, :miss, fn {k, v} ->
      if String.downcase(to_string(k)) == "retry-after", do: parse_retry_after_value(v)
    end)
  end

  defp find_retry_after_header(headers) when is_list(headers) do
    Enum.find_value(headers, :miss, fn
      {k, v} ->
        if String.downcase(to_string(k)) == "retry-after", do: parse_retry_after_value(v)

      _ ->
        nil
    end)
  end

  defp find_retry_after_header(_), do: :miss

  defp parse_retry_after_value([first | _]), do: parse_retry_after_value(first)
  defp parse_retry_after_value(val) when is_integer(val) and val > 0, do: {:ok, val}

  defp parse_retry_after_value(val) when is_binary(val) do
    case Integer.parse(String.trim(val)) do
      {secs, ""} when secs > 0 -> {:ok, secs}
      _ -> nil
    end
  end

  defp parse_retry_after_value(_), do: nil
end
