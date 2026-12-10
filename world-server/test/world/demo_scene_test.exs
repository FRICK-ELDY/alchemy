defmodule World.DemoSceneTest do
  use ExUnit.Case, async: true

  alias World.DemoScene

  test "build returns coin, user_roots, and grabbable boxes" do
    scene = DemoScene.build()
    assert scene["revision"] == 1
    assert scene["locomotion"]["mode"] == "noclip"
    assert length(scene["entries"]) == 1 + 4 + 9 + 1

    coin = Enum.find(scene["entries"], &(&1["entity_id"] == 1))
    assert is_binary(coin["blake3"])
    assert byte_size(coin["blake3"]) == 64

    boxes = Enum.filter(scene["entries"], &(&1["half_extent"] > 0))
    assert length(boxes) == 10
    grabbable_boxes = Enum.filter(boxes, &(&1["flags"] == 1))
    static_boxes = Enum.filter(boxes, &(&1["flags"] == 0))
    assert length(grabbable_boxes) == 9
    assert length(static_boxes) == 1
    assert hd(static_boxes)["entity_id"] == 19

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
