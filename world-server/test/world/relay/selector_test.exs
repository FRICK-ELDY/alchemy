defmodule World.Relay.SelectorTest do
  use ExUnit.Case, async: true

  alias World.Relay.Node
  alias World.Relay.Selector

  defp node!(id, opts \\ []) do
    %Node{
      relay_id: id,
      allocate_url: "http://127.0.0.1:7450/v1/allocate",
      connect_url: "tls/127.0.0.1:7447",
      health_url: "http://127.0.0.1:7450/health",
      enabled: Keyword.get(opts, :enabled, true),
      weight: Keyword.get(opts, :weight, 100)
    }
  end

  test "prefers higher weight and lower latency among healthy nodes" do
    now = 10_000
    a = node!("relay-a", weight: 100)
    b = node!("relay-b", weight: 100)
    c = node!("relay-c", weight: 300)

    entries = [
      {a, %{status: :healthy, latency_ms: 80, cooldown_until_ms: 0}},
      {b, %{status: :healthy, latency_ms: 10, cooldown_until_ms: 0}},
      {c, %{status: :healthy, latency_ms: 40, cooldown_until_ms: 0}}
    ]

    assert {:ok, %Node{relay_id: "relay-c"}} = Selector.select(entries, now)

    ranked_ids = entries |> Selector.ranked_healthy(now) |> Enum.map(fn {n, _} -> n.relay_id end)
    assert ranked_ids == ["relay-c", "relay-b", "relay-a"]
  end

  test "excludes disabled, unhealthy, overloaded, and in-cooldown nodes" do
    now = 10_000

    entries = [
      {node!("relay-disabled", enabled: false), %{status: :healthy, latency_ms: 1}},
      {node!("relay-down"), %{status: :unhealthy, latency_ms: 1}},
      {node!("relay-overloaded"), %{status: :overloaded, latency_ms: 1}},
      {node!("relay-cooldown"),
       %{status: :healthy, latency_ms: 1, cooldown_until_ms: now + 5_000}},
      {node!("relay-ok"), %{status: :healthy, latency_ms: 50, cooldown_until_ms: 0}}
    ]

    assert {:ok, %Node{relay_id: "relay-ok"}} = Selector.select(entries, now)
  end

  test "returns {:error, :relay_unavailable} when no relay is eligible" do
    now = 10_000

    entries = [
      {node!("relay-a"), %{status: :unhealthy, latency_ms: nil}},
      {node!("relay-b"), %{status: :overloaded, latency_ms: 5, cooldown_until_ms: now + 10_000}}
    ]

    assert {:error, :relay_unavailable} = Selector.select(entries, now)
    assert {:error, :relay_unavailable} = Selector.select([], now)
  end
end
