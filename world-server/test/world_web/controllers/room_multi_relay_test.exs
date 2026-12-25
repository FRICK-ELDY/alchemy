defmodule WorldWeb.RoomMultiRelayTest do
  @moduledoc """
  s-1118: Multi-relay selection, failover on down/429 overload, fail-closed 503 when all relays
  are unavailable, and `relay_id` claim binding in Allocation Token over the real HTTP stack.

  `async: false`: mutates global `World.Relay.HealthMonitor` state.
  """
  use WorldWeb.ConnCase, async: false

  alias World.AllocationToken
  alias World.Relay
  alias World.TestAuthHelpers

  @owner "a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1"
  @guest "b2b2b2b2-b2b2-b2b2-b2b2-b2b2b2b2b2b2"

  @multi_relays [
    %{
      relay_id: "relay-a",
      allocate_url: "http://127.0.0.1:7450/v1/allocate",
      connect_url: "tls/relay-a.example:7447",
      enabled: true,
      weight: 200
    },
    %{
      relay_id: "relay-b",
      allocate_url: "http://127.0.0.1:7451/v1/allocate",
      connect_url: "tls/relay-b.example:7448",
      enabled: true,
      weight: 100
    }
  ]

  setup do
    %{signer: signer} = TestAuthHelpers.install_test_auth!()
    prev_relays = Application.get_env(:world, :relays)
    assert :ok = Relay.reload(@multi_relays)

    on_exit(fn ->
      if is_nil(prev_relays) do
        Application.delete_env(:world, :relays)
      else
        Application.put_env(:world, :relays, prev_relays)
      end

      :ok = Relay.reload(:env)
    end)

    %{signer: signer}
  end

  defp token_params(extra \\ %{}) do
    Map.merge(
      %{
        role: "guest",
        session_pub: Base.url_encode64(:crypto.strong_rand_bytes(32), padding: false)
      },
      extra
    )
  end

  defp create_room!(signer, room_id) do
    build_conn()
    |> TestAuthHelpers.put_auth(signer, @owner)
    |> post("/api/v1/rooms", %{room_id: room_id, visibility: "public"})
    |> json_response(201)
  end

  test "issues Allocation Token bound to selected relay_id and endpoints", %{signer: signer} do
    create_room!(signer, "multi-ok")

    body =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @guest)
      |> post("/api/v1/rooms/multi-ok/tokens", token_params())
      |> json_response(200)

    assert body["relay_id"] == "relay-a"
    assert body["relay_allocate_url"] == "http://127.0.0.1:7450/v1/allocate"
    assert body["relay_connect_url"] == "tls/relay-a.example:7447"

    assert {:ok, claims} = AllocationToken.verify(body["allocation_token"])
    assert claims["relay_id"] == "relay-a"
    refute claims["relay_id"] == "relay-b"
  end

  test "fails over to secondary relay when primary is down", %{signer: signer} do
    create_room!(signer, "multi-failover-down")

    http_primary_down = fn url, _opts ->
      if String.contains?(url, "7450") do
        {:error, :econnrefused}
      else
        {:ok, %{status: 200, body: ~s({"ok":true}), latency_ms: 12}}
      end
    end

    assert :ok = Relay.check_all_now(http_fun: http_primary_down)

    body =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @guest)
      |> post("/api/v1/rooms/multi-failover-down/tokens", token_params())
      |> json_response(200)

    assert body["relay_id"] == "relay-b"
    assert body["relay_allocate_url"] == "http://127.0.0.1:7451/v1/allocate"
    assert body["relay_connect_url"] == "tls/relay-b.example:7448"

    assert {:ok, claims} = AllocationToken.verify(body["allocation_token"])
    assert claims["relay_id"] == "relay-b"
  end

  test "fails over to secondary relay when primary responds 429 overloaded", %{signer: signer} do
    create_room!(signer, "multi-failover-429")

    http_primary_429 = fn url, _opts ->
      if String.contains?(url, "7450") do
        {:ok,
         %{
           status: 429,
           body: ~s({"ok":false,"overloaded":true}),
           headers: %{"retry-after" => ["15"]}
         }}
      else
        {:ok, %{status: 200, body: ~s({"ok":true}), latency_ms: 10}}
      end
    end

    assert :ok = Relay.check_all_now(http_fun: http_primary_429)

    body =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @guest)
      |> post("/api/v1/rooms/multi-failover-429/tokens", token_params())
      |> json_response(200)

    assert body["relay_id"] == "relay-b"
    assert {:ok, claims} = AllocationToken.verify(body["allocation_token"])
    assert claims["relay_id"] == "relay-b"
  end

  test "fails closed with 503 and returns no credentials when all relays are unavailable", %{
    signer: signer
  } do
    create_room!(signer, "multi-all-down")

    http_all_down = fn _url, _opts -> {:error, :timeout} end
    assert :ok = Relay.check_all_now(http_fun: http_all_down)

    body =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @guest)
      |> post("/api/v1/rooms/multi-all-down/tokens", token_params())
      |> json_response(503)

    assert body == %{"error" => "relay_unavailable"}
    refute Map.has_key?(body, "token")
    refute Map.has_key?(body, "allocation_token")
    refute Map.has_key?(body, "room_key")
  end
end
