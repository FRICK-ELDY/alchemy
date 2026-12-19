defmodule World.DemoSceneTest do
  use ExUnit.Case, async: true

  alias World.DemoScene

  test "build returns coin, user_roots, and procedural boxes with 3x3 AVBD rigid bodies" do
    scene = DemoScene.build()
    assert scene["revision"] == 1
    assert scene["locomotion"]["mode"] == "noclip"
    assert length(scene["entries"]) == 1 + 4 + 9 + 1 + 1

    coin = Enum.find(scene["entries"], &(&1["entity_id"] == 1))
    assert is_binary(coin["blake3"])
    assert byte_size(coin["blake3"]) == 64

    boxes = Enum.filter(scene["entries"], &(&1["entity_id"] in 10..19))
    assert length(boxes) == 10
    assert Enum.all?(boxes, fn e -> e["half_extent"] == 0.0 and e["flags"] == 0 end)

    light = Enum.find(scene["entries"], &(&1["entity_id"] == 20))
    assert light["blake3"] == ""
    assert light["half_extent"] == 0.0
    assert light["flags"] == 0
    assert_in_delta light["qx"], 0.1787271986904965, 1.0e-9
    assert_in_delta light["qy"], 0.0, 1.0e-9
    assert_in_delta light["qz"], -0.22979211260206692, 1.0e-9
    assert_in_delta light["qw"], 0.9566881275703838, 1.0e-9

    components = scene["components"]
    assert is_list(components)

    # 9 boxes * 7 components + 1 static box * 5 components + 1 directional light * 1 component = 69 components.
    assert length(components) == 9 * 7 + 5 + 1

    by_owner = Enum.group_by(components, & &1["owner_entity_id"])

    [light_comp] = by_owner[20]
    assert light_comp["component_id"] == 2001
    assert light_comp["kind"] == 2
    assert light_comp["enabled"] == true
    light_props = Map.new(light_comp["props"], &{&1["prop_key"], &1["value_hex"]})
    assert light_props[20] == Base.encode16(<<1::little-unsigned-32>>, case: :lower)

    assert light_props[21] ==
             Base.encode16(
               <<1.0::little-float-32, 0.98::little-float-32, 0.94::little-float-32,
                 1.15::little-float-32>>,
               case: :lower
             )

    for eid <- 10..19 do
      kinds = by_owner[eid] |> Enum.map(& &1["kind"]) |> Enum.sort()

      if eid <= 18 do
        assert kinds == [1, 4, 5, 6, 7, 8, 17]
      else
        assert kinds == [1, 4, 6, 7, 8]
      end

      mesh_cid = Enum.find(by_owner[eid], &(&1["kind"] == 6))["component_id"]
      mat_cid = Enum.find(by_owner[eid], &(&1["kind"] == 1))["component_id"]
      renderer = Enum.find(by_owner[eid], &(&1["kind"] == 7))
      prop_map = Map.new(renderer["props"], fn p -> {p["prop_key"], p["value_hex"]} end)
      assert prop_map[63] == Base.encode16(<<mesh_cid::little-unsigned-64>>, case: :lower)
      assert prop_map[64] == Base.encode16(<<mat_cid::little-unsigned-64>>, case: :lower)

      size_hex =
        Base.encode16(
          <<0.25::little-float-32, 0.25::little-float-32, 0.25::little-float-32>>,
          case: :lower
        )

      box_mesh = Enum.find(by_owner[eid], &(&1["kind"] == 6))
      box_collider = Enum.find(by_owner[eid], &(&1["kind"] == 8))
      assert Map.new(box_mesh["props"], &{&1["prop_key"], &1["value_hex"]})[61] == size_hex
      assert Map.new(box_collider["props"], &{&1["prop_key"], &1["value_hex"]})[65] == size_hex

      if eid <= 18 do
        rb = Enum.find(by_owner[eid], &(&1["kind"] == 17))
        rb_props = Map.new(rb["props"], &{&1["prop_key"], &1["value_hex"]})
        assert rb_props[1700] == Base.encode16(<<0::little-unsigned-32>>, case: :lower)
        assert rb_props[1701] == Base.encode16(<<1.0::little-float-32>>, case: :lower)
      end
    end

    assert Enum.all?(scene["entries"], fn e ->
             Map.has_key?(e, "qx") and Map.has_key?(e, "sx")
           end)

    center = Enum.find(boxes, &(&1["entity_id"] == 14))
    assert_in_delta center["qy"], 0.3826834323650898, 1.0e-9
    assert_in_delta center["qw"], 0.9238795325112867, 1.0e-9
    assert_in_delta center["sx"], 1.5, 1.0e-9
    assert_in_delta center["sy"], 1.0, 1.0e-9

    # x004d / x009b: contiguous high-band user_root entries define Presence capacity.
    first = World.Protocol.user_root_entity_first()

    roots =
      Enum.filter(scene["entries"], fn e -> World.Protocol.user_root_band?(e["entity_id"]) end)

    assert length(roots) == 4
    assert Enum.map(roots, & &1["entity_id"]) == [first, first + 1, first + 2, first + 3]
    # Spawn/color stay paired via `@user_roots` (no separate lists that can drift).
    assert Enum.all?(roots, fn e -> e["a"] == 1.0 and e["r"] > 0.0 end)
  end
end
