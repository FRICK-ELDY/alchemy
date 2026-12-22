defmodule WorldWeb.RoomCatalogPreviewTest do
  @moduledoc """
  s-991: optional `display_name` and `description` catalog preview fields,
  backward compatibility, validation/sanitization, and visibility / age-rating /
  deny-list isolation over the real HTTP stack.
  """
  use WorldWeb.ConnCase, async: false

  alias World.Rooms
  alias World.Rooms.CatalogPreview
  alias World.TestAuthHelpers

  @owner "a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1"
  @adult "b2b2b2b2-b2b2-b2b2-b2b2-b2b2b2b2b2b2"
  @minor "c3c3c3c3-c3c3-c3c3-c3c3-c3c3c3c3c3c3"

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

  test "create with display_name & description returns them in catalog and show", %{
    signer: signer
  } do
    created =
      build_conn()
      |> as(signer, @owner, "adult")
      |> post("/api/v1/rooms", %{
        room_id: "s991-plaza",
        visibility: "public",
        display_name: "Starlight Plaza",
        description: "Evening hangout with procedural lanterns"
      })
      |> json_response(201)

    assert created["display_name"] == "Starlight Plaza"
    assert created["description"] == "Evening hangout with procedural lanterns"

    activate!(signer, "s991-plaza")

    # Public catalog for another viewer includes preview fields.
    public_rooms = catalog(signer, @adult, "adult")
    row = Enum.find(public_rooms, &(&1["room_id"] == "s991-plaza"))
    assert row["display_name"] == "Starlight Plaza"
    assert row["description"] == "Evening hangout with procedural lanterns"

    # Mine catalog also includes preview fields.
    mine_rooms = catalog(signer, @owner, "adult", "?mine=1")
    mine_row = Enum.find(mine_rooms, &(&1["room_id"] == "s991-plaza"))
    assert mine_row["display_name"] == "Starlight Plaza"
    assert mine_row["description"] == "Evening hangout with procedural lanterns"

    # Single-room summary (`GET /api/v1/rooms/:id`) matches.
    shown =
      build_conn()
      |> as(signer, @adult, "adult")
      |> get("/api/v1/rooms/s991-plaza")
      |> json_response(200)

    assert shown["display_name"] == "Starlight Plaza"
    assert shown["description"] == "Evening hangout with procedural lanterns"
  end

  test "older client omitting display_name/description or sending null/blank maps to nil", %{
    signer: signer
  } do
    omitted =
      build_conn()
      |> as(signer, @owner, "adult")
      |> post("/api/v1/rooms", %{room_id: "s991-legacy", visibility: "public"})
      |> json_response(201)

    assert omitted["display_name"] == nil
    assert omitted["description"] == nil

    blank =
      build_conn()
      |> as(signer, @owner, "adult")
      |> post("/api/v1/rooms", %{
        room_id: "s991-blank",
        visibility: "public",
        display_name: "  \r\n\t ",
        description: nil
      })
      |> json_response(201)

    assert blank["display_name"] == nil
    assert blank["description"] == nil

    activate!(signer, "s991-legacy")
    activate!(signer, "s991-blank")

    rooms = catalog(signer, @adult, "adult")

    for id <- ["s991-legacy", "s991-blank"] do
      row = Enum.find(rooms, &(&1["room_id"] == id))
      assert row != nil
      assert row["display_name"] == nil
      assert row["description"] == nil
    end
  end

  test "control characters and BiDi overrides are stripped/normalized on create and catalog read",
       %{signer: signer} do
    created =
      build_conn()
      |> as(signer, @owner, "adult")
      |> post("/api/v1/rooms", %{
        room_id: "s991-ctrl",
        visibility: "public",
        display_name: "  Dawn\r\nGarden\u0000\u202E  ",
        description: "Line 1\t\nLine 2\u001B[31m"
      })
      |> json_response(201)

    assert created["display_name"] == "Dawn Garden"
    assert created["description"] == "Line 1 Line 2[31m"

    activate!(signer, "s991-ctrl")

    # Defense-in-depth: even if raw control chars / overly long text were written directly to DB,
    # catalog output still strips controls and caps length.
    long_raw = String.duplicate("あ", 200) <> "\r\n\u0000\u202E"

    {:ok, _} =
      World.Repo.query(
        "UPDATE rooms SET display_name = ?, description = ? WHERE room_id = ?",
        [long_raw, long_raw, "s991-ctrl"]
      )

    row =
      catalog(signer, @adult, "adult")
      |> Enum.find(&(&1["room_id"] == "s991-ctrl"))

    assert String.length(row["display_name"]) == CatalogPreview.max_display_name_chars()
    assert String.length(row["description"]) == CatalogPreview.max_description_chars()
    refute String.contains?(row["display_name"], ["\r", "\n", "\0", "\u202E"])
    refute String.contains?(row["description"], ["\r", "\n", "\0", "\u202E"])
  end

  test "create rejects over-length or non-string display_name and description with 422", %{
    signer: signer
  } do
    over_name = String.duplicate("a", CatalogPreview.max_display_name_chars() + 1)
    over_desc = String.duplicate("b", CatalogPreview.max_description_chars() + 1)

    assert %{"error" => "invalid_display_name"} =
             build_conn()
             |> as(signer, @owner, "adult")
             |> post("/api/v1/rooms", %{room_id: "s991-bad-1", display_name: over_name})
             |> json_response(422)

    assert %{"error" => "invalid_display_name"} =
             build_conn()
             |> as(signer, @owner, "adult")
             |> post("/api/v1/rooms", %{room_id: "s991-bad-2", display_name: 123})
             |> json_response(422)

    assert %{"error" => "invalid_description"} =
             build_conn()
             |> as(signer, @owner, "adult")
             |> post("/api/v1/rooms", %{room_id: "s991-bad-3", description: over_desc})
             |> json_response(422)

    assert %{"error" => "invalid_description"} =
             build_conn()
             |> as(signer, @owner, "adult")
             |> post("/api/v1/rooms", %{room_id: "s991-bad-4", description: ["x"]})
             |> json_response(422)
  end

  test "private, adult-rated, and kick-denied rooms never leak preview fields to unauthorized viewers",
       %{signer: signer} do
    # 1. Private room with preview text
    build_conn()
    |> as(signer, @owner, "adult")
    |> post("/api/v1/rooms", %{
      room_id: "s991-secret",
      visibility: "private",
      display_name: "Top Secret Bunker",
      description: "Private notes must never leak"
    })
    |> json_response(201)

    activate!(signer, "s991-secret")

    # 2. Adult-rated public room with preview text
    build_conn()
    |> as(signer, @owner, "adult")
    |> post("/api/v1/rooms", %{
      room_id: "s991-adult",
      visibility: "public",
      content_rating: "adult_social",
      display_name: "Late Night Lounge",
      description: "Adult social preview hidden from minors"
    })
    |> json_response(201)

    activate!(signer, "s991-adult")

    # 3. Public all_ages room where @adult is kicked
    build_conn()
    |> as(signer, @owner, "adult")
    |> post("/api/v1/rooms", %{
      room_id: "s991-kicked",
      visibility: "public",
      display_name: "Denied Preview Room",
      description: "Should not appear for kicked user"
    })
    |> json_response(201)

    activate!(signer, "s991-kicked")
    assert {:ok, _, _} = Rooms.kick_sub("s991-kicked", @owner, @adult)

    # Other adult viewer: sees adult_social room, never sees private or kicked room.
    adult_rooms = catalog(signer, @adult, "adult")
    assert Enum.any?(adult_rooms, &(&1["room_id"] == "s991-adult"))
    refute Enum.any?(adult_rooms, &(&1["room_id"] == "s991-secret"))
    refute Enum.any?(adult_rooms, &(&1["room_id"] == "s991-kicked"))

    adult_json = Jason.encode!(adult_rooms)
    refute String.contains?(adult_json, "Top Secret Bunker")
    refute String.contains?(adult_json, "Private notes must never leak")
    refute String.contains?(adult_json, "Denied Preview Room")

    # Minor viewer: sees kicked room (not denied for minor), never sees private or adult_social.
    minor_rooms = catalog(signer, @minor, "minor")
    assert Enum.any?(minor_rooms, &(&1["room_id"] == "s991-kicked"))
    refute Enum.any?(minor_rooms, &(&1["room_id"] == "s991-secret"))
    refute Enum.any?(minor_rooms, &(&1["room_id"] == "s991-adult"))

    minor_json = Jason.encode!(minor_rooms)
    refute String.contains?(minor_json, "Top Secret Bunker")
    refute String.contains?(minor_json, "Late Night Lounge")
    refute String.contains?(minor_json, "Adult social preview hidden from minors")

    # Direct GET /api/v1/rooms/:id still returns 403 without leaking preview fields.
    secret_resp =
      build_conn()
      |> as(signer, @adult, "adult")
      |> get("/api/v1/rooms/s991-secret")
      |> json_response(403)

    refute Map.has_key?(secret_resp, "display_name")
    refute Map.has_key?(secret_resp, "description")

    adult_for_minor =
      build_conn()
      |> as(signer, @minor, "minor")
      |> get("/api/v1/rooms/s991-adult")
      |> json_response(403)

    refute Map.has_key?(adult_for_minor, "display_name")
    refute Map.has_key?(adult_for_minor, "description")
  end
end
