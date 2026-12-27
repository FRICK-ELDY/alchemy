defmodule World.Federation.FetchBackoff do
  @moduledoc """
  Per-peer retry state and operator logs for failed exhibit fetches (s-1187).

  Pure state functions owned by `World.Federation.Fetcher`; the only side effect is logging.

  Guarantees:
  - Logs a `warning` when a peer starts failing, when the reason changes, and when the retry delay
    grows, with `operator_id`, `reason`, `failures`, and `next_attempt_in_s`. Logs the recovery at
    `info`.
  - A peer whose ledger row changed since the last attempt is due immediately, and its next failure
    counts as a new start. The row is compared by all its values including `updated_at`, so both an
    edit within the same second and a `suspend` -> `resume` that restores the old values are seen.
  - Never logs tokens, headers, or bodies: a transport error is reduced to its atom reason or tag,
    because the error term itself may contain a header value. The state keeps only a digest of the
    row.

  Non-guarantees:
  - Logs for further identical failures once the delay has reached its maximum.
  - Detecting a `suspend` -> `resume` when the previous ledger update, the attempt, and the resume
    all fall within the same second (`updated_at` has second precision).
  - An exact `next_attempt_in_s`: it assumes regular polling and excludes the time spent fetching.
  """

  alias World.Federation.Peer

  require Logger

  @min_base_ms 60_000
  @max_delay_ms 600_000

  @type entry :: %{
          failures: pos_integer(),
          reason: String.t(),
          delay_ms: pos_integer(),
          next_due_ms: integer(),
          version: binary() | nil
        }

  @typedoc "Failing peers by `operator_id`. A peer without an entry is not failing."
  @type t :: %{String.t() => entry()}

  @doc "Returns whether `peer` should be fetched at `now_ms` (monotonic milliseconds)."
  @spec due?(t(), Peer.t(), integer()) :: boolean()
  def due?(backoff, %Peer{operator_id: operator_id} = peer, now_ms) do
    case backoff do
      %{^operator_id => entry} ->
        now_ms >= entry.next_due_ms or entry.version != version(peer)

      _ ->
        true
    end
  end

  @doc "Clears the retry state of `peer` and logs the recovery if it was failing."
  @spec record_success(t(), Peer.t()) :: t()
  def record_success(backoff, %Peer{operator_id: operator_id}) do
    {entry, rest} = Map.pop(backoff, operator_id)

    if entry do
      Logger.info(
        "world.federation.fetcher: exhibit fetch recovered: operator_id=#{operator_id} " <>
          "previous_reason=#{entry.reason} failures=#{entry.failures}"
      )
    end

    rest
  end

  @doc """
  Records a failed attempt made at `now_ms` with the ledger row `peer`, and logs it unless it only
  repeats the previous failure with the same delay.
  """
  @spec record_failure(t(), Peer.t(), term(), integer(), non_neg_integer()) :: t()
  def record_failure(backoff, %Peer{operator_id: operator_id} = peer, error, now_ms, interval_ms) do
    version = version(peer)
    previous = previous_failure(backoff, operator_id, version)
    failures = previous.failures + 1
    delay_ms = delay_ms(interval_ms, failures)
    reason = reason_label(error)

    if reason != previous.reason or delay_ms > previous.delay_ms do
      Logger.warning(
        "world.federation.fetcher: exhibit fetch failed: operator_id=#{operator_id} " <>
          "reason=#{reason} failures=#{failures} " <>
          "next_attempt_in_s=#{next_attempt_in_s(delay_ms, interval_ms)}"
      )
    end

    Map.put(backoff, operator_id, %{
      failures: failures,
      reason: reason,
      delay_ms: delay_ms,
      next_due_ms: now_ms + delay_ms,
      version: version
    })
  end

  @doc "Makes every peer due and restarts its failure count, while still logging a later recovery."
  @spec release_all(t()) :: t()
  def release_all(backoff) do
    Map.new(backoff, fn {operator_id, entry} -> {operator_id, %{entry | version: nil}} end)
  end

  defp previous_failure(backoff, operator_id, version) do
    case backoff do
      %{^operator_id => %{version: ^version} = entry} -> entry
      _ -> %{failures: 0, reason: nil, delay_ms: 0}
    end
  end

  # A digest, so that the token in the row is not kept in a process state that crash reports print.
  defp version(%Peer{} = peer) do
    values = Enum.map(Peer.__schema__(:fields), &Map.fetch!(peer, &1))
    :crypto.hash(:sha256, :erlang.term_to_binary(values))
  end

  defp delay_ms(interval_ms, failures) do
    shift = min(failures - 1, 4)
    min(max(interval_ms, @min_base_ms) * Bitwise.bsl(1, shift), @max_delay_ms)
  end

  # Attempts only happen on a poll, so the delay is rounded up to the polling interval.
  defp next_attempt_in_s(delay_ms, interval_ms) when interval_ms > 0 do
    ceil(ceil(delay_ms / interval_ms) * interval_ms / 1_000)
  end

  defp next_attempt_in_s(delay_ms, _interval_ms), do: ceil(delay_ms / 1_000)

  defp reason_label({:remote_revoked, status}), do: "remote_revoked:#{status}"
  defp reason_label({:http_status, status}), do: "http_status:#{status}"
  defp reason_label({:transport_error, error}), do: "transport_error:#{transport_label(error)}"
  defp reason_label(reason) when is_atom(reason), do: Atom.to_string(reason)
  defp reason_label(_), do: "other"

  defp transport_label(%{__exception__: true, reason: reason}), do: transport_label(reason)

  defp transport_label({:tls_alert, {alert, _detail}}) when is_atom(alert),
    do: "tls_alert:#{alert}"

  # Only the tag: `{:invalid_header_value, name, value}` carries the token when it is malformed.
  defp transport_label(reason) when is_tuple(reason) and is_atom(elem(reason, 0)),
    do: Atom.to_string(elem(reason, 0))

  defp transport_label(reason) when is_atom(reason) and not is_nil(reason),
    do: Atom.to_string(reason)

  defp transport_label(_), do: "other"
end
