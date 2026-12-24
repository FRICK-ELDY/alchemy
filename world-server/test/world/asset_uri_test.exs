defmodule World.AssetUriTest do
  use World.DataCase, async: false

  alias World.AssetUri
  alias World.PlaceHashes
  alias World.RoomParticipants
  alias World.Rooms
  alias World.TestProtocolTestdata
  alias World.TestSpawnTicketHelpers

  @owner "00000000-0000-4000-8000-000000000814"
  @coin_blake3 "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a"
  @other_blake3 "1111111111111111111111111111111111111111111111111111111111111111"
  @tex_blake3 "3333333333333333333333333333333333333333333333333333333333333333"

  test "shared protocol/testdata/asset_uri_vectors.json matches World.AssetUri" do
    assert {:ok, path} = TestProtocolTestdata.file_path("asset_uri_vectors.json")
    vectors = path |> File.read!() |> Jason.decode!()
    assert vectors["max_bytes"] == AssetUri.max_bytes()

    for %{"name" => name, "input" => input, "canonical" => expected_canonical} = c <-
          vectors["valid"] do
      assert {:ok, normalized} = AssetUri.normalize(input),
             "valid case #{name} failed normalize"

      assert normalized == expected_canonical, "canonical mismatch for #{name}"
      assert AssetUri.valid?(input)

      case c["kind"] do
        "empty" ->
          assert {:ok, :empty} = AssetUri.parse(input)
          assert :none == AssetUri.blob_blake3(input)

        "blob" ->
          assert {:ok, {:blob, auth, blake3}} = AssetUri.parse(input)
          assert auth == c["authority"]
          assert blake3 == c["blake3"]
          assert {:ok, ^blake3} = AssetUri.blob_blake3(input)
      end
    end

    for %{"name" => name, "input" => input} <- vectors["invalid"] do
      assert {:error, _} = AssetUri.parse(input),
             "invalid case #{name} (#{inspect(input)}) must fail closed"

      refute AssetUri.valid?(input)
      assert {:error, _} = AssetUri.normalize(input)
    end
  end

  test "PlaceHashes.from_scene collects StaticMesh component blake3s alongside entry blake3s" do
    uri_hex = Base.encode16("alch:///blob/#{@other_blake3}", case: :lower)

    scene = %{
      "entries" => [
        %{"entity_id" => 1, "blake3" => @coin_blake3},
        %{"entity_id" => 2, "blake3" => ""}
      ],
      "components" => [
        %{
          "component_id" => 9001,
          "owner_entity_id" => 2,
          "kind" => AssetUri.kind_static_mesh(),
          "enabled" => true,
          "props" => [
            %{
              "prop_key" => AssetUri.prop_static_mesh_asset_uri(),
              "value_hex" => uri_hex
            }
          ]
        }
      ]
    }

    assert PlaceHashes.from_scene(scene) == Enum.sort([@coin_blake3, @other_blake3])

    # Also supports atom keys and scenes without "entries" key.
    atom_scene = %{
      components: [
        %{
          component_id: 9002,
          owner_entity_id: 2,
          kind: AssetUri.kind_static_mesh(),
          enabled: true,
          props: [
            %{
              prop_key: AssetUri.prop_static_mesh_asset_uri(),
              value_hex: uri_hex
            }
          ]
        }
      ]
    }

    assert PlaceHashes.from_scene(atom_scene) == [@other_blake3]
  end

  test "AssetUri enforces exact 256-byte boundary" do
    # 7 ("alch://") + 179 (authority) + 6 ("/blob/") + 64 (hex) == 256 bytes
    auth_179 =
      String.duplicate("a", 63) <>
        "." <> String.duplicate("b", 63) <> "." <> String.duplicate("c", 47) <> ".org"

    uri_256 = "alch://#{auth_179}/blob/#{@coin_blake3}"
    assert byte_size(uri_256) == AssetUri.max_bytes()
    assert {:ok, ^uri_256} = AssetUri.normalize(uri_256)

    auth_180 =
      String.duplicate("a", 63) <>
        "." <> String.duplicate("b", 63) <> "." <> String.duplicate("c", 48) <> ".org"

    uri_257 = "alch://#{auth_180}/blob/#{@coin_blake3}"
    assert byte_size(uri_257) == AssetUri.max_bytes() + 1
    assert {:error, :too_long} = AssetUri.parse(uri_257)
  end

  test "save_overlay_to_canonical enforces StaticMesh URI validity and provenance (s-814)" do
    assert {:ok, room_id, _, _} = Rooms.create("s814-static-mesh-save", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])

    # (1) Unauthenticated unknown blake3 in StaticMesh component -> rejected fail-closed.
    foreign_uri_hex = Base.encode16("alch:///blob/#{@other_blake3}", case: :lower)

    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "components" => [
                 %{
                   "component_id" => 9101,
                   "owner_entity_id" => 10,
                   "kind" => AssetUri.kind_static_mesh(),
                   "enabled" => true,
                   "props" => [
                     %{
                       "prop_key" => AssetUri.prop_static_mesh_asset_uri(),
                       "value_hex" => foreign_uri_hex
                     }
                   ]
                 }
               ]
             })

    # (2) Malformed / private-authority URI in StaticMesh component -> rejected fail-closed.
    bad_uri_hex = Base.encode16("alch://localhost/blob/#{@coin_blake3}", case: :lower)

    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "components" => [
                 %{
                   "component_id" => 9102,
                   "owner_entity_id" => 10,
                   "kind" => AssetUri.kind_static_mesh(),
                   "enabled" => true,
                   "props" => [
                     %{
                       "prop_key" => AssetUri.prop_static_mesh_asset_uri(),
                       "value_hex" => bad_uri_hex
                     }
                   ]
                 }
               ]
             })

    # (3) Existing room blake3 (coin) in StaticMesh component -> accepted and canonicalized.
    upper_uri = "alch://Assets.Example.ORG/blob/#{String.upcase(@coin_blake3)}"
    upper_uri_hex = Base.encode16(upper_uri, case: :lower)
    expected_canonical = "alch://assets.example.org/blob/#{@coin_blake3}"
    expected_hex = Base.encode16(expected_canonical, case: :lower)

    assert {:ok, saved} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "components" => [
                 %{
                   "component_id" => 9103,
                   "owner_entity_id" => 10,
                   "kind" => AssetUri.kind_static_mesh(),
                   "enabled" => true,
                   "props" => [
                     %{
                       "prop_key" => AssetUri.prop_static_mesh_asset_uri(),
                       "value_hex" => upper_uri_hex
                     }
                   ]
                 }
               ]
             })

    assert [
             %{
               "component_id" => 9103,
               "props" => [%{"prop_key" => 1900, "value_hex" => ^expected_hex}]
             }
           ] = saved["components"]

    # (4) Corrupt non-hex value_hex in StaticMesh component -> rejected fail-closed.
    assert {:ok, canon1, overlay1} = Rooms.unpack_revision(saved["revision"])

    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon1, overlay1, %{
               "components" => [
                 %{
                   "component_id" => 9104,
                   "owner_entity_id" => 10,
                   "kind" => AssetUri.kind_static_mesh(),
                   "enabled" => true,
                   "props" => [
                     %{
                       "prop_key" => AssetUri.prop_static_mesh_asset_uri(),
                       "value_hex" => "zzzz"
                     }
                   ]
                 }
               ]
             })

    # (5) Ownership laundering bypass via Save `fields` patch setting an unapproved blake3 -> rejected.
    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon1, overlay1, %{
               "fields" => [
                 %{
                   "entity_id" => 10,
                   "blake3" => @other_blake3
                 }
               ],
               "components" => [
                 %{
                   "component_id" => 9105,
                   "owner_entity_id" => 10,
                   "kind" => AssetUri.kind_static_mesh(),
                   "enabled" => true,
                   "props" => [
                     %{
                       "prop_key" => AssetUri.prop_static_mesh_asset_uri(),
                       "value_hex" => foreign_uri_hex
                     }
                   ]
                 }
               ]
             })

    # (6) Same-Save authorized `spawns` entry authorizes referencing that blake3 in StaticMesh.
    assert {:ok, saved_with_spawn} =
             Rooms.save_overlay_to_canonical(room_id, canon1, overlay1, %{
               "spawns" => [
                 %{
                   "entity_id" => 999,
                   "blake3" => @other_blake3,
                   "x" => 0.0,
                   "y" => 1.0,
                   "z" => 0.0,
                   "r" => 1.0,
                   "g" => 1.0,
                   "b" => 1.0,
                   "a" => 1.0,
                   "sx" => 1.0,
                   "sy" => 1.0,
                   "sz" => 1.0
                 }
               ],
               "components" => [
                 %{
                   "component_id" => 9106,
                   "owner_entity_id" => 10,
                   "kind" => AssetUri.kind_static_mesh(),
                   "enabled" => true,
                   "props" => [
                     %{
                       "prop_key" => AssetUri.prop_static_mesh_asset_uri(),
                       "value_hex" => foreign_uri_hex
                     }
                   ]
                 }
               ]
             })

    assert Enum.any?(saved_with_spawn["components"], &(&1["component_id"] == 9106))
  end

  test "PlaceHashes.from_scene collects Texture2D (38/3800) blake3s alongside entries and StaticMesh (s-1102)" do
    mesh_uri_hex = Base.encode16("alch:///blob/#{@other_blake3}", case: :lower)
    tex_uri_hex = Base.encode16("alch:///blob/#{@tex_blake3}", case: :lower)

    scene = %{
      "entries" => [
        %{"entity_id" => 1, "blake3" => @coin_blake3}
      ],
      "components" => [
        %{
          "component_id" => 9201,
          "owner_entity_id" => 1,
          "kind" => AssetUri.kind_static_mesh(),
          "enabled" => true,
          "props" => [
            %{
              "prop_key" => AssetUri.prop_static_mesh_asset_uri(),
              "value_hex" => mesh_uri_hex
            }
          ]
        },
        %{
          "component_id" => 9202,
          "owner_entity_id" => 1,
          "kind" => AssetUri.kind_texture_2d(),
          "enabled" => true,
          "props" => [
            %{
              "prop_key" => AssetUri.prop_texture_2d_asset_uri(),
              "value_hex" => tex_uri_hex
            }
          ]
        }
      ]
    }

    assert PlaceHashes.from_scene(scene) == Enum.sort([@coin_blake3, @other_blake3, @tex_blake3])
  end

  test "save_overlay_to_canonical enforces Texture2D URI normalization, provenance, and asset_tickets (s-1102)" do
    %{signer: signer} = TestSpawnTicketHelpers.install_test_assets_jwks!()
    RoomParticipants.ensure_table!()
    assert {:ok, room_id, _, _} = Rooms.create("s1102-texture2d-save", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    RoomParticipants.note(room_id, @owner, System.system_time(:second) + 300)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])

    tex_component = fn cid, uri ->
      %{
        "component_id" => cid,
        "owner_entity_id" => 10,
        "kind" => AssetUri.kind_texture_2d(),
        "enabled" => true,
        "props" => [
          %{
            "prop_key" => AssetUri.prop_texture_2d_asset_uri(),
            "value_hex" => Base.encode16(uri, case: :lower)
          }
        ]
      }
    end

    # (1) Unticketed unknown Texture2D blake3 -> rejected fail-closed (:invalid_entry).
    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "components" => [tex_component.(9301, "alch:///blob/#{@tex_blake3}")]
             })

    # (2) Invalid / private-authority Texture2D URI -> rejected fail-closed.
    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "components" => [tex_component.(9302, "alch://localhost/blob/#{@coin_blake3}")]
             })

    # (3) Existing room blake3 (coin) in Texture2D -> accepted and canonicalized.
    upper_coin_uri = "alch://Assets.Example.ORG/blob/#{String.upcase(@coin_blake3)}"

    expected_coin_hex =
      Base.encode16("alch://assets.example.org/blob/#{@coin_blake3}", case: :lower)

    assert {:ok, saved1} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "components" => [tex_component.(9303, upper_coin_uri)]
             })

    assert [
             %{
               "component_id" => 9303,
               "props" => [%{"prop_key" => 3800, "value_hex" => ^expected_coin_hex}]
             }
           ] = saved1["components"]

    assert {:ok, canon1, overlay1} = Rooms.unpack_revision(saved1["revision"])

    # (4) Empty spawn_ticket in asset_tickets -> rejected (:spawn_ticket_required).
    assert {:error, :spawn_ticket_required} =
             Rooms.save_overlay_to_canonical(room_id, canon1, overlay1, %{
               "components" => [tex_component.(9304, "alch:///blob/#{@tex_blake3}")],
               "asset_tickets" => [%{"blake3" => @tex_blake3, "spawn_ticket" => ""}]
             })

    # (5) Forged / expired / wrong-room asset_ticket -> rejected (:spawn_ticket_invalid).
    expired_ticket =
      TestSpawnTicketHelpers.spawn_ticket(signer,
        sub: @owner,
        room_id: room_id,
        blake3s: [@tex_blake3],
        exp: System.system_time(:second) - 30
      )

    assert {:error, :spawn_ticket_invalid} =
             Rooms.save_overlay_to_canonical(room_id, canon1, overlay1, %{
               "components" => [tex_component.(9305, "alch:///blob/#{@tex_blake3}")],
               "asset_tickets" => [%{"blake3" => @tex_blake3, "spawn_ticket" => expired_ticket}]
             })

    assert {:error, :spawn_ticket_invalid} =
             Rooms.save_overlay_to_canonical(room_id, canon1, overlay1, %{
               "components" => [tex_component.(9306, "alch:///blob/#{@tex_blake3}")],
               "asset_tickets" => [
                 %{"blake3" => @tex_blake3, "spawn_ticket" => "not.a.valid.jwt"}
               ]
             })

    # (5b) Duplicate blake3 or oversized spawn_ticket in asset_tickets -> fail-closed 422 invalid_entry.
    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon1, overlay1, %{
               "components" => [tex_component.(9306, "alch:///blob/#{@tex_blake3}")],
               "asset_tickets" => [
                 %{"blake3" => @tex_blake3, "spawn_ticket" => "a.b.c"},
                 %{"blake3" => @tex_blake3, "spawn_ticket" => "d.e.f"}
               ]
             })

    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon1, overlay1, %{
               "components" => [tex_component.(9306, "alch:///blob/#{@tex_blake3}")],
               "asset_tickets" => [
                 %{"blake3" => @tex_blake3, "spawn_ticket" => String.duplicate("x", 8193)}
               ]
             })

    # (6) Valid standalone SpawnTicket in asset_tickets -> accepted and collected in PlaceHashes.
    valid_ticket =
      TestSpawnTicketHelpers.spawn_ticket(signer,
        sub: @owner,
        room_id: room_id,
        blake3s: [@tex_blake3]
      )

    assert {:ok, saved2} =
             Rooms.save_overlay_to_canonical(room_id, canon1, overlay1, %{
               "components" => [tex_component.(9307, "alch:///blob/#{@tex_blake3}")],
               "asset_tickets" => [%{"blake3" => @tex_blake3, "spawn_ticket" => valid_ticket}]
             })

    assert Enum.any?(saved2["components"], &(&1["component_id"] == 9307))
    assert @tex_blake3 in PlaceHashes.from_scene(saved2)
  end
end
