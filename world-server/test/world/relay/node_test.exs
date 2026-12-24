defmodule World.Relay.NodeTest do
  use ExUnit.Case, async: false

  alias World.Relay.Node

  setup do
    prev_relays = Application.get_env(:world, :relays)
    prev_id = Application.get_env(:world, :default_relay_id)
    prev_alloc = Application.get_env(:world, :default_relay_allocate_url)
    prev_conn = Application.get_env(:world, :default_relay_connect_url)

    on_exit(fn ->
      restore(:relays, prev_relays)
      restore(:default_relay_id, prev_id)
      restore(:default_relay_allocate_url, prev_alloc)
      restore(:default_relay_connect_url, prev_conn)
    end)

    :ok
  end

  defp restore(key, nil), do: Application.delete_env(:world, key)
  defp restore(key, val), do: Application.put_env(:world, key, val)

  test "falls back to legacy single-relay config when :relays is nil" do
    Application.put_env(:world, :relays, nil)
    Application.put_env(:world, :default_relay_id, "legacy-relay")
    Application.put_env(:world, :default_relay_allocate_url, "http://127.0.0.1:7450/v1/allocate")
    Application.put_env(:world, :default_relay_connect_url, "tls/127.0.0.1:7447")

    assert {:ok, [%Node{} = node]} = Node.load_from_env()
    assert node.relay_id == "legacy-relay"
    assert node.allocate_url == "http://127.0.0.1:7450/v1/allocate"
    assert node.connect_url == "tls/127.0.0.1:7447"
    assert node.health_url == "http://127.0.0.1:7450/health"
    assert node.enabled == true
    assert node.weight == 100
  end

  test "parses multi-relay list with string or atom keys and derives health_url" do
    raw = [
      %{
        "relay_id" => "relay-a",
        "allocate_url" => "https://relay-a.example:7450/v1/allocate",
        "connect_url" => "tls/relay-a.example:7447",
        "enabled" => true,
        "weight" => 200
      },
      %{
        relay_id: "relay-b",
        allocate_url: "http://127.0.0.1:7451/v1/allocate",
        connect_url: "tls/127.0.0.1:7448",
        health_url: "http://127.0.0.1:7451/custom-health",
        enabled: false,
        weight: 50
      }
    ]

    assert {:ok, [a, b]} = Node.parse_list(raw)
    assert a.relay_id == "relay-a"
    assert a.health_url == "https://relay-a.example:7450/health"
    assert a.weight == 200
    assert b.relay_id == "relay-b"
    assert b.health_url == "http://127.0.0.1:7451/custom-health"
    assert b.enabled == false
    assert b.weight == 50
  end

  test "rejects duplicate relay_id fail-closed" do
    raw = [
      %{
        relay_id: "relay-dup",
        allocate_url: "http://127.0.0.1:7450/v1/allocate",
        connect_url: "tls/127.0.0.1:7447"
      },
      %{
        relay_id: "relay-dup",
        allocate_url: "http://127.0.0.1:7451/v1/allocate",
        connect_url: "tls/127.0.0.1:7448"
      }
    ]

    assert {:error, {:duplicate_relay_id, "relay-dup"}} = Node.parse_list(raw)
  end

  test "rejects invalid relay_id, urls, enabled, and weight" do
    assert {:error, {:invalid_relay_id, "bad/id"}} =
             Node.parse(%{
               relay_id: "bad/id",
               allocate_url: "http://127.0.0.1:7450/v1/allocate",
               connect_url: "tls/127.0.0.1:7447"
             })

    assert {:error, {:invalid_http_url, "ftp://relay.example"}} =
             Node.parse(%{
               relay_id: "relay-a",
               allocate_url: "ftp://relay.example",
               connect_url: "tls/127.0.0.1:7447"
             })

    assert {:error, :missing_connect_url} =
             Node.parse(%{
               relay_id: "relay-a",
               allocate_url: "http://127.0.0.1:7450/v1/allocate"
             })

    assert {:error, {:invalid_weight, 0}} =
             Node.parse(%{
               relay_id: "relay-a",
               allocate_url: "http://127.0.0.1:7450/v1/allocate",
               connect_url: "tls/127.0.0.1:7447",
               weight: 0
             })

    assert {:error, {:invalid_enabled, "yes"}} =
             Node.parse(%{
               relay_id: "relay-a",
               allocate_url: "http://127.0.0.1:7450/v1/allocate",
               connect_url: "tls/127.0.0.1:7447",
               enabled: "yes"
             })

    for bad_url <- [
          "http://127.0.0.1:abc/v1/allocate",
          "http://127.0.0.1:0/v1/allocate",
          "http://127.0.0.1:99999/v1/allocate"
        ] do
      assert {:error, {:invalid_http_url, ^bad_url}} =
               Node.parse(%{
                 relay_id: "relay-a",
                 allocate_url: bad_url,
                 connect_url: "tls/127.0.0.1:7447"
               })
    end

    assert {:error, {:invalid_connect_url, "tls/127.0.0.1:7447\tbad"}} =
             Node.parse(%{
               relay_id: "relay-a",
               allocate_url: "http://127.0.0.1:7450/v1/allocate",
               connect_url: "tls/127.0.0.1:7447\tbad"
             })
  end
end
