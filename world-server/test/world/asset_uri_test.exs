defmodule World.AssetUriTest do
  use World.DataCase, async: false

  alias World.AssetUri
  alias World.PlaceHashes
  alias World.Rooms
  alias World.TestProtocolTestdata

  @owner "00000000-0000-4000-8000-000000000814"
  @coin_blake3 "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a"
  @other_blake3 "1111111111111111111111111111111111111111111111111111111111111111"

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
end
