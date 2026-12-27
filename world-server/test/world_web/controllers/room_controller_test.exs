defmodule WorldWeb.RoomControllerTest do
  use WorldWeb.ConnCase, async: false

  alias Ecto.Adapters.SQL.Sandbox
  alias World.HttpPop
  alias World.HttpPop.Nonce
  alias World.ManifestSealHash.Worker, as: SealHashWorker

  @seal_partitioner World.ManifestSealHash.Partitioner
  alias World.Rooms.Room
  alias World.TestAuthHelpers
  alias World.TestSpawnTicketHelpers
  alias World.Token.Keys, as: TokenKeys

  setup do
    %{signer: signer} = TestAuthHelpers.install_test_auth!()
    %{signer: spawn_signer} = TestSpawnTicketHelpers.install_test_assets_jwks!()
    %{signer: signer, spawn_signer: spawn_signer}
  end

  # x003e: every Room Token request must carry session_pub (base64url 32B).
  # Callers may pass a fixed `:session_pub` (x0081 HTTP PoP keeps matching priv).
  defp token_params(extra) when is_map(extra) do
    Map.put_new(
      extra,
      :session_pub,
      Base.url_encode64(:crypto.strong_rand_bytes(32), padding: false)
    )
  end

  defp with_spawn_ticket(body, spawn_signer, sub, room_id) do
    blake3 = body[:blake3] || body["blake3"]

    ticket =
      TestSpawnTicketHelpers.spawn_ticket(spawn_signer,
        sub: sub,
        room_id: room_id,
        blake3s: [blake3]
      )

    Map.put(body, :spawn_ticket, ticket)
  end

  test "rejects room create without auth", %{conn: conn} do
    conn = post(conn, "/api/v1/rooms", %{room_id: "noauth"})
    assert %{"error" => "missing_auth_token"} = json_response(conn, 401)
  end

  test "rejects room catalog without auth", %{conn: conn} do
    conn = get(conn, "/api/v1/rooms")
    assert %{"error" => "missing_auth_token"} = json_response(conn, 401)
  end

  test "room_key_epoch rejects auth JWT alone (x00d2)", %{conn: conn, signer: signer} do
    owner = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"

    assert %{"room_id" => "epoch-auth-jwt"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "epoch-auth-jwt", visibility: "public"})
             |> json_response(201)

    # Auth JWT is not a Room Token (`aud` / claims) — fail closed as invalid_room_token.
    denied =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> get("/api/v1/rooms/epoch-auth-jwt/room_key_epoch")

    assert %{"error" => "invalid_room_token"} = json_response(denied, 401)
  end

  test "room_key_epoch rejects room_id mismatch (x00d2)", %{conn: conn, signer: signer} do
    owner = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"

    assert %{"room_id" => "epoch-match-a"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "epoch-match-a", visibility: "public"})
             |> json_response(201)

    assert %{"room_id" => "epoch-match-b"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "epoch-match-b", visibility: "public"})
             |> json_response(201)

    %{"token" => token_a, "room_key_epoch" => epoch} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post("/api/v1/rooms/epoch-match-a/tokens", token_params(%{role: "guest"}))
      |> json_response(200)

    ok =
      build_conn()
      |> put_req_header("authorization", "Bearer #{token_a}")
      |> get("/api/v1/rooms/epoch-match-a/room_key_epoch")

    body = json_response(ok, 200)
    assert %{"room_id" => "epoch-match-a", "room_key_epoch" => ^epoch} = body
    # Guest Token must not learn denied_subs (#405).
    refute Map.has_key?(body, "denied_subs")

    mismatch =
      build_conn()
      |> put_req_header("authorization", "Bearer #{token_a}")
      |> get("/api/v1/rooms/epoch-match-b/room_key_epoch")

    assert %{"error" => "room_id_mismatch"} = json_response(mismatch, 403)
  end

  test "room_key_epoch rejects missing bearer (x00d2)", %{conn: conn} do
    denied = get(conn, "/api/v1/rooms/no-bearer/room_key_epoch")
    assert %{"error" => "missing_room_token"} = json_response(denied, 401)
  end

  # #308: Host Token alone stays dormant; mutating proof (or direct activate) goes live.
  defp activate_host!(signer, sub, room_id) do
    assert %{"role" => "host", "state" => "dormant"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, sub)
             |> post("/api/v1/rooms/#{room_id}/tokens", token_params(%{role: "host"}))
             |> json_response(200)

    assert {:ok, %{state: "active", active_host_sub: ^sub}} =
             World.Rooms.activate_as_host(room_id, sub)
  end

  test "lists visible rooms without secrets (x007c / x0080 active-only public)", %{
    conn: conn,
    signer: signer
  } do
    owner = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
    guest = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"

    assert %{"room_id" => "cat-public"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "cat-public", visibility: "public"})
             |> json_response(201)

    assert %{"room_id" => "cat-private"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "cat-private", visibility: "private"})
             |> json_response(201)

    # x0080 / #308: create + host token leave dormant — Public empty until host mutating proof.
    dormant_public =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> get("/api/v1/rooms")
      |> json_response(200)

    refute "cat-public" in Enum.map(dormant_public["rooms"], & &1["room_id"])

    assert %{"role" => "host", "state" => "dormant"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/cat-public/tokens", token_params(%{role: "host"}))
             |> json_response(200)

    token_only_public =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> get("/api/v1/rooms")
      |> json_response(200)

    refute "cat-public" in Enum.map(token_only_public["rooms"], & &1["room_id"])

    activate_host!(signer, owner, "cat-public")
    activate_host!(signer, owner, "cat-private")

    body =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> get("/api/v1/rooms")
      |> json_response(200)

    ids = Enum.map(body["rooms"], & &1["room_id"])
    assert "cat-public" in ids
    refute "cat-private" in ids

    public = Enum.find(body["rooms"], &(&1["room_id"] == "cat-public"))
    assert public["visibility"] == "public"
    assert public["owner_sub"] == owner
    assert public["role_hint"] == "joinable"
    assert public["state"] == "active"
    assert public["active_host_sub"] == owner
    refute Map.has_key?(public, "room_key")
    refute Map.has_key?(public, "wire_cap")
    refute Map.has_key?(public, "token")

    owner_body =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> get("/api/v1/rooms")
      |> json_response(200)

    owner_ids = Enum.map(owner_body["rooms"], & &1["room_id"])
    assert "cat-public" in owner_ids
    assert "cat-private" in owner_ids

    private = Enum.find(owner_body["rooms"], &(&1["room_id"] == "cat-private"))
    assert private["role_hint"] == "owner"

    mine_body =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> get("/api/v1/rooms?mine=1")
      |> json_response(200)

    assert mine_body["rooms"] == []
  end

  test "catalog keeps owned private room outside global public top-N (x007c)", %{
    conn: conn,
    signer: signer
  } do
    owner = "cccccccc-cccc-cccc-cccc-cccccccccccc"
    other = "dddddddd-dddd-dddd-dddd-dddddddddddd"

    assert %{"room_id" => "old-owned-priv"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "old-owned-priv", visibility: "private"})
             |> json_response(201)

    # Touch many newer public rooms so a naive ORDER BY LIMIT would drop old private.
    for i <- 1..5 do
      assert %{"room_id" => _} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, other)
               |> post("/api/v1/rooms", %{
                 room_id: "newer-pub-#{i}",
                 visibility: "public"
               })
               |> json_response(201)
    end

    # x0080: dormant owned rooms appear on mine=1, not Public projection.
    mine =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> get("/api/v1/rooms?mine=1")
      |> json_response(200)

    assert "old-owned-priv" in Enum.map(mine["rooms"], & &1["room_id"])

    activate_host!(signer, owner, "old-owned-priv")

    body =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> get("/api/v1/rooms")
      |> json_response(200)

    ids = Enum.map(body["rooms"], & &1["room_id"])
    assert "old-owned-priv" in ids
  end

  test "catalog includes friends room for friend viewer and omits for stranger (x007c)", %{
    conn: conn,
    signer: signer
  } do
    owner = "eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee"
    friend = "ffffffff-ffff-ffff-ffff-ffffffffffff"
    stranger = "99999999-9999-9999-9999-999999999999"

    previous = Application.get_env(:world, :auth_access_stub)

    on_exit(fn ->
      Application.put_env(:world, :auth_access_stub, previous)
    end)

    Application.put_env(:world, :auth_access_stub, fn
      ^owner, ^friend, "friends" -> true
      ^owner, ^stranger, "friends" -> false
      _, _, _ -> false
    end)

    assert %{"room_id" => "friends-cat"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "friends-cat", visibility: "friends"})
             |> json_response(201)

    activate_host!(signer, owner, "friends-cat")

    friend_ids =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, friend)
      |> get("/api/v1/rooms")
      |> json_response(200)
      |> Map.fetch!("rooms")
      |> Enum.map(& &1["room_id"])

    assert "friends-cat" in friend_ids

    stranger_ids =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, stranger)
      |> get("/api/v1/rooms")
      |> json_response(200)
      |> Map.fetch!("rooms")
      |> Enum.map(& &1["room_id"])

    refute "friends-cat" in stranger_ids
  end

  test "rejects room create when owner cap is exceeded (x0071)", %{conn: conn, signer: signer} do
    previous = Application.get_env(:world, :max_rooms_per_owner)
    Application.put_env(:world, :max_rooms_per_owner, 1)

    on_exit(fn ->
      case previous do
        nil -> Application.delete_env(:world, :max_rooms_per_owner)
        value -> Application.put_env(:world, :max_rooms_per_owner, value)
      end
    end)

    sub = "66666666-6666-6666-6666-666666666666"

    assert %{"room_id" => "cap-http-1"} =
             conn
             |> TestAuthHelpers.put_auth(signer, sub)
             |> post("/api/v1/rooms", %{room_id: "cap-http-1"})
             |> json_response(201)

    conn =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, sub)
      |> post("/api/v1/rooms", %{room_id: "cap-http-2"})

    assert %{"error" => "room_cap_exceeded"} = json_response(conn, 403)
  end

  test "creates room and issues host token to owner", %{conn: conn, signer: signer} do
    sub = "22222222-2222-2222-2222-222222222222"
    conn = TestAuthHelpers.put_auth(conn, signer, sub)
    conn = post(conn, "/api/v1/rooms", %{room_id: "local"})
    assert %{"room_id" => "local", "owner_sub" => ^sub} = json_response(conn, 201)

    conn =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, sub)
      |> post(
        "/api/v1/rooms/local/tokens",
        token_params(%{role: "host", sub: "ignored-body-sub"})
      )

    body = json_response(conn, 200)
    assert is_binary(body["token"])
    assert body["room_id"] == "local"
    assert body["role"] == "host"
    assert body["sub"] == sub
    assert body["expires_in"] > 0

    assert {:ok, claims} = World.Token.verify(body["token"])
    assert is_binary(claims["cnf"]["spk"])
  end

  test "token without session_pub is rejected", %{conn: conn, signer: signer} do
    sub = "22222222-2222-2222-2222-222222222222"

    conn =
      conn
      |> TestAuthHelpers.put_auth(signer, sub)
      |> post("/api/v1/rooms", %{room_id: "nocnf"})

    assert %{"room_id" => "nocnf"} = json_response(conn, 201)

    conn =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, sub)
      |> post("/api/v1/rooms/nocnf/tokens", %{role: "host"})

    assert %{"error" => "invalid_session_pub"} = json_response(conn, 422)
  end

  test "token on missing room does not create or grant host", %{signer: signer} do
    guest = "33333333-3333-3333-3333-333333333333"

    conn =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> post("/api/v1/rooms/ghost/tokens", token_params(%{role: "guest"}))

    assert %{"error" => "room_not_found"} = json_response(conn, 404)

    conn =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> post("/api/v1/rooms/ghost/tokens", token_params(%{role: "host"}))

    assert %{"error" => "room_not_found"} = json_response(conn, 404)
  end

  test "non-owner cannot issue host token", %{conn: conn, signer: signer} do
    owner = "22222222-2222-2222-2222-222222222222"
    guest = "33333333-3333-3333-3333-333333333333"

    conn =
      conn
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post("/api/v1/rooms", %{room_id: "owned"})

    assert %{"room_id" => "owned"} = json_response(conn, 201)

    conn =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> post("/api/v1/rooms/owned/tokens", token_params(%{role: "host"}))

    assert %{"error" => "host_role_forbidden"} = json_response(conn, 403)

    conn =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> post("/api/v1/rooms/owned/tokens", token_params(%{role: "guest"}))

    body = json_response(conn, 200)
    assert body["role"] == "guest"
    assert body["sub"] == guest
    # x004e: wire_cap + Allocation Token for Relay Agent
    assert is_binary(body["wire_cap"]) and body["wire_cap"] != ""
    assert is_binary(body["allocation_token"]) and body["allocation_token"] != ""
    assert {:ok, alloc_claims} = World.AllocationToken.verify(body["allocation_token"])
    assert alloc_claims["aud"] == "alchemy-relay"
    assert alloc_claims["wire_cap"] == body["wire_cap"]
    assert alloc_claims["role"] == "guest"
    # x007a: room_jti correlates with Room Token jti
    assert {:ok, room_claims} = World.Token.verify(body["token"])
    assert alloc_claims["room_jti"] == room_claims["jti"]
    assert alloc_claims["jti"] != room_claims["jti"]
    # x0069: room_key is URL-safe base64 of 32 bytes; not in Allocation JWT
    assert is_binary(body["room_key"]) and body["room_key"] != ""
    assert {:ok, room_key_raw} = Base.url_decode64(body["room_key"], padding: false)
    assert byte_size(room_key_raw) == 32
    refute Map.has_key?(alloc_claims, "room_key")
    # x007e: epoch accompanies room_key (also absent from Allocation JWT)
    assert body["room_key_epoch"] == 0
    refute Map.has_key?(alloc_claims, "room_key_epoch")

    # x0155: WT ticket + wt_endpoint; aud === wt_endpoint (normalized); renewable_until > exp
    assert is_binary(body["wt_ticket"]) and body["wt_ticket"] != ""
    assert is_binary(body["wt_endpoint"]) and body["wt_endpoint"] != ""
    assert body["wt_endpoint"] == World.WtTicket.normalize_endpoint(body["wt_endpoint"])
    assert {:ok, wt_claims} = World.WtTicket.verify(body["wt_ticket"])
    assert wt_claims["aud"] == body["wt_endpoint"]
    assert wt_claims["role"] == "guest"
    assert wt_claims["room_id"] == "owned"
    assert wt_claims["wire_cap"] == body["wire_cap"]
    assert wt_claims["sub"] == guest
    assert wt_claims["renewable_until"] > wt_claims["exp"]
    refute wt_claims["aud"] == "alchemy-wt-gateway"

    # Same room → same room_key / epoch on re-issue (no rotate)
    body2 =
      conn
      |> post("/api/v1/rooms/owned/tokens", token_params(%{role: "guest"}))
      |> json_response(200)

    assert body2["room_key"] == body["room_key"]
    assert body2["room_key_epoch"] == body["room_key_epoch"]
    # No grace yet → host Token also omits prev
    refute Map.has_key?(body2, "room_key_prev")
  end

  test "host token omits wt_ticket and wt_endpoint (x0155 fail-closed)", %{
    conn: conn,
    signer: signer
  } do
    owner = "a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1"
    room = "wt-host-omit"

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    activate_host!(signer, owner, room)

    body =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post("/api/v1/rooms/#{room}/tokens", token_params(%{role: "host"}))
      |> json_response(200)

    assert body["role"] == "host"
    assert is_binary(body["token"]) and body["token"] != ""
    refute Map.has_key?(body, "wt_ticket")
    refute Map.has_key?(body, "wt_endpoint")
  end

  test "guest token with unconfigured wt_endpoint is 500 and counts issue errors (x0155)", %{
    conn: conn,
    signer: signer
  } do
    owner = "b2b2b2b2-b2b2-b2b2-b2b2-b2b2b2b2b2b2"
    guest = "c3c3c3c3-c3c3-c3c3-c3c3-c3c3c3c3c3c3"
    room = "wt-endpoint-miss"
    previous = Application.fetch_env!(:world, :wt_endpoint)

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    errors_before = World.Metrics.get(:token_issue_errors_total)

    try do
      Application.put_env(:world, :wt_endpoint, "   ")

      body =
        build_conn()
        |> TestAuthHelpers.put_auth(signer, guest)
        |> post("/api/v1/rooms/#{room}/tokens", token_params(%{role: "guest"}))
        |> json_response(500)

      assert body == %{"error" => "wt_endpoint_unconfigured"}
      refute Map.has_key?(body, "token")
      refute Map.has_key?(body, "wt_ticket")
      assert World.Metrics.get(:token_issue_errors_total) == errors_before + 1
    after
      Application.put_env(:world, :wt_endpoint, previous)
    end
  end

  test "after leave, stranger cannot host; owner reclaims via handover nil (advisory)", %{
    conn: conn,
    signer: signer
  } do
    owner = "a0a0a0a0-a0a0-a0a0-a0a0-a0a0a0a0a0a0"
    stranger = "b0b0b0b0-b0b0-b0b0-b0b0-b0b0b0b0b0b0"
    eligible = "c0c0c0c0-c0c0-c0c0-c0c0-c0c0c0c0c0c0"
    room = "adv-leave-hijack"

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    activate_host!(signer, owner, room)

    assert %{"state" => "dormant", "active_host_sub" => nil, "handover_candidate_sub" => nil} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/handover", %{target_sub: nil})
             |> json_response(200)

    # Stranger (not eligible) cannot mint host Token or be nominated.
    assert %{"error" => "host_role_forbidden"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, stranger)
             |> post("/api/v1/rooms/#{room}/tokens", token_params(%{role: "host"}))
             |> json_response(403)

    assert %{"error" => "invalid_target"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/handover", %{target_sub: stranger})
             |> json_response(422)

    assert %{"error" => "takeover_forbidden"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, stranger)
             |> post("/api/v1/rooms/#{room}/takeover", %{})
             |> json_response(403)

    # Simulate eligible claim, then owner explicit reclaim (handover nil) + host Token.
    assert {:ok, _} = World.Rooms.set_eligible_host_subs(room, owner, [eligible])

    assert %{"state" => "dormant", "active_host_sub" => ^eligible} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, eligible)
             |> post("/api/v1/rooms/#{room}/takeover", %{})
             |> json_response(200)

    assert %{"error" => "host_role_forbidden"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/tokens", token_params(%{role: "host"}))
             |> json_response(403)

    assert %{"state" => "dormant", "active_host_sub" => nil} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/handover", %{target_sub: nil})
             |> json_response(200)

    assert %{"role" => "host"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/tokens", token_params(%{role: "host"}))
             |> json_response(200)

    assert {:ok, %World.Rooms.Room{active_host_sub: ^owner, state: "active"}} =
             World.Rooms.activate_as_host(room, owner)
  end

  test "host Token carries RoomKeyGrace prev after rotate; guest does not (x007e)", %{
    conn: conn,
    signer: signer
  } do
    owner = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"

    assert %{"room_id" => "grace-tok"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "grace-tok", visibility: "public"})
             |> json_response(201)

    before =
      conn
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post("/api/v1/rooms/grace-tok/tokens", token_params(%{role: "host"}))
      |> json_response(200)

    assert before["room_key_epoch"] == 0
    refute Map.has_key?(before, "room_key_prev")

    assert {:ok, 1} = World.Rooms.rotate_room_key("grace-tok", owner)

    host_body =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post("/api/v1/rooms/grace-tok/tokens", token_params(%{role: "host"}))
      |> json_response(200)

    assert host_body["room_key_epoch"] == 1
    assert host_body["room_key"] != before["room_key"]
    assert host_body["room_key_prev"] == before["room_key"]
    assert host_body["room_key_prev_epoch"] == 0

    guest_body =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post("/api/v1/rooms/grace-tok/tokens", token_params(%{role: "guest"}))
      |> json_response(200)

    assert guest_body["room_key_epoch"] == 1
    refute Map.has_key?(guest_body, "room_key_prev")
    refute Map.has_key?(guest_body, "room_key_prev_epoch")
  end

  test "csr_pem yields mtls with forced guest CN when CA configured", %{
    conn: conn,
    signer: signer
  } do
    openssl = mtls_test_openssl()
    tmp = Path.join(System.tmp_dir!(), "world-mtls-ctrl-#{System.unique_integer([:positive])}")
    File.mkdir_p!(tmp)
    on_exit(fn -> File.rm_rf(tmp) end)

    ca_key = Path.join(tmp, "ca-key.pem")
    ca_cert = Path.join(tmp, "ca-cert.pem")

    {_, 0} =
      System.cmd(
        openssl,
        [
          "req",
          "-x509",
          "-newkey",
          "rsa:2048",
          "-nodes",
          "-keyout",
          ca_key,
          "-out",
          ca_cert,
          "-days",
          "1",
          "-subj",
          "/CN=alchemy-test-client-ca"
        ],
        stderr_to_stdout: true
      )

    Application.put_env(:world, :mtls_ca_cert_path, ca_cert)
    Application.put_env(:world, :mtls_ca_key_path, ca_key)
    Application.put_env(:world, :mtls_work_dir, Path.join(tmp, "work"))
    Application.put_env(:world, :openssl_bin, openssl)

    on_exit(fn ->
      Application.delete_env(:world, :mtls_ca_cert_path)
      Application.delete_env(:world, :mtls_ca_key_path)
      Application.delete_env(:world, :mtls_work_dir)
      Application.delete_env(:world, :openssl_bin)
    end)

    owner = "22222222-2222-2222-2222-222222222222"
    guest = "33333333-3333-3333-3333-333333333333"

    assert %{"room_id" => "mtls-room"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "mtls-room"})
             |> json_response(201)

    key = Path.join(tmp, "client.key.pem")
    csr_path = Path.join(tmp, "client.csr.pem")

    {_, 0} =
      System.cmd(
        openssl,
        [
          "req",
          "-newkey",
          "rsa:2048",
          "-nodes",
          "-keyout",
          key,
          "-out",
          csr_path,
          "-subj",
          "/CN=alchemy-core"
        ],
        stderr_to_stdout: true
      )

    csr_pem = File.read!(csr_path)

    body =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> post(
        "/api/v1/rooms/mtls-room/tokens",
        token_params(%{role: "guest", csr_pem: csr_pem})
      )
      |> json_response(200)

    assert is_binary(body["allocation_token"])
    assert %{"client_cert_pem" => cert, "ca_cert_pem" => ca, "expires_at" => exp} = body["mtls"]
    assert String.contains?(cert, "BEGIN CERTIFICATE")
    assert String.contains?(ca, "BEGIN CERTIFICATE")
    assert is_binary(exp)

    issued = Path.join(tmp, "issued.pem")
    File.write!(issued, cert)

    {subject, 0} =
      System.cmd(openssl, ["x509", "-in", issued, "-noout", "-subject"], stderr_to_stdout: true)

    assert subject =~ "alchemy-guest"
    refute subject =~ "alchemy-core"
  end

  test "csr_pem without CA is ignored (token without mtls)", %{conn: conn, signer: signer} do
    Application.delete_env(:world, :mtls_ca_cert_path)
    Application.delete_env(:world, :mtls_ca_key_path)
    Application.delete_env(:world, :mtls_ca_cert_pem)
    Application.delete_env(:world, :mtls_ca_key_pem)

    owner = "22222222-2222-2222-2222-222222222222"

    assert %{"room_id" => "nocacert"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "nocacert"})
             |> json_response(201)

    body =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/nocacert/tokens",
        token_params(%{
          role: "guest",
          csr_pem: "-----BEGIN CERTIFICATE REQUEST-----\nMIIB\n-----END CERTIFICATE REQUEST-----"
        })
      )
      |> json_response(200)

    assert is_binary(body["token"])
    refute Map.has_key?(body, "mtls")
  end

  test "health and jwks", %{conn: conn} do
    conn = get(conn, "/health")
    assert %{"status" => "ok"} = json_response(conn, 200)

    conn = get(build_conn(), "/.well-known/jwks.json")
    assert %{"keys" => [%{"kty" => "RSA", "kid" => _kid}]} = json_response(conn, 200)
  end

  test "ready checks repo keys and seal port", %{conn: conn} do
    conn = get(conn, "/ready")

    assert %{
             "status" => "ok",
             "service" => "world-server",
             "checks" => %{"repo" => "ok", "keys" => "ok", "port" => "ok"}
           } = json_response(conn, 200)
  end

  test "ready returns 503 when repo is down", %{conn: conn} do
    stop_repo!()

    assert %{
             "status" => "not_ready",
             "checks" => %{"repo" => "error", "keys" => "ok", "port" => "ok"}
           } = json_response(get(conn, "/ready"), 503)
  after
    restart_repo!()
  end

  test "ready returns 503 when seal port pool is down", %{conn: conn} do
    :ok = Supervisor.terminate_child(World.Supervisor, @seal_partitioner)

    assert %{
             "status" => "not_ready",
             "checks" => %{"repo" => "ok", "keys" => "ok", "port" => "error"}
           } = json_response(get(conn, "/ready"), 503)
  after
    restart_seal_port!()
  end

  test "ready returns 503 when Keys is down", %{conn: conn} do
    :ok = Supervisor.terminate_child(World.Supervisor, TokenKeys)

    assert %{
             "status" => "not_ready",
             "checks" => %{"repo" => "ok", "keys" => "error", "port" => "ok"}
           } = json_response(get(conn, "/ready"), 503)
  after
    restart_keys!()
  end

  test "seal port ready? stays true while one partition GenServer is suspended" do
    pid = GenServer.whereis(SealHashWorker.via(0))
    :sys.suspend(pid)

    try do
      assert SealHashWorker.ready?()
    after
      :sys.resume(pid)
    end
  end

  test "conflict on duplicate room", %{conn: conn, signer: signer} do
    conn = TestAuthHelpers.put_auth(conn, signer)

    assert %{"room_id" => "dup"} =
             json_response(post(conn, "/api/v1/rooms", %{room_id: "dup"}), 201)

    conn =
      build_conn()
      |> TestAuthHelpers.put_auth(signer)
      |> post("/api/v1/rooms", %{room_id: "dup"})

    assert %{"error" => "room_already_exists"} = json_response(conn, 409)
  end

  test "friends visibility forbids non-friend guest", %{conn: conn, signer: signer} do
    owner = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
    guest = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"

    previous = Application.get_env(:world, :auth_access_stub)

    on_exit(fn ->
      Application.put_env(:world, :auth_access_stub, previous)
    end)

    Application.put_env(:world, :auth_access_stub, fn ^owner, ^guest, "friends" -> false end)

    assert %{"visibility" => "friends"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "friends-room", visibility: "friends"})
             |> json_response(201)

    conn =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> post("/api/v1/rooms/friends-room/tokens", token_params(%{role: "guest"}))

    assert %{"error" => "visibility_forbidden"} = json_response(conn, 403)
  end

  test "private visibility allows owner host token only", %{conn: conn, signer: signer} do
    owner = "cccccccc-cccc-cccc-cccc-cccccccccccc"
    guest = "dddddddd-dddd-dddd-dddd-dddddddddddd"

    assert %{"visibility" => "private"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "priv", visibility: "private"})
             |> json_response(201)

    assert %{"role" => "host"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/priv/tokens", token_params(%{role: "host"}))
             |> json_response(200)

    assert %{"error" => "visibility_forbidden"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest)
             |> post("/api/v1/rooms/priv/tokens", token_params(%{role: "guest"}))
             |> json_response(403)
  end

  test "lan visibility rejects cf-connecting-ip path", %{conn: conn, signer: signer} do
    owner = "eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee"
    guest = "ffffffff-ffff-ffff-ffff-ffffffffffff"

    assert %{"visibility" => "lan"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "lan1", visibility: "lan"})
             |> json_response(201)

    assert %{"error" => "lan_required"} =
             build_conn()
             |> Map.put(:remote_ip, {192, 168, 0, 5})
             |> Plug.Conn.put_req_header("cf-connecting-ip", "203.0.113.1")
             |> TestAuthHelpers.put_auth(signer, guest)
             |> post("/api/v1/rooms/lan1/tokens", token_params(%{role: "guest"}))
             |> json_response(403)
  end

  test "host_keys issues attestation for owner host token", %{conn: conn, signer: signer} do
    sub = "22222222-2222-2222-2222-222222222222"
    host_pub = :crypto.strong_rand_bytes(32) |> Base.url_encode64(padding: false)
    {pub, priv} = TestAuthHelpers.session_keypair()

    conn =
      conn
      |> TestAuthHelpers.put_auth(signer, sub)
      |> post("/api/v1/rooms", %{room_id: "attest"})

    assert %{"room_id" => "attest"} = json_response(conn, 201)

    assert %{"token" => host_token, "state" => "dormant"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, sub)
             |> post(
               "/api/v1/rooms/attest/tokens",
               token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
             )
             |> json_response(200)

    body =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/attest/host_keys",
        %{host_pub: host_pub}
      )
      |> json_response(200)

    assert is_binary(body["attestation"])
    assert body["expires_in"] > 0
    assert body["room_id"] == "attest"
    assert body["host_generation"] == 1

    # #308: first host_keys promotes dormant → live Public session.
    assert {:ok, %{state: "active", active_host_sub: ^sub}} = World.Rooms.get("attest")

    # Same pub → same generation; different pub → bump (x003a).
    body2 =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/attest/host_keys",
        %{host_pub: host_pub}
      )
      |> json_response(200)

    assert body2["host_generation"] == 1

    other_pub = :crypto.strong_rand_bytes(32) |> Base.url_encode64(padding: false)

    body3 =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/attest/host_keys",
        %{host_pub: other_pub}
      )
      |> json_response(200)

    assert body3["host_generation"] == 2
  end

  test "host_keys rejects guest token", %{conn: conn, signer: signer} do
    owner = "22222222-2222-2222-2222-222222222222"
    guest = "33333333-3333-3333-3333-333333333333"
    host_pub = :crypto.strong_rand_bytes(32) |> Base.url_encode64(padding: false)

    conn
    |> TestAuthHelpers.put_auth(signer, owner)
    |> post("/api/v1/rooms", %{room_id: "guest-deny"})
    |> json_response(201)

    %{"token" => guest_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> post("/api/v1/rooms/guest-deny/tokens", token_params(%{role: "guest"}))
      |> json_response(200)

    # Guest fails role check before PoP — no PoP headers required.
    conn =
      build_conn()
      |> put_req_header("authorization", "Bearer #{guest_token}")
      |> post("/api/v1/rooms/guest-deny/host_keys", %{host_pub: host_pub})

    assert %{"error" => "host_role_required"} = json_response(conn, 403)
  end

  test "host_keys rejects host token without PoP (x0081)", %{conn: conn, signer: signer} do
    sub = "22222222-2222-2222-2222-222222222222"
    host_pub = :crypto.strong_rand_bytes(32) |> Base.url_encode64(padding: false)

    conn
    |> TestAuthHelpers.put_auth(signer, sub)
    |> post("/api/v1/rooms", %{room_id: "pop-deny"})
    |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, sub)
      |> post("/api/v1/rooms/pop-deny/tokens", token_params(%{role: "host"}))
      |> json_response(200)

    assert %{"error" => "pop_required"} =
             build_conn()
             |> put_req_header("authorization", "Bearer #{host_token}")
             |> post("/api/v1/rooms/pop-deny/host_keys", %{host_pub: host_pub})
             |> json_response(401)
  end

  test "host_keys rejects bad PoP sig, skew, and cnf.spk mismatch (x0081)", %{
    conn: conn,
    signer: signer
  } do
    sub = "22222222-2222-2222-2222-222222222222"
    host_pub = :crypto.strong_rand_bytes(32) |> Base.url_encode64(padding: false)
    path = "/api/v1/rooms/pop-bad/host_keys"
    body_map = %{host_pub: host_pub}
    raw = Jason.encode!(body_map)

    conn
    |> TestAuthHelpers.put_auth(signer, sub)
    |> post("/api/v1/rooms", %{room_id: "pop-bad"})
    |> json_response(201)

    {pub, priv} = TestAuthHelpers.session_keypair()

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, sub)
      |> post(
        "/api/v1/rooms/pop-bad/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    # Wrong signature bytes → 401 (API maps all PoP failures to pop_required).
    assert %{"error" => "pop_required"} =
             build_conn()
             |> put_req_header("authorization", "Bearer #{host_token}")
             |> put_req_header("x-alchemy-pop-ts", Integer.to_string(System.system_time(:second)))
             |> put_req_header(
               "x-alchemy-pop-nonce",
               Base.url_encode64(:crypto.strong_rand_bytes(16), padding: false)
             )
             |> put_req_header(
               "x-alchemy-pop-sig",
               Base.url_encode64(:crypto.strong_rand_bytes(64), padding: false)
             )
             |> put_req_header("content-type", "application/json")
             |> Phoenix.ConnTest.dispatch(WorldWeb.Endpoint, :post, path, raw)
             |> json_response(401)

    # Skew exceeded (±60s default).
    stale_ts = System.system_time(:second) - 120
    stale_nonce = Base.url_encode64(:crypto.strong_rand_bytes(16), padding: false)
    msg = HttpPop.signing_bytes("POST", path, stale_ts, stale_nonce, raw)
    stale_sig = :crypto.sign(:eddsa, :none, msg, [priv, :ed25519])

    assert %{"error" => "pop_required"} =
             build_conn()
             |> put_req_header("authorization", "Bearer #{host_token}")
             |> put_req_header("x-alchemy-pop-ts", Integer.to_string(stale_ts))
             |> put_req_header("x-alchemy-pop-nonce", stale_nonce)
             |> put_req_header("x-alchemy-pop-sig", Base.url_encode64(stale_sig, padding: false))
             |> put_req_header("content-type", "application/json")
             |> Phoenix.ConnTest.dispatch(WorldWeb.Endpoint, :post, path, raw)
             |> json_response(401)

    # Valid PoP key that is not the Token cnf.spk.
    {_other_pub, other_priv} = TestAuthHelpers.session_keypair()

    assert %{"error" => "pop_required"} =
             build_conn()
             |> TestAuthHelpers.put_host_pop(host_token, other_priv, "POST", path, raw)
             |> put_req_header("content-type", "application/json")
             |> Phoenix.ConnTest.dispatch(WorldWeb.Endpoint, :post, path, raw)
             |> json_response(401)
  end

  test "host_keys rejects PoP nonce replay within skew (x00d4)", %{conn: conn, signer: signer} do
    sub = "22222222-2222-2222-2222-222222222222"
    host_pub = :crypto.strong_rand_bytes(32) |> Base.url_encode64(padding: false)
    path = "/api/v1/rooms/pop-replay/host_keys"
    body_map = %{host_pub: host_pub}
    raw = Jason.encode!(body_map)

    conn
    |> TestAuthHelpers.put_auth(signer, sub)
    |> post("/api/v1/rooms", %{room_id: "pop-replay"})
    |> json_response(201)

    {pub, priv} = TestAuthHelpers.session_keypair()

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, sub)
      |> post(
        "/api/v1/rooms/pop-replay/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    {:ok, claims} = Joken.peek_claims(host_token)
    jti = claims["jti"]

    ts = System.system_time(:second)
    nonce = Base.url_encode64(:crypto.strong_rand_bytes(16), padding: false)
    msg = HttpPop.signing_bytes("POST", path, ts, nonce, raw)
    sig = :crypto.sign(:eddsa, :none, msg, [priv, :ed25519])
    sig_b64 = Base.url_encode64(sig, padding: false)

    first =
      build_conn()
      |> put_req_header("authorization", "Bearer #{host_token}")
      |> put_req_header("x-alchemy-pop-ts", Integer.to_string(ts))
      |> put_req_header("x-alchemy-pop-nonce", nonce)
      |> put_req_header("x-alchemy-pop-sig", sig_b64)
      |> put_req_header("content-type", "application/json")
      |> Phoenix.ConnTest.dispatch(WorldWeb.Endpoint, :post, path, raw)

    assert %{"attestation" => _, "room_id" => "pop-replay"} = json_response(first, 200)
    assert {:ok, exp} = Nonce.consume_exp(jti, nonce)
    assert exp == ts + HttpPop.skew_secs()

    assert %{"error" => "pop_required"} =
             build_conn()
             |> put_req_header("authorization", "Bearer #{host_token}")
             |> put_req_header("x-alchemy-pop-ts", Integer.to_string(ts))
             |> put_req_header("x-alchemy-pop-nonce", nonce)
             |> put_req_header("x-alchemy-pop-sig", sig_b64)
             |> put_req_header("content-type", "application/json")
             |> Phoenix.ConnTest.dispatch(WorldWeb.Endpoint, :post, path, raw)
             |> json_response(401)
  end

  test "host_keys keeps future-ts PoP nonce until pop_ts+skew (x00d4)", %{
    conn: conn,
    signer: signer
  } do
    sub = "22222222-2222-2222-2222-222222222222"
    host_pub = :crypto.strong_rand_bytes(32) |> Base.url_encode64(padding: false)
    path = "/api/v1/rooms/pop-future-replay/host_keys"
    body_map = %{host_pub: host_pub}
    raw = Jason.encode!(body_map)
    skew = HttpPop.skew_secs()

    conn
    |> TestAuthHelpers.put_auth(signer, sub)
    |> post("/api/v1/rooms", %{room_id: "pop-future-replay"})
    |> json_response(201)

    {pub, priv} = TestAuthHelpers.session_keypair()

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, sub)
      |> post(
        "/api/v1/rooms/pop-future-replay/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    {:ok, claims} = Joken.peek_claims(host_token)
    jti = claims["jti"]

    claim_now = System.system_time(:second)
    # Host clock ahead: still inside ±skew. Regression body is exp==ts+skew
    # (not claim_now+skew); see also World.HttpPop.NonceTest.
    ts = claim_now + skew - 5
    nonce = Base.url_encode64(:crypto.strong_rand_bytes(16), padding: false)
    msg = HttpPop.signing_bytes("POST", path, ts, nonce, raw)
    sig = :crypto.sign(:eddsa, :none, msg, [priv, :ed25519])
    sig_b64 = Base.url_encode64(sig, padding: false)

    first =
      build_conn()
      |> put_req_header("authorization", "Bearer #{host_token}")
      |> put_req_header("x-alchemy-pop-ts", Integer.to_string(ts))
      |> put_req_header("x-alchemy-pop-nonce", nonce)
      |> put_req_header("x-alchemy-pop-sig", sig_b64)
      |> put_req_header("content-type", "application/json")
      |> Phoenix.ConnTest.dispatch(WorldWeb.Endpoint, :post, path, raw)

    assert %{"attestation" => _, "room_id" => "pop-future-replay"} = json_response(first, 200)
    assert {:ok, exp} = Nonce.consume_exp(jti, nonce)
    assert exp == ts + skew
    assert exp > claim_now + skew + 1

    # force_prune at wall "now" does not simulate old claim-relative expiry
    # (claim_now+skew is still in the future). It only checks we did not store a
    # short-lived exp that is already past.
    assert :ok = Nonce.force_prune_expired!()
    assert {:ok, ^exp} = Nonce.consume_exp(jti, nonce)

    assert %{"error" => "pop_required"} =
             build_conn()
             |> put_req_header("authorization", "Bearer #{host_token}")
             |> put_req_header("x-alchemy-pop-ts", Integer.to_string(ts))
             |> put_req_header("x-alchemy-pop-nonce", nonce)
             |> put_req_header("x-alchemy-pop-sig", sig_b64)
             |> put_req_header("content-type", "application/json")
             |> Phoenix.ConnTest.dispatch(WorldWeb.Endpoint, :post, path, raw)
             |> json_response(401)
  end

  test "host_keys rejects missing PoP nonce (x00d4)", %{conn: conn, signer: signer} do
    sub = "22222222-2222-2222-2222-222222222222"
    host_pub = :crypto.strong_rand_bytes(32) |> Base.url_encode64(padding: false)
    path = "/api/v1/rooms/pop-nononce/host_keys"
    body_map = %{host_pub: host_pub}
    raw = Jason.encode!(body_map)

    conn
    |> TestAuthHelpers.put_auth(signer, sub)
    |> post("/api/v1/rooms", %{room_id: "pop-nononce"})
    |> json_response(201)

    {pub, priv} = TestAuthHelpers.session_keypair()

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, sub)
      |> post(
        "/api/v1/rooms/pop-nononce/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    ts = System.system_time(:second)
    # Sign as if nonce were present, but omit the header → missing_pop.
    nonce = Base.url_encode64(:crypto.strong_rand_bytes(16), padding: false)
    msg = HttpPop.signing_bytes("POST", path, ts, nonce, raw)
    sig = :crypto.sign(:eddsa, :none, msg, [priv, :ed25519])

    assert %{"error" => "pop_required"} =
             build_conn()
             |> put_req_header("authorization", "Bearer #{host_token}")
             |> put_req_header("x-alchemy-pop-ts", Integer.to_string(ts))
             |> put_req_header("x-alchemy-pop-sig", Base.url_encode64(sig, padding: false))
             |> put_req_header("content-type", "application/json")
             |> Phoenix.ConnTest.dispatch(WorldWeb.Endpoint, :post, path, raw)
             |> json_response(401)
  end

  test "host_keys rejects missing bearer and bad host_pub", %{conn: conn, signer: signer} do
    sub = "22222222-2222-2222-2222-222222222222"
    {pub, priv} = TestAuthHelpers.session_keypair()

    conn
    |> TestAuthHelpers.put_auth(signer, sub)
    |> post("/api/v1/rooms", %{room_id: "badpub"})
    |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, sub)
      |> post(
        "/api/v1/rooms/badpub/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    assert %{"error" => "missing_room_token"} =
             build_conn()
             |> post("/api/v1/rooms/badpub/host_keys", %{host_pub: "AA"})
             |> json_response(401)

    assert %{"error" => "invalid_host_pub"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/badpub/host_keys",
               %{host_pub: "not-base64!!!"}
             )
             |> json_response(422)
  end

  test "scene returns demo definition for owner host token", %{conn: conn, signer: signer} do
    sub = "22222222-2222-2222-2222-222222222222"
    {pub, priv} = TestAuthHelpers.session_keypair()

    conn
    |> TestAuthHelpers.put_auth(signer, sub)
    |> post("/api/v1/rooms", %{room_id: "scene-room"})
    |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, sub)
      |> post(
        "/api/v1/rooms/scene-room/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    body =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/scene-room/scene")
      |> json_response(200)

    assert body["room_id"] == "scene-room"
    assert body["owner_sub"] == sub
    # #308: Host Token + GET scene do not activate; revision stays at create baseline.
    assert {:ok, canon, overlay} = World.Rooms.unpack_revision(body["revision"])
    assert canon == 1
    assert overlay >= 0
    assert is_list(body["entries"])
    assert length(body["entries"]) == 18
    assert body["locomotion"]["mode"] == "noclip"
  end

  test "scene rejects guest token", %{conn: conn, signer: signer} do
    owner = "22222222-2222-2222-2222-222222222222"
    guest = "33333333-3333-3333-3333-333333333333"

    conn
    |> TestAuthHelpers.put_auth(signer, owner)
    |> post("/api/v1/rooms", %{room_id: "scene-guest"})
    |> json_response(201)

    %{"token" => guest_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> post("/api/v1/rooms/scene-guest/tokens", token_params(%{role: "guest"}))
      |> json_response(200)

    assert %{"error" => "host_role_required"} =
             build_conn()
             |> put_req_header("authorization", "Bearer #{guest_token}")
             |> get("/api/v1/rooms/scene-guest/scene")
             |> json_response(403)
  end

  test "scene returns 404 for unknown room", %{signer: signer} do
    _ = signer
    owner = "22222222-2222-2222-2222-222222222222"
    {pub, priv} = TestAuthHelpers.session_keypair()
    # Token.generate does not require the room registry entry (API create_token does).
    assert {:ok, ghost_token, _jti, _ttl} =
             World.Token.generate("ghost-scene", "host", owner, pub)

    assert %{"error" => "room_not_found"} =
             build_conn()
             |> TestAuthHelpers.get_host(ghost_token, priv, "/api/v1/rooms/ghost-scene/scene")
             |> json_response(404)
  end

  test "scene rejects missing bearer", %{conn: conn, signer: signer} do
    sub = "22222222-2222-2222-2222-222222222222"

    conn
    |> TestAuthHelpers.put_auth(signer, sub)
    |> post("/api/v1/rooms", %{room_id: "scene-nobearer"})
    |> json_response(201)

    assert %{"error" => "missing_room_token"} =
             build_conn()
             |> get("/api/v1/rooms/scene-nobearer/scene")
             |> json_response(401)
  end

  defp host_pub_b64 do
    Base.url_encode64(:crypto.strong_rand_bytes(32), padding: false)
  end

  defp issue_attestation(host_token, priv, room_id, host_pub_b64) do
    %{"attestation" => attestation} =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room_id}/host_keys",
        %{host_pub: host_pub_b64}
      )
      |> json_response(200)

    attestation
  end

  test "manifest_seal issues seal for canonical scene hash", %{conn: conn, signer: signer} do
    sub = "22222222-2222-2222-2222-222222222222"
    {pub, priv} = TestAuthHelpers.session_keypair()

    conn
    |> TestAuthHelpers.put_auth(signer, sub)
    |> post("/api/v1/rooms", %{room_id: "seal"})
    |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, sub)
      |> post(
        "/api/v1/rooms/seal/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    attestation = issue_attestation(host_token, priv, "seal", host_pub_b64())

    scene =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/seal/scene")
      |> json_response(200)

    assert {:ok, revision, host_generation, blake3} =
             World.CanonicalManifest.canonical_blake3("seal", attestation)

    assert scene["revision"] == revision

    body =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/seal/manifest_seal",
        %{
          "revision" => revision,
          "manifest_blake3" => blake3,
          "host_attestation" => attestation
        }
      )
      |> json_response(200)

    assert is_binary(body["seal"])
    assert body["expires_in"] > 0
    assert body["room_id"] == "seal"
    assert body["manifest_blake3"] == blake3
    assert body["revision"] == revision
    assert body["host_generation"] == host_generation
    assert host_generation == 1
  end

  test "manifest_seal rejects arbitrary blake3 oracle (x0039)", %{conn: conn, signer: signer} do
    owner = "22222222-2222-2222-2222-222222222222"
    oracle = String.duplicate("cd", 32)
    {pub, priv} = TestAuthHelpers.session_keypair()

    conn
    |> TestAuthHelpers.put_auth(signer, owner)
    |> post("/api/v1/rooms", %{room_id: "seal-oracle"})
    |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/seal-oracle/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    attestation = issue_attestation(host_token, priv, "seal-oracle", host_pub_b64())

    %{"revision" => packed} =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/seal-oracle/scene")
      |> json_response(200)

    assert %{"error" => "manifest_blake3_mismatch"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/seal-oracle/manifest_seal",
               %{
                 revision: packed,
                 manifest_blake3: oracle,
                 host_attestation: attestation
               }
             )
             |> json_response(422)
  end

  test "manifest_seal rejects revision_mismatch and invalid_host_attestation", %{
    conn: conn,
    signer: signer
  } do
    owner = "22222222-2222-2222-2222-222222222222"
    {pub, priv} = TestAuthHelpers.session_keypair()

    conn
    |> TestAuthHelpers.put_auth(signer, owner)
    |> post("/api/v1/rooms", %{room_id: "seal-rev"})
    |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/seal-rev/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    attestation = issue_attestation(host_token, priv, "seal-rev", host_pub_b64())

    assert {:ok, revision, _gen, blake3} =
             World.CanonicalManifest.canonical_blake3("seal-rev", attestation)

    assert %{"error" => "revision_mismatch"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/seal-rev/manifest_seal",
               %{
                 revision: revision + 1,
                 manifest_blake3: blake3,
                 host_attestation: attestation
               }
             )
             |> json_response(422)

    assert %{"error" => "invalid_host_attestation"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/seal-rev/manifest_seal",
               %{
                 revision: revision,
                 manifest_blake3: blake3,
                 host_attestation: "not.a.jwt"
               }
             )
             |> json_response(422)
  end

  test "manifest_seal rejects guest token and bad blake3", %{conn: conn, signer: signer} do
    owner = "22222222-2222-2222-2222-222222222222"
    guest = "33333333-3333-3333-3333-333333333333"
    blake3 = String.duplicate("ef", 32)
    {pub, priv} = TestAuthHelpers.session_keypair()

    conn
    |> TestAuthHelpers.put_auth(signer, owner)
    |> post("/api/v1/rooms", %{room_id: "seal-deny"})
    |> json_response(201)

    %{"token" => guest_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> post("/api/v1/rooms/seal-deny/tokens", token_params(%{role: "guest"}))
      |> json_response(200)

    assert %{"error" => "host_role_required"} =
             build_conn()
             |> put_req_header("authorization", "Bearer #{guest_token}")
             |> post("/api/v1/rooms/seal-deny/manifest_seal", %{
               revision: 1,
               manifest_blake3: blake3,
               host_attestation: "eyJ.fake"
             })
             |> json_response(403)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/seal-deny/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    attestation = issue_attestation(host_token, priv, "seal-deny", host_pub_b64())

    assert %{"error" => "invalid_manifest_blake3"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/seal-deny/manifest_seal",
               %{
                 revision: 1,
                 manifest_blake3: "nope",
                 host_attestation: attestation
               }
             )
             |> json_response(422)

    assert %{"error" => "missing_host_attestation"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/seal-deny/manifest_seal",
               %{
                 revision: 1,
                 manifest_blake3: blake3
               }
             )
             |> json_response(422)
  end

  test "manifest_seal rejects room_id mismatch and missing room", %{signer: signer} do
    owner = "22222222-2222-2222-2222-222222222222"
    blake3 = String.duplicate("aa", 32)
    {pub_a, priv_a} = TestAuthHelpers.session_keypair()
    {ghost_pub, ghost_priv} = TestAuthHelpers.session_keypair()

    build_conn()
    |> TestAuthHelpers.put_auth(signer, owner)
    |> post("/api/v1/rooms", %{room_id: "seal-a"})
    |> json_response(201)

    build_conn()
    |> TestAuthHelpers.put_auth(signer, owner)
    |> post("/api/v1/rooms", %{room_id: "seal-b"})
    |> json_response(201)

    %{"token" => token_a} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/seal-a/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub_a)})
      )
      |> json_response(200)

    attestation = issue_attestation(token_a, priv_a, "seal-a", host_pub_b64())

    # room_id mismatch is checked before PoP — bare Bearer is enough.
    assert %{"error" => "room_id_mismatch"} =
             build_conn()
             |> put_req_header("authorization", "Bearer #{token_a}")
             |> post("/api/v1/rooms/seal-b/manifest_seal", %{
               revision: 1,
               manifest_blake3: blake3,
               host_attestation: attestation
             })
             |> json_response(403)

    # Token.generate does not require the room registry entry (API create_token does).
    assert {:ok, ghost_token, _jti, _ttl} =
             World.Token.generate("ghost-seal", "host", owner, ghost_pub)

    assert %{"error" => "room_not_found"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               ghost_token,
               ghost_priv,
               "/api/v1/rooms/ghost-seal/manifest_seal",
               %{
                 revision: 1,
                 manifest_blake3: blake3,
                 host_attestation: attestation
               }
             )
             |> json_response(404)
  end

  test "create returns 503 storage_unavailable when repo is down", %{signer: signer} do
    stop_repo!()

    assert %{"error" => "storage_unavailable"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer)
             |> post("/api/v1/rooms", %{room_id: "down-room"})
             |> json_response(503)
  after
    restart_repo!()
  end

  defp stop_repo! do
    World.DataCase.rollback_sandbox!()

    case Supervisor.terminate_child(World.Supervisor, World.Repo) do
      :ok -> :ok
      {:error, :not_found} -> :ok
    end
  end

  defp mtls_test_openssl do
    found =
      [
        System.get_env("OPENSSL_BIN"),
        "openssl",
        "C:/Program Files/Git/usr/bin/openssl.exe",
        "C:/Program Files/OpenSSL-Win64/bin/openssl.exe"
      ]
      |> Enum.reject(&is_nil/1)
      |> Enum.find(fn bin ->
        try do
          match?({_, 0}, System.cmd(bin, ["version"], stderr_to_stdout: true))
        rescue
          _ -> false
        end
      end)

    found || flunk("openssl not found (set OPENSSL_BIN)")
  end

  defp restart_repo! do
    case Supervisor.restart_child(World.Supervisor, World.Repo) do
      {:ok, _} -> :ok
      {:ok, _, _} -> :ok
      {:error, {:already_started, _}} -> :ok
      {:error, :running} -> :ok
      other -> flunk("failed to restart World.Repo: #{inspect(other)}")
    end

    # x003b: Repo restart leaves Sandbox in auto; restore manual for later DataCase owners.
    Sandbox.mode(World.Repo, :manual)
  end

  defp restart_seal_port! do
    case Supervisor.restart_child(World.Supervisor, @seal_partitioner) do
      {:ok, _} -> :ok
      {:ok, _, _} -> :ok
      {:error, {:already_started, _}} -> :ok
      {:error, :running} -> :ok
      other -> flunk("failed to restart ManifestSealHash.Partitioner: #{inspect(other)}")
    end
  end

  defp restart_keys! do
    case Supervisor.restart_child(World.Supervisor, TokenKeys) do
      {:ok, _} -> :ok
      {:ok, _, _} -> :ok
      {:error, {:already_started, _}} -> :ok
      {:error, :running} -> :ok
      other -> flunk("failed to restart World.Token.Keys: #{inspect(other)}")
    end
  end

  defp issue_seal(host_token, priv, room_id) do
    attestation = issue_attestation(host_token, priv, room_id, host_pub_b64())

    assert {:ok, revision, host_generation, blake3} =
             World.CanonicalManifest.canonical_blake3(room_id, attestation)

    body =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room_id}/manifest_seal",
        %{
          "revision" => revision,
          "manifest_blake3" => blake3,
          "host_attestation" => attestation
        }
      )
      |> json_response(200)

    {body["seal"], revision, host_generation, blake3}
  end

  test "place_read issues JWT for guest with verified world_seal (x006b)", %{
    conn: conn,
    signer: signer
  } do
    owner = "22222222-2222-2222-2222-222222222222"
    guest = "33333333-3333-3333-3333-333333333333"
    room = "place-read"
    {pub, priv} = TestAuthHelpers.session_keypair()

    conn
    |> TestAuthHelpers.put_auth(signer, owner)
    |> post("/api/v1/rooms", %{room_id: room})
    |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    {seal, revision, host_generation, manifest_blake3} = issue_seal(host_token, priv, room)

    %{"token" => guest_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> post("/api/v1/rooms/#{room}/tokens", token_params(%{role: "guest"}))
      |> json_response(200)

    body =
      build_conn()
      |> put_req_header("authorization", "Bearer #{guest_token}")
      |> post("/api/v1/rooms/#{room}/place_read", %{world_seal: seal})
      |> json_response(200)

    assert is_binary(body["place_read"])
    assert body["expires_in"] > 0
    assert body["revision"] == revision
    assert body["host_generation"] == host_generation
    assert body["manifest_blake3"] == manifest_blake3
    assert body["blake3_count"] >= 1
    assert body["extra_blake3"] == []

    assert {:ok, claims} = World.PlaceRead.verify(body["place_read"])
    assert claims["sub"] == guest
    assert claims["typ"] == "place_read"
    assert claims["room_id"] == room

    coin = World.DemoScene.build()["entries"] |> Enum.find(&(&1["blake3"] != ""))

    assert coin["blake3"] in (World.PlaceHashes.resolve(room, revision, manifest_blake3)
                              |> elem(1))

    hashes =
      build_conn()
      |> put_req_header("authorization", "Bearer #{body["place_read"]}")
      |> get("/api/v1/rooms/#{room}/place_hashes")
      |> json_response(200)

    assert coin["blake3"] in hashes["blake3s"]
    assert hashes["manifest_blake3"] == manifest_blake3
  end

  test "place_read rejects missing seal, forged seal, wrong-room seal, extra_blake3 (x006b)", %{
    conn: conn,
    signer: signer
  } do
    owner = "22222222-2222-2222-2222-222222222222"
    room = "place-read-bad"
    other = "place-read-other"
    {pub, priv} = TestAuthHelpers.session_keypair()
    {other_pub, other_priv} = TestAuthHelpers.session_keypair()

    conn
    |> TestAuthHelpers.put_auth(signer, owner)
    |> post("/api/v1/rooms", %{room_id: room})
    |> json_response(201)

    build_conn()
    |> TestAuthHelpers.put_auth(signer, owner)
    |> post("/api/v1/rooms", %{room_id: other})
    |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    %{"token" => other_host} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{other}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(other_pub)})
      )
      |> json_response(200)

    {seal, _rev, _gen, _blake3} = issue_seal(host_token, priv, room)
    {other_seal, _, _, _} = issue_seal(other_host, other_priv, other)

    assert %{"error" => "missing_world_seal"} =
             build_conn()
             |> put_req_header("authorization", "Bearer #{host_token}")
             |> post("/api/v1/rooms/#{room}/place_read", %{})
             |> json_response(422)

    assert %{"error" => "invalid_world_seal"} =
             build_conn()
             |> put_req_header("authorization", "Bearer #{host_token}")
             |> post("/api/v1/rooms/#{room}/place_read", %{
               world_seal: seal <> "tampered"
             })
             |> json_response(422)

    assert %{"error" => "seal_room_mismatch"} =
             build_conn()
             |> put_req_header("authorization", "Bearer #{host_token}")
             |> post("/api/v1/rooms/#{room}/place_read", %{world_seal: other_seal})
             |> json_response(403)

    one_extra = [String.duplicate("ab", 32)]

    assert %{"error" => "extra_blake3_disabled"} =
             build_conn()
             |> put_req_header("authorization", "Bearer #{host_token}")
             |> post("/api/v1/rooms/#{room}/place_read", %{
               world_seal: seal,
               extra_blake3: one_extra
             })
             |> json_response(422)
  end

  # x007b: DELETE …/scene/entries/:entity_id HTTP contract
  test "delete_scene_entry removes mesh for host and maps guest/invalid/not_mesh", %{
    conn: conn,
    signer: signer,
    spawn_signer: spawn_signer
  } do
    owner = "22222222-2222-2222-2222-222222222222"
    guest = "33333333-3333-3333-3333-333333333333"
    room = "scene-del-http"
    blake3 = String.duplicate("cd", 32)
    {pub, priv} = TestAuthHelpers.session_keypair()

    conn
    |> TestAuthHelpers.put_auth(signer, owner)
    |> post("/api/v1/rooms", %{room_id: room})
    |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    %{"token" => guest_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> post("/api/v1/rooms/#{room}/tokens", token_params(%{role: "guest"}))
      |> json_response(200)

    base_scene =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    # x0082: POST append CAS contract (missing / stale expected_revision).
    # invalid_revision fails before SpawnTicket authorize — no ticket needed.
    assert %{"error" => "invalid_revision"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/entries",
               %{blake3: blake3}
             )
             |> json_response(422)

    assert %{"error" => "scene_revision_conflict"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/entries",
               with_spawn_ticket(
                 %{blake3: blake3, expected_revision: base_scene["revision"] + 1},
                 spawn_signer,
                 owner,
                 room
               )
             )
             |> json_response(409)

    scene =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room}/scene/entries",
        with_spawn_ticket(
          %{blake3: blake3, x: 1.0, y: 1.0, z: 1.0, expected_revision: base_scene["revision"]},
          spawn_signer,
          owner,
          room
        )
      )
      |> json_response(200)

    entity_id = List.last(scene["entries"])["entity_id"]
    assert is_integer(entity_id)

    box_id =
      scene["entries"]
      |> Enum.find(fn e ->
        e["entity_id"] == 10 and (e["blake3"] == "" or e["blake3"] == nil)
      end)
      |> Map.fetch!("entity_id")

    assert %{"error" => "host_role_required"} =
             build_conn()
             |> put_req_header("authorization", "Bearer #{guest_token}")
             |> delete("/api/v1/rooms/#{room}/scene/entries/#{entity_id}")
             |> json_response(403)

    # invalid_entity_id is parsed before PoP — bare Bearer is enough.
    assert %{"error" => "invalid_entity_id"} =
             build_conn()
             |> put_req_header("authorization", "Bearer #{host_token}")
             |> delete("/api/v1/rooms/#{room}/scene/entries/not-an-id")
             |> json_response(422)

    assert %{"error" => "not_mesh_entry"} =
             build_conn()
             |> TestAuthHelpers.delete_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/entries/#{box_id}",
               %{expected_revision: scene["revision"]}
             )
             |> json_response(422)

    assert %{"error" => "entry_not_found"} =
             build_conn()
             |> TestAuthHelpers.delete_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/entries/999999",
               %{expected_revision: scene["revision"]}
             )
             |> json_response(404)

    assert %{"error" => "invalid_revision"} =
             build_conn()
             |> TestAuthHelpers.delete_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/entries/#{entity_id}",
               %{}
             )
             |> json_response(422)

    assert %{"error" => "scene_revision_conflict"} =
             build_conn()
             |> TestAuthHelpers.delete_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/entries/#{entity_id}",
               %{expected_revision: scene["revision"] + 1}
             )
             |> json_response(409)

    deleted =
      build_conn()
      |> TestAuthHelpers.delete_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room}/scene/entries/#{entity_id}",
        %{expected_revision: scene["revision"]}
      )
      |> json_response(200)

    assert deleted["room_id"] == room
    refute Enum.any?(deleted["entries"], fn e -> e["entity_id"] == entity_id end)
  end

  test "scene append/delete map corrupt revision to 500 invalid_scene_revision (x0082)", %{
    conn: conn,
    signer: signer,
    spawn_signer: spawn_signer
  } do
    owner = "44444444-4444-4444-4444-444444444444"
    room = "scene-corrupt-rev-http"
    blake3 = String.duplicate("ef", 32)
    {pub, priv} = TestAuthHelpers.session_keypair()

    conn
    |> TestAuthHelpers.put_auth(signer, owner)
    |> post("/api/v1/rooms", %{room_id: room})
    |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    assert {:ok, %Room{} = room_row} = Room.get_by_room_id(room)
    corrupt = Map.put(room_row.scene, "revision", "not-an-int")
    assert {:ok, _} = Room.set_scene(room_row, %{scene: corrupt})

    assert {:ok, packed} = World.Rooms.pack_revision(1, 0)

    assert %{"error" => "invalid_scene_revision"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/entries",
               with_spawn_ticket(
                 %{blake3: blake3, expected_revision: packed},
                 spawn_signer,
                 owner,
                 room
               )
             )
             |> json_response(500)

    assert %{"error" => "invalid_scene_revision"} =
             build_conn()
             |> TestAuthHelpers.delete_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/entries/100",
               %{expected_revision: packed}
             )
             |> json_response(500)
  end

  test "handover nominates while keeping host; accept grants host (x00a1 / #445)", %{
    conn: conn,
    signer: signer
  } do
    owner = "10101010-1010-1010-1010-101010101010"
    guest = "20202020-2020-2020-2020-202020202020"

    assert %{"room_id" => "ho-1"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "ho-1", visibility: "public"})
             |> json_response(201)

    activate_host!(signer, owner, "ho-1")
    assert {:ok, _} = World.Rooms.set_eligible_host_subs("ho-1", owner, [guest])

    # #445: nominate keeps prior live host (no dormant gap while old host still streams).
    assert %{
             "state" => "active",
             "active_host_sub" => ^owner,
             "handover_candidate_sub" => ^guest,
             "owner_sub" => ^owner
           } =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/ho-1/handover", %{target_sub: guest})
             |> json_response(200)

    # Before accept: candidate cannot issue host Token; prior host still can.
    assert %{"error" => "host_role_forbidden"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest)
             |> post("/api/v1/rooms/ho-1/tokens", token_params(%{role: "host"}))
             |> json_response(403)

    assert %{"role" => "host", "state" => "active", "active_host_sub" => ^owner} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/ho-1/tokens", token_params(%{role: "host"}))
             |> json_response(200)

    assert %{"error" => "handover_accept_forbidden"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/ho-1/handover/accept", %{})
             |> json_response(403)

    # #308: accept claims host credential only — still dormant until mutating proof.
    assert %{
             "state" => "dormant",
             "active_host_sub" => ^guest,
             "handover_candidate_sub" => nil
           } =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest)
             |> post("/api/v1/rooms/ho-1/handover/accept", %{})
             |> json_response(200)

    assert %{"role" => "host", "state" => "dormant", "active_host_sub" => ^guest} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest)
             |> post("/api/v1/rooms/ho-1/tokens", token_params(%{role: "host"}))
             |> json_response(200)

    assert %{"error" => "host_role_forbidden"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/ho-1/tokens", token_params(%{role: "host"}))
             |> json_response(403)

    # Explicit reclaim: handover(nil) then owner host Token.
    assert %{"state" => "dormant", "active_host_sub" => nil} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/ho-1/handover", %{target_sub: nil})
             |> json_response(200)

    assert %{"role" => "host", "state" => "dormant", "active_host_sub" => nil} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/ho-1/tokens", token_params(%{role: "host"}))
             |> json_response(200)
  end

  test "scene HTTP rejects stale host Token after handover (x0080 ledger)", %{
    conn: conn,
    signer: signer
  } do
    owner = "11111111-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
    guest = "22222222-bbbb-bbbb-bbbb-bbbbbbbbbbbb"
    room = "scene-ho-stale"
    blake3 = String.duplicate("ab", 32)
    {stale_pub, stale_priv} = TestAuthHelpers.session_keypair()
    {new_pub, new_priv} = TestAuthHelpers.session_keypair()

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    %{"token" => stale_host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(stale_pub)})
      )
      |> json_response(200)

    assert {:ok, _} = World.Rooms.set_eligible_host_subs(room, owner, [guest])

    # Never Public-live (#308 Token≠activate); nominate keeps dormant/null + candidate.
    assert %{
             "state" => "dormant",
             "active_host_sub" => nil,
             "handover_candidate_sub" => ^guest
           } =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/handover", %{target_sub: guest})
             |> json_response(200)

    assert %{"state" => "dormant", "active_host_sub" => ^guest} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest)
             |> post("/api/v1/rooms/#{room}/handover/accept", %{})
             |> json_response(200)

    # Passive-only ensure: owner cannot use stale host Token while another holds claim.
    assert %{"error" => "host_role_forbidden"} =
             build_conn()
             |> TestAuthHelpers.get_host(
               stale_host_token,
               stale_priv,
               "/api/v1/rooms/#{room}/scene"
             )
             |> json_response(403)

    assert %{"error" => "host_role_forbidden"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               stale_host_token,
               stale_priv,
               "/api/v1/rooms/#{room}/scene/entries",
               %{blake3: blake3}
             )
             |> json_response(403)

    assert %{"error" => "host_role_forbidden"} =
             build_conn()
             |> TestAuthHelpers.delete_host(
               stale_host_token,
               stale_priv,
               "/api/v1/rooms/#{room}/scene/entries/1"
             )
             |> json_response(403)

    # Nominated non-owner host may read scene but cannot mutate canonical (x009d).
    %{"token" => new_host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(new_pub)})
      )
      |> json_response(200)

    scene =
      build_conn()
      |> TestAuthHelpers.get_host(new_host_token, new_priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    assert scene["room_id"] == room
    assert is_list(scene["entries"])

    assert %{"error" => "scene_writer_forbidden"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               new_host_token,
               new_priv,
               "/api/v1/rooms/#{room}/scene/entries",
               %{blake3: blake3, expected_revision: scene["revision"]}
             )
             |> json_response(403)
  end

  test "editor active host may append and delete canonical scene (x009d)", %{
    conn: conn,
    signer: signer,
    spawn_signer: spawn_signer
  } do
    owner = "f6f6f6f6-f6f6-f6f6-f6f6-f6f6f6f6f6f6"
    editor = "a7a7a7a7-a7a7-a7a7-a7a7-a7a7a7a7a7a7"
    room = "scene-editor-ok"
    blake3 = String.duplicate("11", 32)
    {pub, priv} = TestAuthHelpers.session_keypair()

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    assert :ok = World.Rooms.set_editor_subs(room, owner, [editor])
    assert {:ok, _} = World.Rooms.set_eligible_host_subs(room, owner, [editor])

    assert %{"state" => "dormant", "active_host_sub" => ^editor} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, editor)
             |> post("/api/v1/rooms/#{room}/takeover", %{})
             |> json_response(200)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, editor)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    assert {:ok, %{state: "active"}} = World.Rooms.activate_as_host(room, editor)

    scene =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    appended =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room}/scene/entries",
        with_spawn_ticket(
          %{blake3: blake3, expected_revision: scene["revision"]},
          spawn_signer,
          editor,
          room
        )
      )
      |> json_response(200)

    entity_id =
      appended["entries"]
      |> Enum.find(fn e -> e["blake3"] == blake3 end)
      |> Map.fetch!("entity_id")

    deleted =
      build_conn()
      |> TestAuthHelpers.delete_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room}/scene/entries/#{entity_id}",
        %{expected_revision: appended["revision"]}
      )
      |> json_response(200)

    refute Enum.any?(deleted["entries"], fn e -> e["blake3"] == blake3 end)
  end

  test "takeover host cannot append or delete canonical scene (x009d)", %{
    conn: conn,
    signer: signer,
    spawn_signer: spawn_signer
  } do
    owner = "a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1"
    guest = "b2b2b2b2-b2b2-b2b2-b2b2-b2b2b2b2b2b2"
    room = "scene-to-forbid"
    blake3 = String.duplicate("ef", 32)
    {owner_pub, owner_priv} = TestAuthHelpers.session_keypair()
    {guest_pub, guest_priv} = TestAuthHelpers.session_keypair()

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    # Owner hosts first to seed a real mesh, then dormants so guest can takeover.
    %{"token" => owner_host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(owner_pub)})
      )
      |> json_response(200)

    owner_scene =
      build_conn()
      |> TestAuthHelpers.get_host(owner_host_token, owner_priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    seeded =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        owner_host_token,
        owner_priv,
        "/api/v1/rooms/#{room}/scene/entries",
        with_spawn_ticket(
          %{blake3: blake3, expected_revision: owner_scene["revision"]},
          spawn_signer,
          owner,
          room
        )
      )
      |> json_response(200)

    mesh_id =
      seeded["entries"]
      |> Enum.find(fn e -> e["blake3"] == blake3 end)
      |> Map.fetch!("entity_id")

    assert %{"state" => "dormant"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/handover", %{target_sub: nil})
             |> json_response(200)

    assert {:ok, _} = World.Rooms.set_eligible_host_subs(room, owner, [guest])

    assert %{"state" => "dormant", "active_host_sub" => ^guest} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest)
             |> post("/api/v1/rooms/#{room}/takeover", %{})
             |> json_response(200)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(guest_pub)})
      )
      |> json_response(200)

    scene =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, guest_priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    # scene_writer_forbidden fails before SpawnTicket authorize — no ticket needed.
    assert %{"error" => "scene_writer_forbidden"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               guest_priv,
               "/api/v1/rooms/#{room}/scene/entries",
               %{blake3: String.duplicate("ab", 32), expected_revision: scene["revision"]}
             )
             |> json_response(403)

    overlay_blake3 = String.duplicate("cd", 32)

    overlaid =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        guest_priv,
        "/api/v1/rooms/#{room}/overlay/entries",
        with_spawn_ticket(
          %{blake3: overlay_blake3, expected_revision: scene["revision"]},
          spawn_signer,
          guest,
          room
        )
      )
      |> json_response(200)

    assert Enum.any?(overlaid["entries"], fn e -> e["blake3"] == overlay_blake3 end)

    assert %{"error" => "scene_writer_forbidden"} =
             build_conn()
             |> TestAuthHelpers.delete_host_json(
               host_token,
               guest_priv,
               "/api/v1/rooms/#{room}/scene/entries/#{mesh_id}",
               %{expected_revision: scene["revision"]}
             )
             |> json_response(403)

    # Non-writer active host cannot Save overlay→canonical (x00b7).
    assert %{"error" => "scene_writer_forbidden"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               guest_priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{expected_revision: overlaid["revision"]}
             )
             |> json_response(403)
  end

  test "scene/save merges overlay into canonical and clears overlay (x00b7)", %{
    conn: conn,
    signer: signer,
    spawn_signer: spawn_signer
  } do
    owner = "b7b7b7b7-b7b7-b7b7-b7b7-b7b7b7b7b7b7"
    room = "scene-save-merge"
    blake3 = String.duplicate("ef", 32)
    {pub, priv} = TestAuthHelpers.session_keypair()

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    scene0 =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    overlaid =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room}/overlay/entries",
        with_spawn_ticket(
          %{blake3: blake3, expected_revision: scene0["revision"]},
          spawn_signer,
          owner,
          room
        )
      )
      |> json_response(200)

    assert Enum.any?(overlaid["entries"], fn e -> e["blake3"] == blake3 end)
    entry_count = length(overlaid["entries"])

    saved =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room}/scene/save",
        %{expected_revision: overlaid["revision"]}
      )
      |> json_response(200)

    assert length(saved["entries"]) == entry_count
    assert Enum.any?(saved["entries"], fn e -> e["blake3"] == blake3 end)
    assert saved["revision"] > overlaid["revision"]

    # Empty overlay Save is idempotent.
    again =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room}/scene/save",
        %{expected_revision: saved["revision"]}
      )
      |> json_response(200)

    assert again["revision"] == saved["revision"]

    # Stale packed revision → 409.
    assert %{"error" => "scene_revision_conflict"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{expected_revision: overlaid["revision"]}
             )
             |> json_response(409)
  end

  test "scene/save folds parents and fields into canonical (x00b8)", %{
    conn: conn,
    signer: signer
  } do
    owner = "b8b8b8b8-b8b8-b8b8-b8b8-b8b8b8b8b8b8"
    room = "scene-save-patches"
    {pub, priv} = TestAuthHelpers.session_keypair()

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    scene0 =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    [a, b | _] = scene0["entries"]
    a_id = a["entity_id"]
    b_id = b["entity_id"]

    saved =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room}/scene/save",
        %{
          expected_revision: scene0["revision"],
          parents: [%{entity_id: a_id, parent_entity_id: b_id}],
          fields: [%{entity_id: a_id, r: 0.1, g: 0.2, b: 0.3, a: 1.0, flags: 2}]
        }
      )
      |> json_response(200)

    entry = Enum.find(saved["entries"], &(&1["entity_id"] == a_id))
    assert entry["parent_entity_id"] == b_id
    assert entry["r"] == 0.1
    assert entry["flags"] == 2

    assert %{"error" => "parent_cycle"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: saved["revision"],
                 parents: [
                   %{entity_id: a_id, parent_entity_id: b_id},
                   %{entity_id: b_id, parent_entity_id: a_id}
                 ]
               }
             )
             |> json_response(422)

    assert %{"error" => "invalid_entry"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: saved["revision"],
                 parents: [%{entity_id: 9_999_999, parent_entity_id: 0}]
               }
             )
             |> json_response(422)
  end

  test "scene/save folds spawns with SpawnTicket and despawns (x00b9)", %{
    conn: conn,
    signer: signer,
    spawn_signer: spawn_signer
  } do
    owner = "b9b9b9b9-b9b9-b9b9-b9b9-b9b9b9b9b9b9"
    room = "scene-save-spawns"
    blake3 = String.duplicate("cd", 32)
    {pub, priv} = TestAuthHelpers.session_keypair()

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    scene0 =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    existing_id = hd(scene0["entries"])["entity_id"]
    new_id = 60_001
    count0 = length(scene0["entries"])

    spawn_body =
      with_spawn_ticket(
        %{
          entity_id: new_id,
          blake3: blake3,
          x: 4.0,
          y: 5.0,
          z: 6.0,
          r: 0.2,
          g: 0.3,
          b: 0.4,
          a: 1.0,
          flags: 1
        },
        spawn_signer,
        owner,
        room
      )

    saved =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room}/scene/save",
        %{
          expected_revision: scene0["revision"],
          spawns: [spawn_body],
          despawns: [existing_id]
        }
      )
      |> json_response(200)

    assert length(saved["entries"]) == count0
    spawned = Enum.find(saved["entries"], &(&1["entity_id"] == new_id))
    assert spawned["blake3"] == blake3
    assert spawned["flags"] == 1
    assert spawned["r"] == 0.2
    refute Enum.any?(saved["entries"], &(&1["entity_id"] == existing_id))

    assert %{"error" => "spawn_ticket_required"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: saved["revision"],
                 spawns: [%{entity_id: 60_002, blake3: String.duplicate("ef", 32)}]
               }
             )
             |> json_response(403)

    bad_ticket =
      TestSpawnTicketHelpers.spawn_ticket(spawn_signer,
        sub: owner,
        room_id: "other-room",
        blake3s: [String.duplicate("ef", 32)]
      )

    assert %{"error" => "spawn_ticket_invalid"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: saved["revision"],
                 spawns: [
                   %{
                     entity_id: 60_002,
                     blake3: String.duplicate("ef", 32),
                     spawn_ticket: bad_ticket
                   }
                 ]
               }
             )
             |> json_response(403)

    # S12: in-room duplicate persists via `duplicates` without SpawnTicket, while forged blake3 fails closed.
    box_src =
      Enum.find(saved["entries"], fn e ->
        e["entity_id"] == 10 and (e["blake3"] || "") == ""
      end)

    dup_saved =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room}/scene/save",
        %{
          expected_revision: saved["revision"],
          duplicates: [
            %{
              entity_id: 60_010,
              source_entity_id: box_src["entity_id"],
              blake3: "",
              half_extent: box_src["half_extent"],
              flags: box_src["flags"],
              x: 2.5,
              y: 1.0,
              z: -1.5
            }
          ]
        }
      )
      |> json_response(200)

    assert Enum.any?(dup_saved["entries"], &(&1["entity_id"] == 60_010))

    assert %{"error" => "invalid_entry"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: dup_saved["revision"],
                 duplicates: [
                   %{
                     entity_id: 60_011,
                     source_entity_id: box_src["entity_id"],
                     blake3: String.duplicate("ef", 32),
                     half_extent: 0.0
                   }
                 ]
               }
             )
             |> json_response(422)
  end

  test "S25/P1-2: scene/save writer ACL + owner wipe ok + editor canonical despawn rejected",
       %{conn: conn, signer: signer} do
    owner = "a1a1a1a1-a1a1-4a1a-8a1a-a1a1a1a1a1a1"
    editor = "c3c3c3c3-c3c3-4c3c-8c3c-c3c3c3c3c3c3"
    stranger = "b2b2b2b2-b2b2-4b2b-8b2b-b2b2b2b2b2b2"
    room = "s25-acl-save"
    {pub, priv} = TestAuthHelpers.session_keypair()
    {editor_pub, editor_priv} = TestAuthHelpers.session_keypair()

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    assert :ok = World.Rooms.set_editor_subs(room, owner, [editor])
    assert {:ok, _} = World.Rooms.set_eligible_host_subs(room, owner, [editor])

    # Non-writer (stranger) cannot Save canonical scene (403 fail-closed).
    %{"token" => stranger_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, stranger)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "guest", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    assert %{"error" => _} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               stranger_token,
               priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{expected_revision: 0}
             )
             |> json_response(403)

    # Snapshot DemoScene ids while owner hosts, then hand compute to editor.
    %{"token" => owner_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    scene =
      build_conn()
      |> TestAuthHelpers.get_host(owner_token, priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    non_user_root_ids =
      scene["entries"]
      |> Enum.map(& &1["entity_id"])
      |> Enum.reject(&(&1 >= 0x1000_0000 and &1 < 0x1000_0100))

    assert length(non_user_root_ids) >= 2
    keep_one = hd(non_user_root_ids)
    wipe_rest = tl(non_user_root_ids)

    assert {:ok, _} = World.Rooms.handover(room, owner, nil)

    assert %{"state" => "dormant", "active_host_sub" => ^editor} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, editor)
             |> post("/api/v1/rooms/#{room}/takeover", %{})
             |> json_response(200)

    %{"token" => editor_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, editor)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{
          role: "host",
          session_pub: TestAuthHelpers.session_pub_b64(editor_pub)
        })
      )
      |> json_response(200)

    assert {:ok, %{state: "active"}} = World.Rooms.activate_as_host(room, editor)

    editor_scene =
      build_conn()
      |> TestAuthHelpers.get_host(editor_token, editor_priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    # Editor Save without canonical despawn succeeds (writer ACL still allows Save).
    assert %{"revision" => editor_ok_rev} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               editor_token,
               editor_priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: editor_scene["revision"],
                 fields: [
                   %{
                     "entity_id" => keep_one,
                     "r" => 0.5,
                     "g" => 0.5,
                     "b" => 0.5,
                     "a" => 1.0
                   }
                 ]
               }
             )
             |> json_response(200)

    # Editor Save that despawns even one canonical entity is rejected (422).
    # Leave-one / partial wipe must not bypass the permission gate.
    assert %{"error" => "destructive_save_rejected"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               editor_token,
               editor_priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: editor_ok_rev,
                 despawns: wipe_rest
               }
             )
             |> json_response(422)

    assert %{"error" => "destructive_save_rejected"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               editor_token,
               editor_priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: editor_ok_rev,
                 despawns: [keep_one]
               }
             )
             |> json_response(422)

    # Owner resumes and may wipe all canonical non-user-root entities.
    assert {:ok, _} = World.Rooms.handover(room, editor, nil)
    assert {:ok, _} = World.Rooms.activate_as_host(room, owner)

    %{"token" => owner_token2} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    owner_scene =
      build_conn()
      |> TestAuthHelpers.get_host(owner_token2, priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    wiped =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        owner_token2,
        priv,
        "/api/v1/rooms/#{room}/scene/save",
        %{
          expected_revision: owner_scene["revision"],
          despawns: non_user_root_ids
        }
      )
      |> json_response(200)

    remaining_non_user_root =
      wiped["entries"]
      |> Enum.map(& &1["entity_id"])
      |> Enum.reject(&(&1 >= 0x1000_0000 and &1 < 0x1000_0100))

    assert remaining_non_user_root == []
  end

  test "handover null dormants session and drops public catalog (x0080)", %{
    conn: conn,
    signer: signer
  } do
    owner = "30303030-3030-3030-3030-303030303030"
    guest = "40404040-4040-4040-4040-404040404040"

    assert %{"room_id" => "ho-dorm"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "ho-dorm", visibility: "public"})
             |> json_response(201)

    activate_host!(signer, owner, "ho-dorm")

    assert %{"state" => "dormant", "active_host_sub" => nil} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/ho-dorm/handover", %{target_sub: nil})
             |> json_response(200)

    public_ids =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> get("/api/v1/rooms")
      |> json_response(200)
      |> Map.fetch!("rooms")
      |> Enum.map(& &1["room_id"])

    refute "ho-dorm" in public_ids

    mine =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> get("/api/v1/rooms?mine=1")
      |> json_response(200)
      |> Map.fetch!("rooms")
      |> Enum.find(&(&1["room_id"] == "ho-dorm"))

    assert mine["state"] == "dormant"
  end

  test "takeover CAS succeeds once from dormant (x0080 / x009e eligible)", %{
    conn: conn,
    signer: signer
  } do
    owner = "50505050-5050-5050-5050-505050505050"
    guest_a = "60606060-6060-6060-6060-606060606060"
    guest_b = "70707070-7070-7070-7070-707070707070"

    assert %{"room_id" => "to-1"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "to-1", visibility: "public"})
             |> json_response(201)

    assert %{"error" => "takeover_forbidden"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest_a)
             |> post("/api/v1/rooms/to-1/takeover", %{})
             |> json_response(403)

    assert %{"eligible_host_subs" => [^guest_a, ^guest_b]} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> put("/api/v1/rooms/to-1/eligible_hosts", %{subs: [guest_a, guest_b]})
             |> json_response(200)

    # #308: takeover claims credential only (dormant); second claim conflicts.
    assert %{"state" => "dormant", "active_host_sub" => ^guest_a} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest_a)
             |> post("/api/v1/rooms/to-1/takeover", %{})
             |> json_response(200)

    assert %{"error" => "takeover_conflict"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest_b)
             |> post("/api/v1/rooms/to-1/takeover", %{})
             |> json_response(409)
  end

  test "eligible_hosts rejects non-owner and invalid body", %{conn: conn, signer: signer} do
    owner = "81818181-8181-8181-8181-818181818181"
    guest = "91919191-9191-9191-9191-919191919191"

    assert %{"room_id" => "elig-http"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "elig-http", visibility: "public"})
             |> json_response(201)

    assert %{"error" => "owner_only"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest)
             |> put("/api/v1/rooms/elig-http/eligible_hosts", %{subs: [guest]})
             |> json_response(403)

    assert %{"error" => "invalid_eligible"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> put("/api/v1/rooms/elig-http/eligible_hosts", %{subs: [""]})
             |> json_response(422)

    assert %{"error" => "room_not_found"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> put("/api/v1/rooms/missing-elig/eligible_hosts", %{subs: []})
             |> json_response(404)

    assert %{"eligible_host_subs" => []} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> put("/api/v1/rooms/elig-http/eligible_hosts", %{subs: []})
             |> json_response(200)
  end

  test "owner room_key rotate HTTP bumps epoch; non-owner forbidden (x00a0)", %{
    conn: conn,
    signer: signer
  } do
    owner = "a0a0a0a0-a0a0-a0a0-a0a0-a0a0a0a0a0a0"
    guest = "b0b0b0b0-b0b0-b0b0-b0b0-b0b0b0b0b0b0"

    assert %{"room_id" => "rk-http"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "rk-http", visibility: "friends"})
             |> json_response(201)

    assert %{"room_key_epoch" => 0, "room_key" => old_key} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/rk-http/tokens", token_params(%{role: "host"}))
             |> json_response(200)

    assert %{"room_id" => "rk-http", "room_key_epoch" => 1} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/rk-http/room_key/rotate", %{})
             |> json_response(200)

    assert %{"error" => "owner_only"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest)
             |> post("/api/v1/rooms/rk-http/room_key/rotate", %{})
             |> json_response(403)

    assert %{"room_key_epoch" => 1, "room_key" => new_key} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/rk-http/tokens", token_params(%{role: "host"}))
             |> json_response(200)

    # Key material + epoch bump: AEAD open(old_key, new_epoch) fails in
    # protocol `wire_aead::tests::wrong_epoch_fails` / wrong_key (x00a0 DoD).
    assert new_key != old_key
  end

  test "public kick notifies Gateway revoke (x015c) and denies new Token (x0105)", %{
    conn: conn,
    signer: signer
  } do
    owner = "c0c0c0c0-c0c0-c0c0-c0c0-c0c0c0c0c0c0"
    guest = "d0d0d0d0-d0d0-d0d0-d0d0-d0d0d0d0d0d0"
    room = "kick-deny-http"

    previous_stub = Application.get_env(:world, :gateway_notify_stub)
    Application.put_env(:world, :gateway_notify_stub, self())

    on_exit(fn ->
      if previous_stub == nil do
        Application.delete_env(:world, :gateway_notify_stub)
      else
        Application.put_env(:world, :gateway_notify_stub, previous_stub)
      end
    end)

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    assert %{"token" => _ok} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest)
             |> post("/api/v1/rooms/#{room}/tokens", token_params(%{role: "guest"}))
             |> json_response(200)

    assert %{"room_key_epoch" => 1, "denied_subs" => [^guest]} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/kick", %{sub: guest})
             |> json_response(200)

    assert_receive {:gateway_revoke, ^room, ^guest, "kick"}

    assert %{"error" => "sub_denied"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest)
             |> post("/api/v1/rooms/#{room}/tokens", token_params(%{role: "guest"}))
             |> json_response(403)

    # Owner can still mint Token after kick.
    assert %{"token" => host_tok, "room_key_epoch" => 1} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/tokens", token_params(%{role: "host"}))
             |> json_response(200)

    # #405: epoch probe surfaces denied_subs so host can reclaim Presence.
    assert %{
             "room_id" => ^room,
             "room_key_epoch" => 1,
             "denied_subs" => [^guest]
           } =
             build_conn()
             |> put_req_header("authorization", "Bearer #{host_tok}")
             |> get("/api/v1/rooms/#{room}/room_key_epoch")
             |> json_response(200)

    # Re-kick already-denied: idempotent (no further epoch bump) but still notifies Gateway.
    assert %{"room_key_epoch" => 1, "denied_subs" => [^guest]} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/kick", %{sub: guest})
             |> json_response(200)

    assert_receive {:gateway_revoke, ^room, ^guest, "kick"}

    assert {:ok, _} = World.Rooms.set_eligible_host_subs(room, owner, [guest])

    assert %{"error" => "takeover_forbidden"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest)
             |> post("/api/v1/rooms/#{room}/takeover", %{})
             |> json_response(403)

    # Denied sub cannot be nominated for handover (x0105).
    assert %{"error" => "invalid_target"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/handover", %{target_sub: guest})
             |> json_response(422)

    assert %{"error" => "owner_only"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest)
             |> post("/api/v1/rooms/#{room}/kick", %{sub: owner})
             |> json_response(403)

    assert %{"error" => "invalid_target"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/kick", %{sub: owner})
             |> json_response(422)

    # host role Token issue is also sub_denied.
    assert %{"error" => "sub_denied"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest)
             |> post("/api/v1/rooms/#{room}/tokens", token_params(%{role: "host"}))
             |> json_response(403)

    # Undeny via PUT (shrink-only) restores Token issue without requiring another rotate.
    assert %{"denied_subs" => []} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> put("/api/v1/rooms/#{room}/denied", %{subs: []})
             |> json_response(200)

    assert %{"token" => _restored, "room_key_epoch" => 1} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, guest)
             |> post("/api/v1/rooms/#{room}/tokens", token_params(%{role: "guest"}))
             |> json_response(200)

    other = "e0e0e0e0-e0e0-e0e0-e0e0-e0e0e0e0e0e0"

    # PUT that adds a new deny rotates in the same request and notifies Gateway (x015c).
    assert %{"denied_subs" => [^other]} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> put("/api/v1/rooms/#{room}/denied", %{subs: [other]})
             |> json_response(200)

    assert_receive {:gateway_revoke, ^room, ^other, "denied"}

    assert {:ok, %{room_key_epoch: 2}} = World.Rooms.get(room)

    assert %{"error" => "sub_denied"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, other)
             |> post("/api/v1/rooms/#{room}/tokens", token_params(%{role: "guest"}))
             |> json_response(403)
  end

  test "catalog omits kicked viewer; undeny restores (#406)", %{
    conn: conn,
    signer: signer
  } do
    owner = "c406c406-c406-c406-c406-c406c406c406"
    guest = "d406d406-d406-d406-d406-d406d406d406"
    other = "e406e406-e406-e406-e406-e406e406e406"
    room = "kick-catalog-omit"

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    activate_host!(signer, owner, room)

    before =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> get("/api/v1/rooms")
      |> json_response(200)

    assert room in Enum.map(before["rooms"], & &1["room_id"])

    assert %{"denied_subs" => [^guest]} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/kick", %{sub: guest})
             |> json_response(200)

    denied_catalog =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> get("/api/v1/rooms")
      |> json_response(200)

    refute room in Enum.map(denied_catalog["rooms"], & &1["room_id"])

    other_catalog =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, other)
      |> get("/api/v1/rooms")
      |> json_response(200)

    assert room in Enum.map(other_catalog["rooms"], & &1["room_id"])

    assert %{"denied_subs" => []} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> put("/api/v1/rooms/#{room}/denied", %{subs: []})
             |> json_response(200)

    restored =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, guest)
      |> get("/api/v1/rooms")
      |> json_response(200)

    assert room in Enum.map(restored["rooms"], & &1["room_id"])
  end

  test "set_denied replace does not resurrect removed sub after concurrent kick merge (x0105)", %{
    signer: signer
  } do
    owner = "f1f1f1f1-f1f1-f1f1-f1f1-f1f1f1f1f1f1"
    a = "a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1"
    b = "b1b1b1b1-b1b1-b1b1-b1b1-b1b1b1b1b1b1"
    room = "kick-deny-replace"

    assert {:ok, ^room, _, _} = World.Rooms.create(room, owner, "public")
    assert {:ok, 1, [^a]} = World.Rooms.kick_sub(room, owner, a)

    # Absolute replace to [b] must not keep `a` via merge-on-conflict.
    assert {:ok, [^b]} = World.Rooms.set_denied_subs(room, owner, [b])
    assert {:ok, room_row} = World.Rooms.get(room)
    assert World.Rooms.denied_subs(room_row) == [b]
    assert room_row.room_key_epoch == 2
    _ = signer
  end

  test "kick clears matching handover candidate (x0105)", %{conn: conn, signer: signer} do
    owner = "c2c2c2c2-c2c2-c2c2-c2c2-c2c2c2c2c2c2"
    guest = "d2d2d2d2-d2d2-d2d2-d2d2-d2d2d2d2d2d2"
    room = "kick-clear-cand"

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    # Nominate before deny so kick must clear the candidate.
    assert {:ok, _} = World.Rooms.set_eligible_host_subs(room, owner, [guest])

    assert %{"handover_candidate_sub" => ^guest} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/handover", %{target_sub: guest})
             |> json_response(200)

    assert %{"denied_subs" => [^guest], "room_key_epoch" => 1} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/kick", %{sub: guest})
             |> json_response(200)

    assert {:ok, cleared} = World.Rooms.get(room)
    assert cleared.handover_candidate_sub == nil
    assert cleared.handover_candidate_expires_at == nil
  end

  test "idempotent kick clears DB candidate without relying on in-memory cand (x0105)", %{
    signer: signer
  } do
    owner = "c3c3c3c3-c3c3-c3c3-c3c3-c3c3c3c3c3c3"
    guest = "d3d3d3d3-d3d3-d3d3-d3d3-d3d3d3d3d3d3"
    room = "kick-clear-stale"

    assert {:ok, ^room, _, _} = World.Rooms.create(room, owner, "public")
    assert {:ok, 1, [^guest]} = World.Rooms.kick_sub(room, owner, guest)

    # Stuck / raced candidate row while already denied (nominate API would 422).
    expires =
      DateTime.utc_now() |> DateTime.add(600, :second) |> DateTime.truncate(:second)

    assert {:ok, _} =
             World.Repo.query(
               """
               UPDATE rooms
               SET handover_candidate_sub = ?,
                   handover_candidate_expires_at = ?,
                   updated_at = CURRENT_TIMESTAMP
               WHERE room_id = ?
               """,
               [guest, expires, room]
             )

    # Idempotent re-kick: clear path must UPDATE by deny target vs DB column.
    assert {:ok, 1, [^guest]} = World.Rooms.kick_sub(room, owner, guest)
    assert {:ok, cleared} = World.Rooms.get(room)
    assert cleared.handover_candidate_sub == nil
    assert cleared.handover_candidate_expires_at == nil
    _ = signer
  end

  test "set_denied rotate clears candidate via deny-list bind not snap cand (x0105)", %{
    signer: signer
  } do
    owner = "c4c4c4c4-c4c4-c4c4-c4c4-c4c4c4c4c4c4"
    guest = "d4d4d4d4-d4d4-d4d4-d4d4-d4d4d4d4d4d4"
    room = "kick-clear-race"

    assert {:ok, ^room, _, _} = World.Rooms.create(room, owner, "public")

    expires =
      DateTime.utc_now() |> DateTime.add(600, :second) |> DateTime.truncate(:second)

    # Candidate present only in DB before rotate CAS (json_each(denied) must clear it).
    assert {:ok, _} =
             World.Repo.query(
               """
               UPDATE rooms
               SET handover_candidate_sub = ?,
                   handover_candidate_expires_at = ?,
                   updated_at = CURRENT_TIMESTAMP
               WHERE room_id = ?
               """,
               [guest, expires, room]
             )

    assert {:ok, [^guest]} = World.Rooms.set_denied_subs(room, owner, [guest])
    assert {:ok, cleared} = World.Rooms.get(room)
    assert cleared.handover_candidate_sub == nil
    assert cleared.handover_candidate_expires_at == nil
    _ = signer
  end

  test "kick active host clears lease; renew 403; owner takeover ok (x010e)", %{
    conn: conn,
    signer: signer
  } do
    owner = "c5c5c5c5-c5c5-c5c5-c5c5-c5c5c5c5c5c5"
    host = "d5d5d5d5-d5d5-d5d5-d5d5-d5d5d5d5d5d5"
    room = "kick-active-host"
    {pub, priv} = TestAuthHelpers.session_keypair()
    host_pub = :crypto.strong_rand_bytes(32) |> Base.url_encode64(padding: false)

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    assert {:ok, _} = World.Rooms.set_eligible_host_subs(room, owner, [host])

    assert %{"state" => "dormant", "active_host_sub" => ^host} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, host)
             |> post("/api/v1/rooms/#{room}/takeover", %{})
             |> json_response(200)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, host)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    assert {:ok, %{state: "active", active_host_sub: ^host}} =
             World.Rooms.activate_as_host(room, host)

    assert %{"denied_subs" => [^host], "room_key_epoch" => 1} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/kick", %{sub: host})
             |> json_response(200)

    assert {:ok, after_kick} = World.Rooms.get(room)
    assert after_kick.active_host_sub == nil
    assert after_kick.state == "dormant"
    assert after_kick.host_lease_expires_at == nil

    # Stale host Token must not renew lease / host_keys after kick.
    assert {:error, :sub_denied} = World.Rooms.renew_host_lease(room, host)
    assert {:error, :sub_denied} = World.Rooms.ensure_active_host(room, host)

    assert %{"error" => "sub_denied"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/host_keys",
               %{host_pub: host_pub}
             )
             |> json_response(403)

    # Owner can claim immediately (room unclaimed dormant).
    assert %{"state" => "dormant", "active_host_sub" => ^owner} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/takeover", %{})
             |> json_response(200)
  end

  test "kick claimed-dormant host clears claim so owner can takeover (x010e)", %{
    conn: conn,
    signer: signer
  } do
    owner = "c6c6c6c6-c6c6-c6c6-c6c6-c6c6c6c6c6c6"
    host = "d6d6d6d6-d6d6-d6d6-d6d6-d6d6d6d6d6d6"
    room = "kick-claimed-host"

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    assert {:ok, _} = World.Rooms.set_eligible_host_subs(room, owner, [host])

    assert %{"state" => "dormant", "active_host_sub" => ^host} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, host)
             |> post("/api/v1/rooms/#{room}/takeover", %{})
             |> json_response(200)

    assert {:ok, 1, [^host]} = World.Rooms.kick_sub(room, owner, host)
    assert {:ok, cleared} = World.Rooms.get(room)
    assert cleared.active_host_sub == nil
    assert cleared.state == "dormant"
    assert cleared.host_lease_expires_at == nil

    assert %{"state" => "dormant", "active_host_sub" => ^owner} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms/#{room}/takeover", %{})
             |> json_response(200)
  end

  test "scene append over entry budget returns 413 (x00a2)", %{
    conn: conn,
    signer: signer,
    spawn_signer: spawn_signer
  } do
    owner = "f0f0f0f0-f0f0-f0f0-f0f0-f0f0f0f0f0f0"
    {pub, priv} = TestAuthHelpers.session_keypair()
    room = "budget-http"

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    scene =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    {:ok, canon, overlay} = World.Rooms.unpack_revision(scene["revision"])

    entries =
      for i <- 1..World.SceneBudget.max_entries() do
        %{"entity_id" => i, "blake3" => String.duplicate("ab", 32)}
      end

    encoded =
      Jason.encode!(%{
        "revision" => canon,
        "entries" => entries,
        "locomotion" => scene["locomotion"] || %{}
      })

    assert {:ok, _} =
             World.Repo.query("UPDATE rooms SET scene = ? WHERE room_id = ?", [encoded, room])

    assert {:ok, packed} = World.Rooms.pack_revision(canon, overlay)

    assert %{"error" => "scene_budget_exceeded"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/entries",
               with_spawn_ticket(
                 %{
                   blake3: String.duplicate("cd", 32),
                   expected_revision: packed
                 },
                 spawn_signer,
                 owner,
                 room
               )
             )
             |> json_response(413)
  end

  test "overlay append without spawn_ticket returns 403 spawn_ticket_required (x00b5)", %{
    conn: conn,
    signer: signer
  } do
    owner = "c5c5c5c5-c5c5-c5c5-c5c5-c5c5c5c5c5c5"
    room = "overlay-ticket-req"
    blake3 = String.duplicate("ab", 32)
    {pub, priv} = TestAuthHelpers.session_keypair()

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    scene =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    assert %{"error" => "spawn_ticket_required"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/overlay/entries",
               %{blake3: blake3, expected_revision: scene["revision"]}
             )
             |> json_response(403)
  end

  test "scene append without spawn_ticket returns 403 spawn_ticket_required (x00b5)", %{
    conn: conn,
    signer: signer
  } do
    owner = "d5d5d5d5-d5d5-d5d5-d5d5-d5d5d5d5d5d5"
    room = "scene-ticket-req"
    blake3 = String.duplicate("cd", 32)
    {pub, priv} = TestAuthHelpers.session_keypair()

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    scene =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    assert %{"error" => "spawn_ticket_required"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/entries",
               %{blake3: blake3, expected_revision: scene["revision"]}
             )
             |> json_response(403)
  end

  test "overlay rejects wrong-room / reused / foreign blake3 spawn tickets (x00b5)", %{
    conn: conn,
    signer: signer,
    spawn_signer: spawn_signer
  } do
    owner = "e5e5e5e5-e5e5-e5e5-e5e5-e5e5e5e5e5e5"
    room = "overlay-ticket-inv"
    blake3 = String.duplicate("11", 32)
    other_blake3 = String.duplicate("22", 32)
    {pub, priv} = TestAuthHelpers.session_keypair()

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    scene =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    wrong_room =
      TestSpawnTicketHelpers.spawn_ticket(spawn_signer,
        sub: owner,
        room_id: "other-room",
        blake3s: [blake3]
      )

    assert %{"error" => "spawn_ticket_invalid"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/overlay/entries",
               %{
                 blake3: blake3,
                 expected_revision: scene["revision"],
                 spawn_ticket: wrong_room
               }
             )
             |> json_response(403)

    foreign =
      TestSpawnTicketHelpers.spawn_ticket(spawn_signer,
        sub: owner,
        room_id: room,
        blake3s: [other_blake3]
      )

    assert %{"error" => "spawn_ticket_invalid"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/overlay/entries",
               %{
                 blake3: blake3,
                 expected_revision: scene["revision"],
                 spawn_ticket: foreign
               }
             )
             |> json_response(403)

    ticket =
      TestSpawnTicketHelpers.spawn_ticket(spawn_signer,
        sub: owner,
        room_id: room,
        blake3s: [blake3]
      )

    assert %{"entries" => _} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/overlay/entries",
               %{
                 blake3: blake3,
                 expected_revision: scene["revision"],
                 spawn_ticket: ticket
               }
             )
             |> json_response(200)

    scene2 =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    # Same (jti,blake3) reuse after successful consume → invalid.
    assert %{"error" => "spawn_ticket_invalid"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/overlay/entries",
               %{
                 blake3: blake3,
                 expected_revision: scene2["revision"],
                 spawn_ticket: ticket
               }
             )
             |> json_response(403)
  end

  test "overlay accepts editor ticket via editor_subs without editor Room Token (x00b5)", %{
    conn: conn,
    signer: signer,
    spawn_signer: spawn_signer
  } do
    owner = "f5f5f5f5-f5f5-f5f5-f5f5-f5f5f5f5f5f5"
    editor = "a6a6a6a6-a6a6-a6a6-a6a6-a6a6a6a6a6a6"
    room = "overlay-editor-role"
    blake3 = String.duplicate("33", 32)
    {pub, priv} = TestAuthHelpers.session_keypair()

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    assert :ok = World.Rooms.set_editor_subs(room, owner, [editor])

    # Owner host Token only — editor never gets Token.generate / ledger note.
    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post(
        "/api/v1/rooms/#{room}/tokens",
        token_params(%{role: "host", session_pub: TestAuthHelpers.session_pub_b64(pub)})
      )
      |> json_response(200)

    scene =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    ticket =
      TestSpawnTicketHelpers.spawn_ticket(spawn_signer,
        sub: editor,
        room_id: room,
        blake3s: [blake3]
      )

    assert %{"entries" => entries} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/overlay/entries",
               %{
                 blake3: blake3,
                 expected_revision: scene["revision"],
                 spawn_ticket: ticket
               }
             )
             |> json_response(200)

    assert Enum.any?(entries, fn e -> e["blake3"] == blake3 end)
  end

  test "relation_changed rotates social rooms owned by either party (x00a0)", %{
    conn: conn,
    signer: signer
  } do
    owner = "c0c0c0c0-c0c0-c0c0-c0c0-c0c0c0c0c0c0"
    friend = "d0d0d0d0-d0d0-d0d0-d0d0-d0d0d0d0d0d0"

    assert %{"room_id" => "rel-friends"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "rel-friends", visibility: "friends"})
             |> json_response(201)

    assert %{"room_id" => "rel-public"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "rel-public", visibility: "public"})
             |> json_response(201)

    {:ok, before} = World.Rooms.get("rel-friends")
    assert before.room_key_epoch == 0
    old_key = before.room_key

    assert %{"ok" => true, "rotated" => rotated} =
             build_conn()
             |> put_req_header("x-alchemy-internal-token", "dev-internal-token")
             |> post("/internal/v1/relation_changed", %{
               sub_a: owner,
               sub_b: friend,
               reason: "unfriend"
             })
             |> json_response(200)

    assert Enum.any?(rotated, fn
             %{"room_id" => "rel-friends", "room_key_epoch" => 1} -> true
             _ -> false
           end)

    refute Enum.any?(rotated, fn
             %{"room_id" => "rel-public"} -> true
             _ -> false
           end)

    {:ok, after_friends} = World.Rooms.get("rel-friends")
    assert after_friends.room_key_epoch == 1
    assert after_friends.room_key != old_key

    {:ok, after_public} = World.Rooms.get("rel-public")
    assert after_public.room_key_epoch == 0
  end

  test "relation_changed rotates followers room on unfollow pair (x00d7)", %{
    conn: conn,
    signer: signer
  } do
    owner = "e0e0e0e0-e0e0-e0e0-e0e0-e0e0e0e0e0e0"
    follower = "f0f0f0f0-f0f0-f0f0-f0f0-f0f0f0f0f0f0"

    assert %{"room_id" => "rel-followers"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "rel-followers", visibility: "followers"})
             |> json_response(201)

    {:ok, before} = World.Rooms.get("rel-followers")
    old_key = before.room_key

    assert %{"ok" => true, "rotated" => rotated} =
             build_conn()
             |> put_req_header("x-alchemy-internal-token", "dev-internal-token")
             |> post("/internal/v1/relation_changed", %{
               event_id: "evt-unfollow-followers-1",
               sub_a: follower,
               sub_b: owner,
               reason: "unfollow",
               affected_owner_subs: [owner, follower]
             })
             |> json_response(200)

    assert Enum.any?(rotated, fn
             %{"room_id" => "rel-followers", "room_key_epoch" => 1} -> true
             _ -> false
           end)

    {:ok, after_followers} = World.Rooms.get("rel-followers")
    assert after_followers.room_key_epoch == 1
    assert after_followers.room_key != old_key
  end

  test "relation_changed rotates third-party friends_plus owner (x00d7)", %{
    conn: conn,
    signer: signer
  } do
    alice = "a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1"
    bob = "b1b1b1b1-b1b1-b1b1-b1b1-b1b1b1b1b1b1"
    carol = "c1c1c1c1-c1c1-c1c1-c1c1-c1c1c1c1c1c1"

    assert %{"room_id" => "rel-fof"} =
             conn
             |> TestAuthHelpers.put_auth(signer, alice)
             |> post("/api/v1/rooms", %{room_id: "rel-fof", visibility: "friends_plus"})
             |> json_response(201)

    {:ok, before} = World.Rooms.get("rel-fof")
    old_key = before.room_key

    assert %{"ok" => true, "rotated" => rotated} =
             build_conn()
             |> put_req_header("x-alchemy-internal-token", "dev-internal-token")
             |> post("/internal/v1/relation_changed", %{
               event_id: "evt-fof-1",
               sub_a: bob,
               sub_b: carol,
               reason: "unfriend",
               affected_owner_subs: [alice, bob, carol]
             })
             |> json_response(200)

    assert Enum.any?(rotated, fn
             %{"room_id" => "rel-fof", "room_key_epoch" => 1} -> true
             _ -> false
           end)

    {:ok, after_fof} = World.Rooms.get("rel-fof")
    assert after_fof.room_key_epoch == 1
    assert after_fof.room_key != old_key
  end

  test "relation_changed event_id is idempotent (x00d7)", %{conn: conn, signer: signer} do
    owner = "d1d1d1d1-d1d1-d1d1-d1d1-d1d1d1d1d1d1"
    other = "e1e1e1e1-e1e1-e1e1-e1e1-e1e1e1e1e1e1"

    assert %{"room_id" => "rel-idem"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "rel-idem", visibility: "friends"})
             |> json_response(201)

    body = %{
      event_id: "evt-idem-1",
      sub_a: owner,
      sub_b: other,
      reason: "unfriend",
      affected_owner_subs: [owner, other]
    }

    refute World.RelationEvents.applied?("evt-idem-1")

    assert %{"ok" => true, "rotated" => rotated} =
             build_conn()
             |> put_req_header("x-alchemy-internal-token", "dev-internal-token")
             |> post("/internal/v1/relation_changed", body)
             |> json_response(200)

    assert Enum.any?(rotated, fn
             %{"room_id" => "rel-idem", "room_key_epoch" => 1} -> true
             _ -> false
           end)

    assert World.RelationEvents.applied?("evt-idem-1") == true

    assert %{"ok" => true, "already_applied" => true, "rotated" => []} =
             build_conn()
             |> put_req_header("x-alchemy-internal-token", "dev-internal-token")
             |> post("/internal/v1/relation_changed", body)
             |> json_response(200)

    {:ok, after_idem} = World.Rooms.get("rel-idem")
    assert after_idem.room_key_epoch == 1
  end

  test "relation_changed rotates third-party followers_plus owner (x00d7)", %{
    conn: conn,
    signer: signer
  } do
    alice = "a2a2a2a2-a2a2-a2a2-a2a2-a2a2a2a2a2a2"
    bob = "b2b2b2b2-b2b2-b2b2-b2b2-b2b2b2b2b2b2"
    carol = "c2c2c2c2-c2c2-c2c2-c2c2-c2c2c2c2c2c2"

    assert %{"room_id" => "rel-fop"} =
             conn
             |> TestAuthHelpers.put_auth(signer, alice)
             |> post("/api/v1/rooms", %{room_id: "rel-fop", visibility: "followers_plus"})
             |> json_response(201)

    {:ok, before} = World.Rooms.get("rel-fop")
    old_key = before.room_key

    assert %{"ok" => true, "rotated" => rotated} =
             build_conn()
             |> put_req_header("x-alchemy-internal-token", "dev-internal-token")
             |> post("/internal/v1/relation_changed", %{
               event_id: "evt-fop-1",
               sub_a: carol,
               sub_b: bob,
               reason: "unfollow",
               affected_owner_subs: [alice, bob, carol]
             })
             |> json_response(200)

    assert Enum.any?(rotated, fn
             %{"room_id" => "rel-fop", "room_key_epoch" => 1} -> true
             _ -> false
           end)

    {:ok, after_fop} = World.Rooms.get("rel-fop")
    assert after_fop.room_key_epoch == 1
    assert after_fop.room_key != old_key
  end

  test "mid-batch storage_error returns 503 and leaves event unrecorded (x00d7)", %{
    conn: conn,
    signer: signer
  } do
    owner_a = "b3b3b3b3-b3b3-b3b3-b3b3-b3b3b3b3b3b3"
    owner_b = "c3c3c3c3-c3c3-c3c3-c3c3-c3c3c3c3c3c3"
    other = "d3d3d3d3-d3d3-d3d3-d3d3-d3d3d3d3d3d3"

    assert %{"room_id" => "rel-mid-a"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner_a)
             |> post("/api/v1/rooms", %{room_id: "rel-mid-a", visibility: "friends"})
             |> json_response(201)

    assert %{"room_id" => "rel-mid-b"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, owner_b)
             |> post("/api/v1/rooms", %{room_id: "rel-mid-b", visibility: "friends"})
             |> json_response(201)

    previous = Application.get_env(:world, :relation_rotate_fail_after)
    # After 1 successful rotate, inject storage_error before the second room.
    Application.put_env(:world, :relation_rotate_fail_after, 1)

    on_exit(fn ->
      if previous == nil,
        do: Application.delete_env(:world, :relation_rotate_fail_after),
        else: Application.put_env(:world, :relation_rotate_fail_after, previous)
    end)

    event_id = "evt-mid-batch-1"

    assert %{"error" => "storage_unavailable"} =
             build_conn()
             |> put_req_header("x-alchemy-internal-token", "dev-internal-token")
             |> post("/internal/v1/relation_changed", %{
               event_id: event_id,
               sub_a: owner_a,
               sub_b: other,
               reason: "unfriend",
               affected_owner_subs: [owner_a, owner_b, other]
             })
             |> json_response(503)

    refute World.RelationEvents.applied?(event_id)

    {:ok, room_a} = World.Rooms.get("rel-mid-a")
    {:ok, room_b} = World.Rooms.get("rel-mid-b")
    # Exactly one of the two social rooms rotated before the inject fired.
    assert room_a.room_key_epoch + room_b.room_key_epoch == 1
  end

  test "unrecorded event_id remains retriable after inbox wipe (x00d7)", %{
    conn: conn,
    signer: signer
  } do
    owner = "f2f2f2f2-f2f2-f2f2-f2f2-f2f2f2f2f2f2"
    other = "a3a3a3a3-a3a3-a3a3-a3a3-a3a3a3a3a3a3"

    assert %{"room_id" => "rel-retry"} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: "rel-retry", visibility: "followers"})
             |> json_response(201)

    body = %{
      event_id: "evt-retry-1",
      sub_a: other,
      sub_b: owner,
      reason: "unfollow",
      affected_owner_subs: [owner, other]
    }

    assert %{"ok" => true} =
             build_conn()
             |> put_req_header("x-alchemy-internal-token", "dev-internal-token")
             |> post("/internal/v1/relation_changed", body)
             |> json_response(200)

    {:ok, after_first} = World.Rooms.get("rel-retry")
    assert after_first.room_key_epoch == 1

    # Simulate incomplete record (crash before inbox write): wipe event so retry can close.
    assert {:ok, _} =
             World.Repo.query("DELETE FROM relation_events WHERE event_id = ?", ["evt-retry-1"])

    refute World.RelationEvents.applied?("evt-retry-1")

    assert %{"ok" => true, "rotated" => rotated} =
             build_conn()
             |> put_req_header("x-alchemy-internal-token", "dev-internal-token")
             |> post("/internal/v1/relation_changed", body)
             |> json_response(200)

    assert Enum.any?(rotated, fn
             %{"room_id" => "rel-retry", "room_key_epoch" => 2} -> true
             _ -> false
           end)

    {:ok, after_retry} = World.Rooms.get("rel-retry")
    assert after_retry.room_key_epoch == 2
  end
end
