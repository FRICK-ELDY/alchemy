defmodule WorldWeb.FederationControllerTest do
  use WorldWeb.ConnCase, async: false

  alias World.Federation
  alias World.Federation.ExhibitCache
  alias World.Rooms
  alias World.TestAuthHelpers

  @op_a "11111111-1111-4111-8111-111111111111"
  @op_b "22222222-2222-4222-8222-222222222222"

  setup do
    %{signer: signer} = TestAuthHelpers.install_test_auth!()
    prev_op = Application.get_env(:world, :operator)
    prev_local = Application.get_env(:world, :federation_allow_insecure_local_endpoints)
    prev_entry = Application.get_env(:world, :federation_public_entry_endpoint)

    ExhibitCache.clear_all()
    World.RateLimit.reset()

    Application.put_env(:world, :operator, %{
      operator_id: @op_b,
      display_name: "Mori Town",
      handle_domain: "mori.example"
    })

    Application.put_env(:world, :federation_allow_insecure_local_endpoints, false)
    Application.put_env(:world, :federation_public_entry_endpoint, nil)

    on_exit(fn ->
      ExhibitCache.clear_all()
      World.RateLimit.reset()
      Application.put_env(:world, :operator, prev_op)
      Application.put_env(:world, :federation_allow_insecure_local_endpoints, prev_local)
      Application.put_env(:world, :federation_public_entry_endpoint, prev_entry)
    end)

    %{signer: signer}
  end

  defp auth_conn(conn, signer, sub) do
    TestAuthHelpers.put_auth(conn, signer, sub)
  end

  describe "PUT /api/v1/rooms/:room_id/federated_exhibit" do
    test "allows only the room owner to toggle allow_federated_exhibit", %{
      conn: conn,
      signer: signer
    } do
      {:ok, room_id, _, _} = Rooms.create("fed-room-1", "owner-1", "public", "all_ages")

      # Non-owner gets 403
      conn_other =
        conn
        |> auth_conn(signer, "other-user")
        |> put("/api/v1/rooms/#{room_id}/federated_exhibit", %{
          "allow_federated_exhibit" => true
        })

      assert json_response(conn_other, 403)["error"] == "owner_only"

      # Invalid boolean gets 422
      conn_bad =
        build_conn()
        |> auth_conn(signer, "owner-1")
        |> put("/api/v1/rooms/#{room_id}/federated_exhibit", %{
          "allow_federated_exhibit" => "yes"
        })

      assert json_response(conn_bad, 422)["error"] == "invalid_federated_exhibit"

      # Owner toggles true -> false
      conn_on =
        build_conn()
        |> auth_conn(signer, "owner-1")
        |> put("/api/v1/rooms/#{room_id}/federated_exhibit", %{
          "allow_federated_exhibit" => true
        })

      assert json_response(conn_on, 200) == %{
               "room_id" => room_id,
               "allow_federated_exhibit" => true
             }

      conn_off =
        build_conn()
        |> auth_conn(signer, "owner-1")
        |> put("/api/v1/rooms/#{room_id}/federated_exhibit", %{
          "allow_federated_exhibit" => false
        })

      assert json_response(conn_off, 200) == %{
               "room_id" => room_id,
               "allow_federated_exhibit" => false
             }
    end
  end

  describe "GET /api/v1/federation/export/exhibits (B-side S2S)" do
    test "rejects missing credentials, /internal/* token, and user Bearer JWT; enforces publish_exhibits & suspended",
         %{conn: conn, signer: signer} do
      {:ok, room_id, _, _} =
        Rooms.create("mori-lamp", "owner-b", "public", "all_ages", display_name: "Lamp Studio")

      {:ok, true} = Rooms.set_allow_federated_exhibit(room_id, "owner-b", true)

      {:ok, _peer} =
        Federation.upsert_peer(%{
          operator_id: @op_a,
          display_name: "Ao Town",
          exhibit_endpoint: "https://world.ao.example/api/v1/federation/export/exhibits",
          entry_endpoint: "https://ao.example",
          publish_exhibits: false,
          inbound_token: "dedicated-s2s-token"
        })

      # 1. Missing headers -> 401
      assert json_response(get(conn, "/api/v1/federation/export/exhibits"), 401)["error"] ==
               "federation_unauthorized"

      # 2. Existing /internal/* token is NOT accepted -> 401
      conn_internal =
        build_conn()
        |> put_req_header("x-alchemy-internal-token", "dev-internal-token")
        |> get("/api/v1/federation/export/exhibits")

      assert json_response(conn_internal, 401)["error"] == "federation_unauthorized"

      # 3. User Bearer JWT is NOT accepted -> 401
      conn_user =
        build_conn()
        |> auth_conn(signer, "owner-b")
        |> get("/api/v1/federation/export/exhibits")

      assert json_response(conn_user, 401)["error"] == "federation_unauthorized"

      # 4. Valid dedicated S2S token but publish_exhibits=false -> 403
      conn_disabled =
        build_conn()
        |> put_req_header("x-alchemy-federation-operator-id", @op_a)
        |> put_req_header("x-alchemy-federation-token", "dedicated-s2s-token")
        |> get("/api/v1/federation/export/exhibits")

      assert json_response(conn_disabled, 403)["error"] == "federation_publish_disabled"

      # 5. Enable publish_exhibits -> 200 with minimal fields only
      {:ok, _} = Federation.set_flags(@op_a, %{publish_exhibits: true})

      conn_ok =
        build_conn()
        |> put_req_header("x-alchemy-federation-operator-id", @op_a)
        |> put_req_header("x-alchemy-federation-token", "dedicated-s2s-token")
        |> get("/api/v1/federation/export/exhibits")

      body = json_response(conn_ok, 200)
      assert body["operator_id"] == @op_b
      assert [%{"exhibit_id" => "mori-lamp", "title" => "Lamp Studio"} = ex] = body["exhibits"]
      refute Map.has_key?(ex, "owner_sub")
      refute Map.has_key?(ex, "room_key")
      refute Map.has_key?(ex, "wire_cap")
      refute Map.has_key?(ex, "active_host_sub")

      # 6. Suspended overrides publish_exhibits -> 403
      {:ok, _} = Federation.suspend_peer(@op_a)

      conn_susp =
        build_conn()
        |> put_req_header("x-alchemy-federation-operator-id", @op_a)
        |> put_req_header("x-alchemy-federation-token", "dedicated-s2s-token")
        |> get("/api/v1/federation/export/exhibits")

      assert json_response(conn_susp, 403)["error"] == "federation_peer_suspended"
    end
  end

  describe "GET /api/v1/federation/exhibits and /api/v1/rooms outage isolation (A-side)" do
    test "requires user auth, serves ETS cache, and never delays /api/v1/rooms when peer is unreachable",
         %{conn: conn, signer: signer} do
      # Unauthenticated -> 401
      assert conn |> get("/api/v1/federation/exhibits") |> json_response(401)

      # Register an unreachable peer (dead port) with receive_exhibits=true
      Application.put_env(:world, :federation_allow_insecure_local_endpoints, true)

      {:ok, _peer} =
        Federation.upsert_peer(%{
          operator_id: @op_b,
          display_name: "Dead Peer B",
          exhibit_endpoint: "http://127.0.0.1:9/api/v1/federation/export/exhibits",
          entry_endpoint: "http://127.0.0.1:4302",
          receive_exhibits: true,
          outbound_token: "tok"
        })

      {:ok, room_id, _, _} = Rooms.create("local-room", "user-a", "public", "all_ages")

      # Measure /api/v1/rooms and /api/v1/federation/exhibits — both must return immediately
      # without waiting on any outbound HTTP call to the dead peer.
      t0 = System.monotonic_time(:millisecond)

      rooms_resp =
        build_conn()
        |> auth_conn(signer, "user-a")
        |> get("/api/v1/rooms?mine=1")
        |> json_response(200)

      fed_resp =
        build_conn()
        |> auth_conn(signer, "user-a")
        |> get("/api/v1/federation/exhibits")
        |> json_response(200)

      elapsed_ms = System.monotonic_time(:millisecond) - t0

      assert Enum.any?(rooms_resp["rooms"], &(&1["room_id"] == room_id))
      assert fed_resp == %{"exhibits" => []}
      assert elapsed_ms < 500
    end
  end
end
