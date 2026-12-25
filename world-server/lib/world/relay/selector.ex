defmodule World.Relay.Selector do
  @moduledoc """
  Pure relay node selection and failover ordering logic (s-1118).

  Guarantees:
  - Considers only nodes that are `enabled == true`, have `status == :healthy`, and are not
    in an active overload cooldown (`cooldown_until_ms <= now_ms`).
  - Ranks healthy candidates deterministically by effective score combining configured
    `weight` and observed `/health` `latency_ms` (higher weight and lower latency win;
    ties break by `relay_id` ascending).
  - Returns `{:error, :relay_unavailable}` fail-closed when no healthy relay is available.

  Non-guarantees:
  - Geolocation / client-side RTT measurement (uses `world-server` → relay `/health` RTT).
  - Sticky room-to-relay pinning across restarts.
  """

  alias World.Relay.Node

  @type health_state :: %{
          required(:status) => :healthy | :unhealthy | :overloaded | :disabled,
          optional(:latency_ms) => non_neg_integer() | nil,
          optional(:cooldown_until_ms) => integer() | nil
        }

  @type candidate :: {Node.t(), health_state()}

  @latency_smoothing_ms 50

  @doc """
  Selects the best currently healthy relay node at `now_ms`.
  """
  @spec select([candidate()], integer()) :: {:ok, Node.t()} | {:error, :relay_unavailable}
  def select(entries, now_ms \\ System.monotonic_time(:millisecond)) when is_list(entries) do
    case ranked_healthy(entries, now_ms) do
      [{node, _state} | _rest] -> {:ok, node}
      [] -> {:error, :relay_unavailable}
    end
  end

  @doc """
  Returns all eligible healthy candidates ordered from highest to lowest priority.
  """
  @spec ranked_healthy([candidate()], integer()) :: [candidate()]
  def ranked_healthy(entries, now_ms \\ System.monotonic_time(:millisecond))
      when is_list(entries) do
    entries
    |> Enum.filter(&eligible?(&1, now_ms))
    |> Enum.sort_by(fn {node, state} ->
      {-score(node, state), node.relay_id}
    end)
  end

  @doc """
  Computes the effective selection score for a relay node and its observed health state.
  """
  @spec score(Node.t(), health_state()) :: float()
  def score(%Node{weight: weight}, state) do
    latency =
      case Map.get(state, :latency_ms) do
        ms when is_integer(ms) and ms >= 0 -> ms
        _ -> 0
      end

    weight * 1000.0 / (latency + @latency_smoothing_ms)
  end

  defp eligible?({%Node{enabled: true}, %{status: :healthy} = state}, now_ms) do
    case Map.get(state, :cooldown_until_ms) do
      nil -> true
      cooldown_until when is_integer(cooldown_until) -> now_ms >= cooldown_until
    end
  end

  defp eligible?(_, _now_ms), do: false
end
