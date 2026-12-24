defmodule WorldWeb.RoomSceneSaveCreatedNodesTest do
  use WorldWeb.ConnCase, async: false

  alias World.AssetUri
  alias World.Rooms.Scene.SavePatches
  alias World.SceneBudget
  alias World.TestAuthHelpers
  alias World.TestSpawnTicketHelpers

  @mesh_blake3 "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
  @tex_blake3 "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"

  setup do
    %{signer: signer} = TestAuthHelpers.install_test_auth!()
    %{signer: spawn_signer} = TestSpawnTicketHelpers.install_test_assets_jwks!()
    %{signer: signer, spawn_signer: spawn_signer}
  end

  defp boot_room(conn, signer, owner, room) do
    {pub, priv} = TestAuthHelpers.session_keypair()

    assert %{"room_id" => ^room} =
             conn
             |> TestAuthHelpers.put_auth(signer, owner)
             |> post("/api/v1/rooms", %{room_id: room, visibility: "public"})
             |> json_response(201)

    %{"token" => host_token} =
      build_conn()
      |> TestAuthHelpers.put_auth(signer, owner)
      |> post("/api/v1/rooms/#{room}/tokens", %{
        role: "host",
        session_pub: TestAuthHelpers.session_pub_b64(pub)
      })
      |> json_response(200)

    scene0 =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    {host_token, priv, scene0}
  end

  test "created_nodes hierarchy + sparse attrs + canonical pose/meta update + components round-trip (s-1104)",
       %{conn: conn, signer: signer, spawn_signer: spawn_signer} do
    owner = "11041104-1104-4104-8104-110411041104"
    room = "scene-save-s1104-roundtrip"
    {host_token, priv, scene0} = boot_room(conn, signer, owner, room)
    canon_id = hd(scene0["entries"])["entity_id"]

    tex_uri_hex = Base.encode16("alch:///blob/#{@tex_blake3}", case: :lower)

    tex_ticket =
      TestSpawnTicketHelpers.spawn_ticket(spawn_signer,
        sub: owner,
        room_id: room,
        blake3s: [@tex_blake3]
      )

    saved =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room}/scene/save",
        %{
          expected_revision: scene0["revision"],
          created_nodes: [
            %{
              entity_id: 500,
              blake3: "",
              x: 1.5,
              y: 2.25,
              z: -3.0,
              qx: 0.0,
              qy: 0.0,
              qz: 0.0,
              qw: 1.0,
              sx: 2.0,
              sy: 1.5,
              sz: 0.5,
              parent_entity_id: 0,
              name: "BoxRoot",
              active: true,
              edit_scope_owner_sub: "editor-sub-1"
            },
            %{
              entity_id: 501,
              blake3: "",
              x: 0.0,
              y: 0.5,
              z: 0.0,
              parent_entity_id: 500,
              name: "HiddenChild",
              active: false,
              edit_scope_owner_sub: ""
            }
          ],
          fields: [
            %{
              entity_id: canon_id,
              x: 9.0,
              y: 4.5,
              z: -1.25,
              qx: 0.0,
              qy: 0.70710678,
              qz: 0.0,
              qw: 0.70710678,
              sx: 1.25,
              sy: 1.25,
              sz: 1.25,
              name: "MovedCanon",
              active: false,
              edit_scope_owner_sub: "owner-scope"
            }
          ],
          components: [
            %{
              component_id: 9001,
              owner_entity_id: 500,
              kind: 10,
              enabled: true,
              props: []
            },
            %{
              component_id: 9002,
              owner_entity_id: 501,
              kind: AssetUri.kind_texture_2d(),
              enabled: true,
              props: [
                %{
                  prop_key: AssetUri.prop_texture_2d_asset_uri(),
                  value_hex: tex_uri_hex
                }
              ]
            }
          ],
          asset_tickets: [%{blake3: @tex_blake3, spawn_ticket: tex_ticket}]
        }
      )
      |> json_response(200)

    assert saved["revision"] > scene0["revision"]

    reloaded =
      build_conn()
      |> TestAuthHelpers.get_host(host_token, priv, "/api/v1/rooms/#{room}/scene")
      |> json_response(200)

    by_id = Map.new(reloaded["entries"], &{&1["entity_id"], &1})
    assert by_id[500]["blake3"] == ""
    assert by_id[500]["name"] == "BoxRoot"
    assert by_id[500]["active"] == true
    assert by_id[500]["edit_scope_owner_sub"] == "editor-sub-1"
    assert by_id[500]["x"] == 1.5
    assert by_id[500]["sx"] == 2.0

    assert by_id[501]["parent_entity_id"] == 500
    assert by_id[501]["name"] == "HiddenChild"
    assert by_id[501]["active"] == false

    assert by_id[canon_id]["x"] == 9.0
    assert by_id[canon_id]["name"] == "MovedCanon"
    assert by_id[canon_id]["active"] == false
    assert by_id[canon_id]["edit_scope_owner_sub"] == "owner-scope"

    assert length(reloaded["components"]) == 2
  end

  test "parent cycle returns 422 parent_cycle (s-1104)", %{conn: conn, signer: signer} do
    owner = "11041104-1104-4104-8104-110411041105"
    room = "scene-save-s1104-cycle"
    {host_token, priv, scene0} = boot_room(conn, signer, owner, room)

    assert %{"error" => "parent_cycle"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: scene0["revision"],
                 created_nodes: [
                   %{entity_id: 600, blake3: "", parent_entity_id: 0},
                   %{entity_id: 601, blake3: "", parent_entity_id: 600}
                 ],
                 parents: [%{entity_id: 600, parent_entity_id: 601}]
               }
             )
             |> json_response(422)
  end

  test "fail-closed rejections: non-empty blake3, user-root id, orphan component, volatile UI kinds, bad name/sub",
       %{conn: conn, signer: signer} do
    owner = "11041104-1104-4104-8104-110411041106"
    room = "scene-save-s1104-rejects"
    {host_token, priv, scene0} = boot_room(conn, signer, owner, room)
    canon_id = hd(scene0["entries"])["entity_id"]
    rev = scene0["revision"]

    # 1) Non-empty blake3 on created_nodes -> 422 invalid_entry
    assert %{"error" => "invalid_entry"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: rev,
                 created_nodes: [%{entity_id: 700, blake3: @mesh_blake3}]
               }
             )
             |> json_response(422)

    # 2) Reserved user-root entity_id -> 422 invalid_entry
    user_root_id = World.Protocol.user_root_entity_first()

    assert %{"error" => "invalid_entry"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: rev,
                 created_nodes: [%{entity_id: user_root_id, blake3: ""}]
               }
             )
             |> json_response(422)

    # 3) Orphan component owner_entity_id -> 422 invalid_entry
    assert %{"error" => "invalid_entry"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: rev,
                 components: [
                   %{component_id: 1, owner_entity_id: 99_999, kind: 10, enabled: true, props: []}
                 ]
               }
             )
             |> json_response(422)

    # 4) Volatile UI component kinds (29, 30, 41) -> 422 invalid_entry
    for ui_kind <- [29, 30, 41] do
      assert %{"error" => "invalid_entry"} =
               build_conn()
               |> TestAuthHelpers.post_host_json(
                 host_token,
                 priv,
                 "/api/v1/rooms/#{room}/scene/save",
                 %{
                   expected_revision: rev,
                   components: [
                     %{
                       component_id: 100 + ui_kind,
                       owner_entity_id: canon_id,
                       kind: ui_kind,
                       enabled: true,
                       props: []
                     }
                   ]
                 }
               )
               |> json_response(422)
    end

    # 5) Invalid name (control char) and invalid edit_scope_owner_sub (too long) -> 422 invalid_entry
    assert %{"error" => "invalid_entry"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: rev,
                 created_nodes: [%{entity_id: 701, blake3: "", name: "bad\nname"}]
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
                 expected_revision: rev,
                 created_nodes: [
                   %{entity_id: 702, blake3: "", edit_scope_owner_sub: String.duplicate("a", 129)}
                 ]
               }
             )
             |> json_response(422)

    # 6) Unapproved StaticMesh and Texture2D blake3 -> 422 invalid_entry
    unapproved_hex = Base.encode16("alch:///blob/#{@mesh_blake3}", case: :lower)

    for {kind, prop_key} <- [
          {AssetUri.kind_static_mesh(), AssetUri.prop_static_mesh_asset_uri()},
          {AssetUri.kind_texture_2d(), AssetUri.prop_texture_2d_asset_uri()}
        ] do
      assert %{"error" => "invalid_entry"} =
               build_conn()
               |> TestAuthHelpers.post_host_json(
                 host_token,
                 priv,
                 "/api/v1/rooms/#{room}/scene/save",
                 %{
                   expected_revision: rev,
                   components: [
                     %{
                       component_id: 700 + kind,
                       owner_entity_id: canon_id,
                       kind: kind,
                       enabled: true,
                       props: [%{prop_key: prop_key, value_hex: unapproved_hex}]
                     }
                   ]
                 }
               )
               |> json_response(422)
    end
  end

  test "despawning a component owner without updating components rejects orphan components, and SceneBudget cap rejects overflow (s-1104)",
       %{conn: conn, signer: signer} do
    owner = "11041104-1104-4104-8104-110411041108"
    room = "scene-save-s1104-orphan-budget"
    {host_token, priv, scene0} = boot_room(conn, signer, owner, room)

    saved1 =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room}/scene/save",
        %{
          expected_revision: scene0["revision"],
          created_nodes: [%{entity_id: 900, blake3: ""}],
          components: [
            %{component_id: 9001, owner_entity_id: 900, kind: 10, enabled: true, props: []}
          ]
        }
      )
      |> json_response(200)

    # Despawning entity 900 while explicitly passing component 9001 referencing it -> 422.
    assert %{"error" => "invalid_entry"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: saved1["revision"],
                 despawns: [900],
                 components: [
                   %{component_id: 9001, owner_entity_id: 900, kind: 10, enabled: true, props: []}
                 ]
               }
             )
             |> json_response(422)

    # Despawning entity 900 while omitting `components` automatically prunes orphan component 9001.
    saved2 =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room}/scene/save",
        %{
          expected_revision: saved1["revision"],
          despawns: [900]
        }
      )
      |> json_response(200)

    refute Enum.any?(saved2["components"], &(&1["component_id"] == 9001))

    # SceneBudget max_entries overflow in created_nodes -> {:error, :scene_entries_exceeded}.
    too_many =
      for i <- 1..(SceneBudget.max_entries() + 1) do
        %{"entity_id" => 10_000 + i, "blake3" => "", "parent_entity_id" => 0}
      end

    assert {:error, :scene_entries_exceeded} =
             SavePatches.apply_save_created_nodes([], too_many)
  end

  test "combined Save: created_nodes + spawns + duplicates cross-referencing in deterministic order (s-1104)",
       %{conn: conn, signer: signer, spawn_signer: spawn_signer} do
    owner = "11041104-1104-4104-8104-110411041107"
    room = "scene-save-s1104-combined"
    {host_token, priv, scene0} = boot_room(conn, signer, owner, room)

    mesh_ticket =
      TestSpawnTicketHelpers.spawn_ticket(spawn_signer,
        sub: owner,
        room_id: room,
        blake3s: [@mesh_blake3]
      )

    # spawns(800) -> created_nodes(801 parent=800) -> duplicates(802 source=801, parent=801)
    saved =
      build_conn()
      |> TestAuthHelpers.post_host_json(
        host_token,
        priv,
        "/api/v1/rooms/#{room}/scene/save",
        %{
          expected_revision: scene0["revision"],
          spawns: [
            %{
              entity_id: 800,
              blake3: @mesh_blake3,
              spawn_ticket: mesh_ticket,
              parent_entity_id: 0
            }
          ],
          created_nodes: [
            %{
              entity_id: 801,
              blake3: "",
              parent_entity_id: 800,
              name: "ChildSlot"
            }
          ],
          duplicates: [
            %{
              entity_id: 802,
              source_entity_id: 801,
              blake3: "",
              parent_entity_id: 801
            }
          ]
        }
      )
      |> json_response(200)

    by_id = Map.new(saved["entries"], &{&1["entity_id"], &1})
    assert by_id[800]["blake3"] == @mesh_blake3
    assert by_id[801]["parent_entity_id"] == 800
    assert by_id[802]["parent_entity_id"] == 801
  end
end
