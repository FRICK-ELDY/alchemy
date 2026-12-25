defmodule World.AvatarComponentSaveTest do
  use World.DataCase, async: false

  alias World.AssetUri
  alias World.PlaceHashes
  alias World.Rooms
  alias World.Rooms.Scene.SavePatches
  alias World.TestSpawnTicketHelpers

  @owner "00000000-0000-4000-8000-000000001148"
  @avatar_blake3 "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
  @foreign_blake3 "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"

  test "PlaceHashes.from_scene collects AvatarRoot and AvatarWearer alch:// blake3 digests" do
    avatar_uri_hex = Base.encode16("alch:///blob/#{@avatar_blake3}", case: :lower)

    scene = %{
      "entries" => [%{"entity_id" => 10, "blake3" => ""}],
      "components" => [
        %{
          "component_id" => 4601,
          "owner_entity_id" => 10,
          "kind" => AssetUri.kind_avatar_root(),
          "enabled" => true,
          "props" => [
            %{
              "prop_key" => AssetUri.prop_avatar_asset_uri(),
              "value_hex" => avatar_uri_hex
            }
          ]
        }
      ]
    }

    assert AssetUri.asset_uri_prop?(AssetUri.kind_avatar_root(), AssetUri.prop_avatar_asset_uri())

    assert AssetUri.asset_uri_prop?(
             AssetUri.kind_avatar_wearer(),
             AssetUri.prop_avatar_wearer_asset_uri()
           )

    assert PlaceHashes.from_scene(scene) == [@avatar_blake3]
  end

  test "SavePatches rejects volatile AvatarWearer (kind = 47) fail-closed" do
    avatar_uri_hex = Base.encode16("alch:///blob/#{@avatar_blake3}", case: :lower)

    patches = %{
      "components" => [
        %{
          "component_id" => 4701,
          "owner_entity_id" => 10,
          "kind" => AssetUri.kind_avatar_wearer(),
          "enabled" => true,
          "props" => [
            %{
              "prop_key" => AssetUri.prop_avatar_wearer_asset_uri(),
              "value_hex" => avatar_uri_hex
            }
          ]
        }
      ]
    }

    assert {:error, :invalid_entry} = SavePatches.normalize_save_patches(patches)
  end

  test "Room Save quarantines unauthenticated AvatarRoot URI and accepts ticket-verified AvatarRoot" do
    %{signer: spawn_signer} = TestSpawnTicketHelpers.install_test_assets_jwks!()
    assert {:ok, room_id, _, _} = Rooms.create("s1148-avatar-save", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)

    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])
    target_eid = hd(composed0["entries"])["entity_id"]

    # 1. Foreign unauthenticated AvatarRoot blake3 without ticket is rejected fail-closed.
    foreign_hex = Base.encode16("alch:///blob/#{@foreign_blake3}", case: :lower)

    bad_components = [
      %{
        "component_id" => 4610,
        "owner_entity_id" => target_eid,
        "kind" => AssetUri.kind_avatar_root(),
        "enabled" => true,
        "props" => [
          %{
            "prop_key" => AssetUri.prop_avatar_asset_uri(),
            "value_hex" => foreign_hex
          }
        ]
      }
    ]

    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(
               room_id,
               canon0,
               overlay0,
               %{"components" => bad_components},
               %{actor_sub: @owner}
             )

    # 2. Malformed AvatarRoot URI is rejected fail-closed.
    malformed_hex = Base.encode16("https://evil.example/avatar.vrm", case: :lower)

    malformed_components = [
      %{
        "component_id" => 4611,
        "owner_entity_id" => target_eid,
        "kind" => AssetUri.kind_avatar_root(),
        "enabled" => true,
        "props" => [
          %{
            "prop_key" => AssetUri.prop_avatar_asset_uri(),
            "value_hex" => malformed_hex
          }
        ]
      }
    ]

    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(
               room_id,
               canon0,
               overlay0,
               %{"components" => malformed_components},
               %{actor_sub: @owner}
             )

    # 3. Ticket-verified AvatarRoot URI is accepted, canonicalized, and included in PlaceHashes.
    upper_uri_hex =
      Base.encode16("alch:///blob/#{String.upcase(@avatar_blake3)}", case: :lower)

    ticket =
      TestSpawnTicketHelpers.spawn_ticket(spawn_signer,
        sub: @owner,
        room_id: room_id,
        blake3s: [@avatar_blake3]
      )

    ok_components = [
      %{
        "component_id" => 4612,
        "owner_entity_id" => target_eid,
        "kind" => AssetUri.kind_avatar_root(),
        "enabled" => true,
        "props" => [
          %{
            "prop_key" => AssetUri.prop_avatar_asset_uri(),
            "value_hex" => upper_uri_hex
          }
        ]
      }
    ]

    assert {:ok, saved} =
             Rooms.save_overlay_to_canonical(
               room_id,
               canon0,
               overlay0,
               %{
                 "components" => ok_components,
                 "asset_tickets" => [
                   %{"blake3" => @avatar_blake3, "spawn_ticket" => ticket}
                 ]
               },
               %{actor_sub: @owner}
             )

    assert @avatar_blake3 in PlaceHashes.from_scene(saved)
  end
end
