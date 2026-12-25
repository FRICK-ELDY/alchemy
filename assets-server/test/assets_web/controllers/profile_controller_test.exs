defmodule AssetsWeb.ProfileControllerTest do
  use AssetsWeb.ConnCase, async: false, cas: true

  alias Assets.Blobs
  alias Assets.Blobs.BlobGrant
  alias Assets.Drive
  alias Assets.Prefab.Payload
  alias Assets.RateLimit
  alias Assets.Repo
  alias Assets.TestAuthHelpers

  @sub_a "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
  @sub_b "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"

  setup do
    %{signer: signer} = TestAuthHelpers.install_test_auth!()
    RateLimit.reset()
    prev_quota = Application.get_env(:assets, :quota_limit_bytes)
    Application.put_env(:assets, :quota_limit_bytes, 65_536)

    on_exit(fn ->
      Application.put_env(:assets, :quota_limit_bytes, prev_quota)
    end)

    %{signer: signer}
  end

  defp minimal_glb(tag) do
    body = "glTF-avatar-" <> tag
    total = 12 + byte_size(body)
    <<"glTF", 2::little-32, total::little-32, body::binary>>
  end

  defp save_avatar_prefab!(owner_sub, name, tag \\ "default") do
    {:ok, avatar_obj, _} = Blobs.upload(owner_sub, minimal_glb(tag), "model/gltf-binary")
    uri_b64 = Base.encode64("alch:///blob/#{avatar_obj.blake3}")
    owner_b64 = Base.encode64(owner_sub)

    payload_map = %{
      "schema_version" => 2,
      "children" => [
        %{
          "local_id" => "avatar_0",
          "blake3" => avatar_obj.blake3,
          "trs" => %{
            "translation" => [0.0, 0.0, 0.0],
            "rotation" => [0.0, 0.0, 0.0, 1.0],
            "scale" => [1.0, 1.0, 1.0]
          }
        }
      ],
      "subtree" => %{
        "root_entity_id" => 1,
        "nodes" => [
          %{
            "entity_id" => 1,
            "parent" => nil,
            "trs" => %{
              "translation" => [0.0, 0.0, 0.0],
              "rotation" => [0.0, 0.0, 0.0, 1.0],
              "scale" => [1.0, 1.0, 1.0]
            },
            "props" => []
          }
        ],
        "components" => [
          %{
            "component_id" => 1,
            "owner" => 1,
            "kind" => 46,
            "enabled" => true,
            "props" => [
              %{"prop_key" => 4600, "type" => "bytes", "value" => uri_b64},
              %{"prop_key" => 4601, "type" => "bytes", "value" => owner_b64},
              %{"prop_key" => 4602, "type" => "f32", "value" => 1.58},
              %{"prop_key" => 4603, "type" => "u32", "value" => 1}
            ]
          }
        ]
      }
    }

    {:ok, payload} = Payload.validate(payload_map)
    {:ok, node} = Drive.save_prefab(owner_sub, name, payload)
    %{node: node, avatar_obj: avatar_obj}
  end

  test "GET returns null when equipped avatar is unset", %{conn: conn, signer: signer} do
    conn =
      conn
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> get("/api/v1/profile/equipped_avatar")

    assert %{"equipped_avatar" => nil} = json_response(conn, 200)
  end

  test "PUT upserts equipped avatar and GET returns resolved prefab + optional spawn_ticket", %{
    conn: conn,
    signer: signer
  } do
    %{node: node1, avatar_obj: obj1} = save_avatar_prefab!(@sub_a, "AvatarOne", "avatar-1")
    %{node: node2, avatar_obj: obj2} = save_avatar_prefab!(@sub_a, "AvatarTwo", "avatar-2")

    put_conn =
      conn
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> put_req_header("content-type", "application/json")
      |> put("/api/v1/profile/equipped_avatar", Jason.encode!(%{drive_node_id: node1.node_id}))

    assert %{
             "equipped_avatar" => %{
               "drive_node_id" => nid1,
               "blake3s" => [b3_1],
               "subtree" => %{"root_entity_id" => 1}
             }
           } = json_response(put_conn, 200)

    assert nid1 == node1.node_id
    assert b3_1 == obj1.blake3

    # Atomic upsert to second avatar
    put_conn2 =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> put_req_header("content-type", "application/json")
      |> put("/api/v1/profile/equipped_avatar", Jason.encode!(%{drive_node_id: node2.node_id}))

    assert %{"equipped_avatar" => %{"drive_node_id" => nid2, "blake3s" => [b3_2]}} =
             json_response(put_conn2, 200)

    assert nid2 == node2.node_id
    assert b3_2 == obj2.blake3

    # GET with room_id bundles short-lived spawn_ticket
    get_conn =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> get("/api/v1/profile/equipped_avatar?room_id=room-alpha-1")

    assert %{
             "equipped_avatar" => %{
               "drive_node_id" => ^nid2,
               "blake3s" => [^b3_2],
               "spawn_ticket" => ticket,
               "expires_in" => ttl
             }
           } = json_response(get_conn, 200)

    assert is_binary(ticket) and byte_size(ticket) > 20
    assert is_integer(ttl) and ttl > 0
  end

  test "DELETE clears equipped avatar idempotently (204)", %{conn: conn, signer: signer} do
    %{node: node} = save_avatar_prefab!(@sub_a, "AvatarDelete")

    _ =
      conn
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> put_req_header("content-type", "application/json")
      |> put("/api/v1/profile/equipped_avatar", Jason.encode!(%{drive_node_id: node.node_id}))

    del1 =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> delete("/api/v1/profile/equipped_avatar")

    assert del1.status == 204

    del2 =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> delete("/api/v1/profile/equipped_avatar")

    assert del2.status == 204

    get_conn =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> get("/api/v1/profile/equipped_avatar")

    assert %{"equipped_avatar" => nil} = json_response(get_conn, 200)
  end

  test "PUT rejects non-owner drive_node_id with 403 and missing node with 404", %{
    conn: conn,
    signer: signer
  } do
    %{node: alice_node} = save_avatar_prefab!(@sub_a, "AliceAvatar")

    # Bob tries to equip Alice's Drive node -> 403 forbidden
    bob_conn =
      conn
      |> TestAuthHelpers.put_auth(signer, @sub_b)
      |> put_req_header("content-type", "application/json")
      |> put(
        "/api/v1/profile/equipped_avatar",
        Jason.encode!(%{drive_node_id: alice_node.node_id})
      )

    assert %{"error" => "forbidden"} = json_response(bob_conn, 403)

    # Non-existent node -> 404 not_found
    missing_conn =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> put_req_header("content-type", "application/json")
      |> put(
        "/api/v1/profile/equipped_avatar",
        Jason.encode!(%{drive_node_id: "00000000-0000-0000-0000-000000000000"})
      )

    assert %{"error" => "not_found"} = json_response(missing_conn, 404)
  end

  test "PUT rejects non-avatar prefab and folder with 422", %{conn: conn, signer: signer} do
    {:ok, folder} = Drive.create_folder(@sub_a, "MyFolder")

    folder_conn =
      conn
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> put_req_header("content-type", "application/json")
      |> put("/api/v1/profile/equipped_avatar", Jason.encode!(%{drive_node_id: folder.node_id}))

    assert %{"error" => "unsupported_kind"} = json_response(folder_conn, 422)

    # Regular v1 prefab without AvatarRoot -> 422 invalid_avatar_prefab
    {:ok, mesh_obj, _} = Blobs.upload(@sub_a, "plain-mesh", "application/octet-stream")
    {:ok, v1_payload} = Payload.new(1, [%{local_id: "m0", blake3: mesh_obj.blake3, trs: nil}])
    {:ok, plain_node} = Drive.save_prefab(@sub_a, "PlainMesh", v1_payload)

    plain_conn =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> put_req_header("content-type", "application/json")
      |> put(
        "/api/v1/profile/equipped_avatar",
        Jason.encode!(%{drive_node_id: plain_node.node_id})
      )

    assert %{"error" => "invalid_avatar_prefab"} = json_response(plain_conn, 422)
  end

  test "revoked BlobGrant fails closed: PUT returns 403 and GET returns null", %{
    conn: conn,
    signer: signer
  } do
    %{node: node, avatar_obj: obj} = save_avatar_prefab!(@sub_a, "RevokedAvatar")

    # Equip while grant exists
    put_ok =
      conn
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> put_req_header("content-type", "application/json")
      |> put("/api/v1/profile/equipped_avatar", Jason.encode!(%{drive_node_id: node.node_id}))

    assert put_ok.status == 200

    # Revoke BlobGrant on avatar mesh
    grant = Repo.get_by!(BlobGrant, grantee_sub: @sub_a, blake3: obj.blake3)
    {:ok, _} = Repo.delete(grant)

    # GET fails closed to null
    get_conn =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> get("/api/v1/profile/equipped_avatar?room_id=room-1")

    assert %{"equipped_avatar" => nil} = json_response(get_conn, 200)

    # Subsequent PUT fails closed with 403 no_grant
    put_denied =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> put_req_header("content-type", "application/json")
      |> put("/api/v1/profile/equipped_avatar", Jason.encode!(%{drive_node_id: node.node_id}))

    assert %{"error" => "no_grant"} = json_response(put_denied, 403)
  end

  test "deleted DriveNode fails closed to null on GET", %{conn: conn, signer: signer} do
    %{node: node} = save_avatar_prefab!(@sub_a, "DeletedAvatar")

    put_ok =
      conn
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> put_req_header("content-type", "application/json")
      |> put("/api/v1/profile/equipped_avatar", Jason.encode!(%{drive_node_id: node.node_id}))

    assert put_ok.status == 200

    :ok = Drive.delete_node(@sub_a, node.node_id)

    get_conn =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> get("/api/v1/profile/equipped_avatar")

    assert %{"equipped_avatar" => nil} = json_response(get_conn, 200)
  end

  test "rejects unauthenticated requests with 401 and invalid room_id with 422", %{
    conn: conn,
    signer: signer
  } do
    unauth = get(conn, "/api/v1/profile/equipped_avatar")
    assert unauth.status == 401

    %{node: node} = save_avatar_prefab!(@sub_a, "BadRoomAvatar")

    _ =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> put_req_header("content-type", "application/json")
      |> put("/api/v1/profile/equipped_avatar", Jason.encode!(%{drive_node_id: node.node_id}))

    bad_room =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> get("/api/v1/profile/equipped_avatar?room_id=bad/room")

    assert %{"error" => "invalid_room_id"} = json_response(bad_room, 422)
  end

  test "subtree rejects undeclared AVATAR_ASSET_URI blake3 and volatile AvatarWearer kind 47" do
    b3 = String.duplicate("a", 64)
    uri_b64 = Base.encode64("alch:///blob/#{b3}")

    # Undeclared blake3 in children -> fail-closed error
    undeclared = %{
      "schema_version" => 2,
      "children" => [],
      "subtree" => %{
        "root_entity_id" => 1,
        "nodes" => [
          %{
            "entity_id" => 1,
            "parent" => nil,
            "trs" => %{
              "translation" => [0.0, 0.0, 0.0],
              "rotation" => [0.0, 0.0, 0.0, 1.0],
              "scale" => [1.0, 1.0, 1.0]
            },
            "props" => []
          }
        ],
        "components" => [
          %{
            "component_id" => 1,
            "owner" => 1,
            "kind" => 46,
            "enabled" => true,
            "props" => [%{"prop_key" => 4600, "type" => "bytes", "value" => uri_b64}]
          }
        ]
      }
    }

    assert {:error, :undeclared_subtree_blake3} = Payload.validate(undeclared)

    # Volatile AvatarWearer (kind 47) -> rejected
    wearer =
      put_in(undeclared["subtree"]["components"], [
        %{
          "component_id" => 1,
          "owner" => 1,
          "kind" => 47,
          "enabled" => true,
          "props" => []
        }
      ])

    assert {:error, :invalid_subtree_component} = Payload.validate(wearer)
  end

  test "enforces rate limit on /api/v1/profile/equipped_avatar (429)", %{
    conn: conn,
    signer: signer
  } do
    prev = Application.get_env(:assets, RateLimit)
    limits = Keyword.get(prev, :limits, %{})

    tight =
      Map.put(limits, :profile_equipped_avatar, %{
        ip: %{limit: 2, period_ms: 60_000},
        user: %{limit: 2, period_ms: 60_000}
      })

    Application.put_env(:assets, RateLimit, Keyword.put(prev, :limits, tight))
    RateLimit.reset()

    on_exit(fn ->
      Application.put_env(:assets, RateLimit, prev)
      RateLimit.reset()
    end)

    for _ <- 1..2 do
      res =
        conn
        |> TestAuthHelpers.put_auth(signer, @sub_a)
        |> get("/api/v1/profile/equipped_avatar")

      assert res.status == 200
    end

    throttled =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> get("/api/v1/profile/equipped_avatar")

    assert throttled.status == 429
  end

  test "PUT rejects AvatarRoot prefab missing AVATAR_ASSET_URI (prop_key 4600)", %{
    conn: conn,
    signer: signer
  } do
    {:ok, blob, _} = Blobs.upload(@sub_a, minimal_glb("empty-avatar"), "model/gltf-binary")

    payload = %{
      "schema_version" => 2,
      "children" => [
        %{
          "local_id" => "mesh_0",
          "blake3" => blob.blake3,
          "trs" => %{
            "translation" => [0.0, 0.0, 0.0],
            "rotation" => [0.0, 0.0, 0.0, 1.0],
            "scale" => [1.0, 1.0, 1.0]
          }
        }
      ],
      "subtree" => %{
        "root_entity_id" => 1,
        "nodes" => [
          %{
            "entity_id" => 1,
            "parent" => nil,
            "trs" => %{
              "translation" => [0.0, 0.0, 0.0],
              "rotation" => [0.0, 0.0, 0.0, 1.0],
              "scale" => [1.0, 1.0, 1.0]
            },
            "props" => [
              %{"prop_key" => 1, "type" => "bytes", "value" => Base.encode64(blob.blake3)}
            ]
          }
        ],
        "components" => [
          %{"component_id" => 10, "owner" => 1, "kind" => 46, "enabled" => true, "props" => []}
        ]
      }
    }

    {:ok, validated} = Payload.validate(payload)
    {:ok, node} = Drive.save_prefab(@sub_a, "EmptyAvatarRoot", validated)

    res =
      conn
      |> TestAuthHelpers.put_auth(signer, @sub_a)
      |> put_req_header("content-type", "application/json")
      |> put("/api/v1/profile/equipped_avatar", Jason.encode!(%{drive_node_id: node.node_id}))

    assert %{"error" => "invalid_avatar_prefab"} = json_response(res, 422)
  end
end
