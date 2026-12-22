defmodule WorldWeb.RoomCatalogThumbnailTest do
  @moduledoc """
  s-992: optional `thumbnail_uri` (`alch://` blob URI) catalog contract,
  validation/sanitization (fail-closed rejection of arbitrary external URLs),
  backward compatibility for rooms without thumbnails, and visibility /
  age-rating / deny-list isolation over the real HTTP stack.
  """
  use WorldWeb.ConnCase, async: false

  alias World.Rooms
  alias World.Rooms.CatalogPreview
  alias World.TestAuthHelpers

  @owner "a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1"
  @adult "b2b2b2b2-b2b2-b2b2-b2b2-b2b2b2b2b2b2"
  @minor "c3c3c3c3-c3c3-c3c3-c3c3-c3c3c3c3c3c3"

  @sample_hash "fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a"
  @relative_uri "alch:///blob/#{@sample_hash}"
  @host_uri "alch://assets.example.com/blob/#{@sample_hash}"

  setup do
    %{signer: signer} = TestAuthHelpers.install_test_auth!()
    %{signer: signer}
  end

  defp as(conn, signer, sub, age_tier),
    do: TestAuthHelpers.put_auth(conn, signer, sub, age_tier: age_tier)

  defp token_params(extra) do
    Map.put_new(
      extra,
      :session_pub,
      Base.url_encode64(:crypto.strong_rand_bytes(32), padding: false)
    )
  end

  defp activate!(signer, room_id, owner \\ @owner) do
    build_conn()
    |> as(signer, owner, "adult")
    |> post("/api/v1/rooms/#{room_id}/tokens", token_params(%{role: "host"}))
    |> json_response(200)

    assert {:ok, %{state: "active"}} = Rooms.activate_as_host(room_id, owner)
  end

  defp catalog(signer, sub, age_tier, query \\ "") do
    %{"rooms" => rooms} =
      build_conn()
      |> as(signer, sub, age_tier)
      |> get("/api/v1/rooms" <> query)
      |> json_response(200)

    rooms
  end

  test "create with valid alch:// thumbnail_uri returns normalized URI in catalog and show", %{
    signer: signer
  } do
    upper_uri = "alch://ASSETS.EXAMPLE.COM/blob/#{String.upcase(@sample_hash)}"

    created =
      build_conn()
      |> as(signer, @owner, "adult")
      |> post("/api/v1/rooms", %{
        room_id: "s992-thumb-ok",
        visibility: "public",
        display_name: "Lantern Courtyard",
        thumbnail_uri: upper_uri
      })
      |> json_response(201)

    assert created["thumbnail_uri"] == @host_uri

    activate!(signer, "s992-thumb-ok")

    public_rooms = catalog(signer, @adult, "adult")
    row = Enum.find(public_rooms, &(&1["room_id"] == "s992-thumb-ok"))
    assert row["thumbnail_uri"] == @host_uri

    shown =
      build_conn()
      |> as(signer, @adult, "adult")
      |> get("/api/v1/rooms/s992-thumb-ok")
      |> json_response(200)

    assert shown["thumbnail_uri"] == @host_uri
  end

  test "relative alch:///blob URI is accepted and omitted thumbnail_uri returns nil", %{
    signer: signer
  } do
    created_rel =
      build_conn()
      |> as(signer, @owner, "adult")
      |> post("/api/v1/rooms", %{
        room_id: "s992-rel",
        visibility: "public",
        thumbnail_uri: @relative_uri
      })
      |> json_response(201)

    assert created_rel["thumbnail_uri"] == @relative_uri

    created_nil =
      build_conn()
      |> as(signer, @owner, "adult")
      |> post("/api/v1/rooms", %{
        room_id: "s992-none",
        visibility: "public"
      })
      |> json_response(201)

    assert created_nil["thumbnail_uri"] == nil
  end

  test "rejects arbitrary external URLs and malformed thumbnail_uri with 422", %{signer: signer} do
    bad_uris = [
      "https://evil.example.org/thumb.png",
      "http://127.0.0.1:4002/api/v1/blobs/#{@sample_hash}",
      "data:image/png;base64,iVBORw0KGgo=",
      "file:///etc/passwd",
      "alch://user@assets.example.com/blob/#{@sample_hash}",
      "alch://assets.example.com:8443/blob/#{@sample_hash}",
      "alch:///blob/not-64-hex",
      "alch:///blob/#{@sample_hash}?token=leak",
      "alch://evil..example.com/blob/#{@sample_hash}",
      "alch://127.0.0.1/blob/#{@sample_hash}",
      "alch://localhost/blob/#{@sample_hash}",
      "alch://internal.local/blob/#{@sample_hash}",
      "alch://a.-b.com/blob/#{@sample_hash}",
      123
    ]

    for {bad, idx} <- Enum.with_index(bad_uris) do
      resp =
        build_conn()
        |> as(signer, @owner, "adult")
        |> post("/api/v1/rooms", %{
          room_id: "s992-bad-#{idx}",
          visibility: "public",
          thumbnail_uri: bad
        })
        |> json_response(422)

      assert resp["error"] == "invalid_thumbnail_uri",
             "expected invalid_thumbnail_uri for #{inspect(bad)}, got #{inspect(resp)}"
    end
  end

  test "private, minor-restricted, and denied rooms never expose thumbnail_uri", %{signer: signer} do
    # Private room
    build_conn()
    |> as(signer, @owner, "adult")
    |> post("/api/v1/rooms", %{
      room_id: "s992-private",
      visibility: "private",
      thumbnail_uri: @relative_uri
    })
    |> json_response(201)

    activate!(signer, "s992-private")

    # Adult-only room
    build_conn()
    |> as(signer, @owner, "adult")
    |> post("/api/v1/rooms", %{
      room_id: "s992-adult",
      visibility: "public",
      content_rating: "adult_social",
      thumbnail_uri: @relative_uri
    })
    |> json_response(201)

    activate!(signer, "s992-adult")

    # Other adult cannot see private room
    other_adult_rooms = catalog(signer, @adult, "adult")
    refute Enum.any?(other_adult_rooms, &(&1["room_id"] == "s992-private"))

    # Minor cannot see adult_social room
    minor_rooms = catalog(signer, @minor, "minor")
    refute Enum.any?(minor_rooms, &(&1["room_id"] == "s992-adult"))

    # Public room with denied_subs containing @adult
    build_conn()
    |> as(signer, @owner, "adult")
    |> post("/api/v1/rooms", %{
      room_id: "s992-denied",
      visibility: "public",
      thumbnail_uri: @relative_uri
    })
    |> json_response(201)

    activate!(signer, "s992-denied")
    assert {:ok, [@adult]} = Rooms.set_denied_subs("s992-denied", @owner, [@adult])

    # Denied user cannot see the room or its thumbnail_uri in catalog
    denied_catalog = catalog(signer, @adult, "adult")
    refute Enum.any?(denied_catalog, &(&1["room_id"] == "s992-denied"))

    # Private and minor-restricted rooms also return 403 on show (no thumbnail_uri leak)
    build_conn()
    |> as(signer, @adult, "adult")
    |> get("/api/v1/rooms/s992-private")
    |> json_response(403)

    build_conn()
    |> as(signer, @minor, "minor")
    |> get("/api/v1/rooms/s992-adult")
    |> json_response(403)
  end

  test "sanitize_thumbnail_uri_for_catalog drops corrupt DB values to nil" do
    assert CatalogPreview.sanitize_thumbnail_uri_for_catalog(@relative_uri) == @relative_uri
    assert CatalogPreview.sanitize_thumbnail_uri_for_catalog("https://evil.example/x.png") == nil
    assert CatalogPreview.sanitize_thumbnail_uri_for_catalog("   ") == nil
    assert CatalogPreview.sanitize_thumbnail_uri_for_catalog(nil) == nil
  end
end
