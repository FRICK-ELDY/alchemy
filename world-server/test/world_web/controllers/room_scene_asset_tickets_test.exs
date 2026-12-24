defmodule WorldWeb.RoomSceneAssetTicketsTest do
  use WorldWeb.ConnCase, async: false

  alias World.AssetUri
  alias World.PlaceHashes
  alias World.TestAuthHelpers
  alias World.TestSpawnTicketHelpers

  @tex_blake3 "4444444444444444444444444444444444444444444444444444444444444444"

  setup do
    %{signer: signer} = TestAuthHelpers.install_test_auth!()
    %{signer: spawn_signer} = TestSpawnTicketHelpers.install_test_assets_jwks!()
    %{signer: signer, spawn_signer: spawn_signer}
  end

  test "POST /scene/save forwards asset_tickets for standalone Texture2D blobs (s-1102)", %{
    conn: conn,
    signer: signer,
    spawn_signer: spawn_signer
  } do
    owner = "11021102-1102-4102-8102-110211021102"
    room = "scene-save-tex-tickets"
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

    existing_id = hd(scene0["entries"])["entity_id"]
    uri_hex = Base.encode16("alch:///blob/#{@tex_blake3}", case: :lower)

    tex_comp = %{
      "component_id" => 38_001,
      "owner_entity_id" => existing_id,
      "kind" => AssetUri.kind_texture_2d(),
      "enabled" => true,
      "props" => [
        %{
          "prop_key" => AssetUri.prop_texture_2d_asset_uri(),
          "value_hex" => uri_hex
        }
      ]
    }

    # 1) Unticketed standalone Texture2D blake3 -> 422 invalid_entry.
    assert %{"error" => "invalid_entry"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: scene0["revision"],
                 components: [tex_comp]
               }
             )
             |> json_response(422)

    # 2) Forged asset_ticket -> 403 spawn_ticket_invalid.
    assert %{"error" => "spawn_ticket_invalid"} =
             build_conn()
             |> TestAuthHelpers.post_host_json(
               host_token,
               priv,
               "/api/v1/rooms/#{room}/scene/save",
               %{
                 expected_revision: scene0["revision"],
                 components: [tex_comp],
                 asset_tickets: [%{blake3: @tex_blake3, spawn_ticket: "forged.jwt.value"}]
               }
             )
             |> json_response(403)

    # 3) Valid SpawnTicket in asset_tickets -> 200 and PlaceHashes collects Texture2D blake3.
    valid_ticket =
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
          components: [tex_comp],
          asset_tickets: [%{blake3: @tex_blake3, spawn_ticket: valid_ticket}]
        }
      )
      |> json_response(200)

    assert Enum.any?(saved["components"], &(&1["component_id"] == 38_001))
    assert @tex_blake3 in PlaceHashes.from_scene(saved)
  end
end
