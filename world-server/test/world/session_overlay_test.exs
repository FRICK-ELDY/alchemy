defmodule World.SessionOverlayTest do
  @moduledoc "x009e / x0109 / x011b: session_overlay compose / dormant clear / eligible takeover / canonical overlay reset / empty-ceiling recovery"
  use World.DataCase, async: false

  alias World.Rooms

  @owner "11111111-1111-1111-1111-111111111111"
  @guest "22222222-2222-2222-2222-222222222222"
  @blake3 String.duplicate("aa", 32)

  test "overlay append is visible in composed_scene and cleared on dormant with rev bump" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-1", @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    packed0 = composed0["revision"]
    assert {:ok, canon0, 0} = Rooms.unpack_revision(packed0)

    # create is dormant → first activate clears+bumps overlay 0→1.
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, after_activate} = Rooms.composed_scene(room_id)

    assert {:ok, ^canon0, overlay_after_activate} =
             Rooms.unpack_revision(after_activate["revision"])

    assert {:ok, composed1} =
             Rooms.append_overlay_entry(
               room_id,
               %{"blake3" => @blake3},
               canon0,
               overlay_after_activate
             )

    assert Enum.any?(composed1["entries"], fn e -> e["blake3"] == @blake3 end)
    assert {:ok, ^canon0, overlay1} = Rooms.unpack_revision(composed1["revision"])
    assert overlay1 == overlay_after_activate + 1

    assert {:ok, _} = Rooms.handover(room_id, @owner, nil)
    assert {:ok, after_dormant} = Rooms.composed_scene(room_id)
    refute Enum.any?(after_dormant["entries"], fn e -> e["blake3"] == @blake3 end)
    # Clear bumps overlay revision so packed GenRev never regresses.
    assert {:ok, ^canon0, overlay_dormant} = Rooms.unpack_revision(after_dormant["revision"])
    assert overlay_dormant == overlay1 + 1
    assert after_dormant["revision"] > composed1["revision"]
  end

  test "takeover requires eligible_host_subs (owner always ok)" do
    assert {:ok, room_id, _, _} = Rooms.create("to-elig", @owner)

    assert {:error, :forbidden_host} = Rooms.takeover(room_id, @guest)

    assert {:ok, _} = Rooms.set_eligible_host_subs(room_id, @owner, [@guest])
    assert {:ok, updated} = Rooms.takeover(room_id, @guest)
    assert updated.active_host_sub == @guest
    # #308: takeover claims dormant + claim TTL (not Public-live).
    assert updated.state == "dormant"
    assert match?(%DateTime{}, updated.host_lease_expires_at)
  end

  test "lease-expired takeover clears prior host overlay without sweeper" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-lease-to", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])

    assert {:ok, composed1} =
             Rooms.append_overlay_entry(room_id, %{"blake3" => @blake3}, canon0, overlay0)

    assert Enum.any?(composed1["entries"], fn e -> e["blake3"] == @blake3 end)
    assert {:ok, ^canon0, overlay1} = Rooms.unpack_revision(composed1["revision"])

    past = DateTime.utc_now() |> DateTime.add(-60, :second) |> DateTime.truncate(:second)

    assert {:ok, _} =
             World.Repo.query(
               "UPDATE rooms SET host_lease_expires_at = ? WHERE room_id = ?",
               [past, room_id]
             )

    assert {:ok, _} = Rooms.set_eligible_host_subs(room_id, @owner, [@guest])
    assert {:ok, _} = Rooms.takeover(room_id, @guest)

    assert {:ok, composed_after} = Rooms.composed_scene(room_id)
    refute Enum.any?(composed_after["entries"], fn e -> e["blake3"] == @blake3 end)
    assert {:ok, ^canon0, overlay_after} = Rooms.unpack_revision(composed_after["revision"])
    assert overlay_after == overlay1 + 1
  end

  test "lease-expired activate_as_host clears overlay; self-renew keeps it" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-lease-act", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])

    assert {:ok, composed1} =
             Rooms.append_overlay_entry(room_id, %{"blake3" => @blake3}, canon0, overlay0)

    assert {:ok, ^canon0, overlay1} = Rooms.unpack_revision(composed1["revision"])

    # Self renew while lease valid keeps overlay.
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, still} = Rooms.composed_scene(room_id)
    assert Enum.any?(still["entries"], fn e -> e["blake3"] == @blake3 end)
    assert {:ok, ^canon0, ^overlay1} = Rooms.unpack_revision(still["revision"])

    past = DateTime.utc_now() |> DateTime.add(-60, :second) |> DateTime.truncate(:second)

    assert {:ok, _} =
             World.Repo.query(
               "UPDATE rooms SET host_lease_expires_at = ? WHERE room_id = ?",
               [past, room_id]
             )

    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed_after} = Rooms.composed_scene(room_id)
    refute Enum.any?(composed_after["entries"], fn e -> e["blake3"] == @blake3 end)
    assert {:ok, ^canon0, overlay_after} = Rooms.unpack_revision(composed_after["revision"])
    assert overlay_after == overlay1 + 1
  end

  test "nominate keeps overlay; accept clears it (host identity change, #445)" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-nominate", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])

    assert {:ok, composed1} =
             Rooms.append_overlay_entry(room_id, %{"blake3" => @blake3}, canon0, overlay0)

    assert {:ok, ^canon0, overlay1} = Rooms.unpack_revision(composed1["revision"])

    assert {:ok, _} = Rooms.set_eligible_host_subs(room_id, @owner, [@guest])
    assert {:ok, nominated} = Rooms.handover(room_id, @owner, @guest)
    assert nominated.state == "active"
    assert nominated.active_host_sub == @owner
    assert nominated.handover_candidate_sub == @guest
    assert {:ok, composed_pending} = Rooms.composed_scene(room_id)
    assert Enum.any?(composed_pending["entries"], fn e -> e["blake3"] == @blake3 end)
    assert {:ok, ^canon0, ^overlay1} = Rooms.unpack_revision(composed_pending["revision"])

    assert {:ok, accepted} = Rooms.accept_handover(room_id, @guest)
    assert accepted.state == "dormant"
    assert accepted.active_host_sub == @guest
    assert {:ok, composed_after} = Rooms.composed_scene(room_id)
    refute Enum.any?(composed_after["entries"], fn e -> e["blake3"] == @blake3 end)
    assert {:ok, ^canon0, overlay_after} = Rooms.unpack_revision(composed_after["revision"])
    assert overlay_after == overlay1 + 1
  end

  test "pack_revision rejects components at or above stride" do
    assert {:error, :invalid_revision} = Rooms.pack_revision(1_000_000, 0)
    assert {:error, :invalid_revision} = Rooms.pack_revision(0, 1_000_000)
    assert {:ok, _} = Rooms.pack_revision(999_999, 999_999)
  end

  test "compose fail-closed on overflow ledger; clear fail-closed at stride ceiling" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-stride", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)

    overflow = %{"revision" => 1_000_000, "entries" => []}

    assert {:ok, _} =
             World.Repo.query("UPDATE rooms SET session_overlay = ? WHERE room_id = ?", [
               Jason.encode!(overflow),
               room_id
             ])

    assert {:error, :invalid_revision} = Rooms.composed_scene(room_id)

    ceiling = %{"revision" => 999_999, "entries" => []}

    assert {:ok, _} =
             World.Repo.query("UPDATE rooms SET session_overlay = ? WHERE room_id = ?", [
               Jason.encode!(ceiling),
               room_id
             ])

    assert {:ok, _} = Rooms.composed_scene(room_id)
    assert {:error, :invalid_revision} = Rooms.handover(room_id, @owner, nil)
  end

  test "compose fails closed on non-integer scene revision" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-corrupt-rev", @owner)
    assert {:ok, room} = Rooms.get(room_id)
    corrupt = Map.put(room.scene, "revision", "not-an-int")
    assert {:ok, _} = Rooms.Room.set_scene(room, %{scene: corrupt})
    assert {:error, :invalid_revision} = Rooms.composed_scene(room_id)
  end

  test "compose and overlay mutate fail-closed on non-integer overlay revision" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-bad-rev", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)

    bad = %{"revision" => "x", "entries" => []}

    assert {:ok, _} =
             World.Repo.query("UPDATE rooms SET session_overlay = ? WHERE room_id = ?", [
               Jason.encode!(bad),
               room_id
             ])

    assert {:error, :invalid_revision} = Rooms.composed_scene(room_id)

    assert {:error, :invalid_revision} =
             Rooms.append_overlay_entry(room_id, %{"blake3" => @blake3}, 1, 0)
  end

  test "compose_room_scene fail-closed on non-JSON overlay blob" do
    # In-memory Room: Ash Map load cannot surface raw blobs; exercise require_overlay decode.
    assert {:ok, room_id, _, _} = Rooms.create("ov-blob", @owner)
    assert {:ok, room} = Rooms.get(room_id)

    blob_room = %{room | session_overlay: "not-json"}
    assert {:error, :invalid_revision} = Rooms.compose_room_scene(blob_room)

    array_room = %{room | session_overlay: "[1,2]"}
    assert {:error, :invalid_revision} = Rooms.compose_room_scene(array_room)
  end

  test "stride clear miss with corrupt overlay is conflict not invalid_revision" do
    # SQL CAST of non-integer → 0 (has headroom); state race must stay :conflict.
    assert {:ok, room_id, _, _} = Rooms.create("ov-miss-class", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)

    bad = %{"revision" => "x", "entries" => []}

    assert {:ok, _} =
             World.Repo.query("UPDATE rooms SET session_overlay = ? WHERE room_id = ?", [
               Jason.encode!(bad),
               room_id
             ])

    # Active lease still valid → takeover WHERE fails for state, not stride.
    assert {:error, :conflict} = Rooms.takeover(room_id, @owner)
  end

  test "expire_due_host_leases counts stride-blocked due rooms as err" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-sweep-block", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)

    ceiling = %{"revision" => 999_999, "entries" => []}
    past = DateTime.utc_now() |> DateTime.add(-60, :second) |> DateTime.truncate(:second)

    assert {:ok, _} =
             World.Repo.query(
               "UPDATE rooms SET session_overlay = ?, host_lease_expires_at = ? WHERE room_id = ?",
               [Jason.encode!(ceiling), past, room_id]
             )

    assert {0, 1} = Rooms.expire_due_host_leases()
    assert {:ok, %{state: "active"}} = Rooms.get(room_id)
  end

  test "save_overlay_to_canonical merges entries and clears overlay (x00b7)" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-save-1", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])
    canon_count0 = length(composed0["entries"])

    assert {:ok, composed1} =
             Rooms.append_overlay_entry(room_id, %{"blake3" => @blake3}, canon0, overlay0)

    assert Enum.any?(composed1["entries"], fn e -> e["blake3"] == @blake3 end)
    assert {:ok, ^canon0, overlay1} = Rooms.unpack_revision(composed1["revision"])

    overlay_entity =
      Enum.find(composed1["entries"], fn e -> e["blake3"] == @blake3 end)["entity_id"]

    assert {:ok, after_save} = Rooms.save_overlay_to_canonical(room_id, canon0, overlay1)
    assert Enum.any?(after_save["entries"], fn e -> e["blake3"] == @blake3 end)
    assert length(after_save["entries"]) == canon_count0 + 1
    assert {:ok, canon1, overlay_after} = Rooms.unpack_revision(after_save["revision"])
    assert canon1 == canon0 + 1
    # x0109: canonical advance resets overlay revision to 0 (packed still rises).
    assert overlay_after == 0
    assert after_save["revision"] > composed1["revision"]

    # Overlay clear + dormant would not drop the saved mesh.
    assert {:ok, _} = Rooms.handover(room_id, @owner, nil)
    assert {:ok, after_dormant} = Rooms.composed_scene(room_id)

    assert Enum.any?(after_dormant["entries"], fn e ->
             e["blake3"] == @blake3 and e["entity_id"] == overlay_entity
           end)
  end

  test "save_overlay_to_canonical empty overlay is idempotent (x00b7)" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-save-empty", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])

    assert {:ok, again} = Rooms.save_overlay_to_canonical(room_id, canon0, overlay0)
    assert again["revision"] == composed0["revision"]
    assert {:ok, ^canon0, ^overlay0} = Rooms.unpack_revision(again["revision"])
  end

  test "save_overlay_to_canonical CAS conflict on stale revision (x00b7)" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-save-cas", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])

    assert {:ok, _} =
             Rooms.append_overlay_entry(room_id, %{"blake3" => @blake3}, canon0, overlay0)

    assert {:error, :scene_revision_conflict} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0)
  end

  test "save_overlay_to_canonical applies parent and field patches (x00b8)" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-save-patches", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])

    [a, b | _] = composed0["entries"]
    a_id = a["entity_id"]
    b_id = b["entity_id"]

    assert {:ok, after_save} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "parents" => [%{"entity_id" => a_id, "parent_entity_id" => b_id}],
               "fields" => [
                 %{
                   "entity_id" => a_id,
                   "r" => 1.0,
                   "g" => 0.0,
                   "b" => 0.0,
                   "a" => 1.0,
                   "flags" => 1
                 }
               ]
             })

    entry = Enum.find(after_save["entries"], &(&1["entity_id"] == a_id))
    assert entry["parent_entity_id"] == b_id
    assert entry["r"] == 1.0
    assert entry["g"] == 0.0
    assert entry["flags"] == 1
    assert after_save["revision"] != composed0["revision"]

    assert {:ok, _} = Rooms.handover(room_id, @owner, nil)
    assert {:ok, after_dormant} = Rooms.composed_scene(room_id)
    kept = Enum.find(after_dormant["entries"], &(&1["entity_id"] == a_id))
    assert kept["parent_entity_id"] == b_id
    assert kept["r"] == 1.0
  end

  test "save_overlay_to_canonical rejects parent cycle (x00b8)" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-save-cycle", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])

    [a, b | _] = composed0["entries"]
    a_id = a["entity_id"]
    b_id = b["entity_id"]

    assert {:error, :parent_cycle} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "parents" => [
                 %{"entity_id" => a_id, "parent_entity_id" => b_id},
                 %{"entity_id" => b_id, "parent_entity_id" => a_id}
               ]
             })
  end

  test "save_overlay_to_canonical rejects unknown entity_id patch (x00b8)" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-save-unknown", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])

    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "parents" => [%{"entity_id" => 9_999_999, "parent_entity_id" => 0}]
             })
  end

  test "save_overlay_to_canonical rejects invalid field values (x00b8)" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-save-bad-field", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])
    eid = hd(composed0["entries"])["entity_id"]

    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "fields" => [%{"entity_id" => eid, "flags" => -1, "r" => 1.0}]
             })

    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "fields" => [%{"entity_id" => eid, "blake3" => "not-hex"}]
             })
  end

  test "save_overlay_to_canonical applies spawns and despawns (x00b9)" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-save-spawn", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])
    canon_count0 = length(composed0["entries"])
    existing_id = hd(composed0["entries"])["entity_id"]
    new_id = 50_000

    assert {:ok, after_spawn} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "spawns" => [
                 %{
                   "entity_id" => new_id,
                   "blake3" => @blake3,
                   "x" => 1.0,
                   "y" => 2.0,
                   "z" => 3.0
                 }
               ]
             })

    assert length(after_spawn["entries"]) == canon_count0 + 1
    spawned = Enum.find(after_spawn["entries"], &(&1["entity_id"] == new_id))
    assert spawned["blake3"] == @blake3
    assert spawned["x"] == 1.0

    assert {:ok, canon1, overlay1} = Rooms.unpack_revision(after_spawn["revision"])

    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon1, overlay1, %{
               "spawns" => [%{"entity_id" => new_id, "blake3" => String.duplicate("bb", 32)}]
             })

    assert {:ok, after_despawn} =
             Rooms.save_overlay_to_canonical(
               room_id,
               canon1,
               overlay1,
               %{"despawns" => [existing_id]},
               %{actor_sub: @owner}
             )

    refute Enum.any?(after_despawn["entries"], &(&1["entity_id"] == existing_id))
    assert Enum.any?(after_despawn["entries"], &(&1["entity_id"] == new_id))

    assert {:ok, _} = Rooms.handover(room_id, @owner, nil)
    assert {:ok, after_dormant} = Rooms.composed_scene(room_id)
    assert Enum.any?(after_dormant["entries"], &(&1["entity_id"] == new_id))
    refute Enum.any?(after_dormant["entries"], &(&1["entity_id"] == existing_id))
  end

  test "save_overlay_to_canonical despawn then spawn same blake3 replace (x00b9)" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-save-replace", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])

    assert {:ok, with_mesh} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "spawns" => [%{"entity_id" => 50_100, "blake3" => @blake3}]
             })

    assert {:ok, canon1, overlay1} = Rooms.unpack_revision(with_mesh["revision"])
    old_id = 50_100
    new_id = 50_101

    assert {:ok, replaced} =
             Rooms.save_overlay_to_canonical(
               room_id,
               canon1,
               overlay1,
               %{
                 "despawns" => [old_id],
                 "spawns" => [%{"entity_id" => new_id, "blake3" => @blake3, "x" => 9.0}]
               },
               %{actor_sub: @owner}
             )

    refute Enum.any?(replaced["entries"], &(&1["entity_id"] == old_id))
    kept = Enum.find(replaced["entries"], &(&1["entity_id"] == new_id))
    assert kept["blake3"] == @blake3
    assert kept["x"] == 9.0
  end

  test "save_overlay_to_canonical rejects spawn with missing parent (x00b9)" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-save-dangling-parent", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])
    parent_id = hd(composed0["entries"])["entity_id"]

    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(
               room_id,
               canon0,
               overlay0,
               %{
                 "despawns" => [parent_id],
                 "spawns" => [
                   %{
                     "entity_id" => 50_200,
                     "blake3" => @blake3,
                     "parent_entity_id" => parent_id
                   }
                 ]
               },
               %{actor_sub: @owner}
             )
  end

  test "canonical save at overlay stride ceiling resets to 0 and unlocks dormant (x0109)" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-ceil-save", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, _} = Rooms.unpack_revision(composed0["revision"])
    packed0 = composed0["revision"]

    ceiling = %{
      "revision" => 999_999,
      "entries" => [%{"blake3" => @blake3, "entity_id" => 60_001}]
    }

    assert {:ok, _} =
             World.Repo.query("UPDATE rooms SET session_overlay = ? WHERE room_id = ?", [
               Jason.encode!(ceiling),
               room_id
             ])

    assert {:error, :invalid_revision} = Rooms.handover(room_id, @owner, nil)

    assert {:ok, after_save} = Rooms.save_overlay_to_canonical(room_id, canon0, 999_999)
    assert {:ok, canon1, 0} = Rooms.unpack_revision(after_save["revision"])
    assert canon1 == canon0 + 1
    assert after_save["revision"] > packed0
    assert Enum.any?(after_save["entries"], fn e -> e["blake3"] == @blake3 end)

    assert {:ok, _} = Rooms.handover(room_id, @owner, nil)
    assert {:ok, after_dormant} = Rooms.composed_scene(room_id)
    assert Enum.any?(after_dormant["entries"], fn e -> e["blake3"] == @blake3 end)
  end

  test "scene CAS resets overlay revision to 0 while keeping overlay entries (x0109)" do
    scene_blake3 = String.duplicate("cc", 32)

    assert {:ok, room_id, _, _} = Rooms.create("ov-scene-reset", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])

    assert {:ok, composed1} =
             Rooms.append_overlay_entry(room_id, %{"blake3" => @blake3}, canon0, overlay0)

    assert {:ok, ^canon0, overlay1} = Rooms.unpack_revision(composed1["revision"])
    assert overlay1 > 0
    packed1 = composed1["revision"]

    assert {:ok, canon_after} =
             Rooms.append_scene_entry(room_id, %{"blake3" => scene_blake3}, canon0, overlay1)

    assert canon_after["revision"] == canon0 + 1

    assert {:ok, composed2} = Rooms.composed_scene(room_id)
    assert {:ok, canon1, 0} = Rooms.unpack_revision(composed2["revision"])
    assert canon1 == canon0 + 1
    assert composed2["revision"] > packed1
    assert Enum.any?(composed2["entries"], fn e -> e["blake3"] == @blake3 end)
    assert Enum.any?(composed2["entries"], fn e -> e["blake3"] == scene_blake3 end)
  end

  test "canonical scene CAS at overlay stride ceiling resets to 0 and unlocks dormant (x0109)" do
    scene_blake3 = String.duplicate("dd", 32)

    assert {:ok, room_id, _, _} = Rooms.create("ov-ceil-scene", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, _} = Rooms.unpack_revision(composed0["revision"])
    packed0 = composed0["revision"]

    ceiling = %{
      "revision" => 999_999,
      "entries" => [%{"blake3" => @blake3, "entity_id" => 60_002}]
    }

    assert {:ok, _} =
             World.Repo.query("UPDATE rooms SET session_overlay = ? WHERE room_id = ?", [
               Jason.encode!(ceiling),
               room_id
             ])

    assert {:error, :invalid_revision} = Rooms.handover(room_id, @owner, nil)

    assert {:ok, _} =
             Rooms.append_scene_entry(room_id, %{"blake3" => scene_blake3}, canon0, 999_999)

    assert {:ok, composed1} = Rooms.composed_scene(room_id)
    assert {:ok, canon1, 0} = Rooms.unpack_revision(composed1["revision"])
    assert canon1 == canon0 + 1
    assert composed1["revision"] > packed0
    assert Enum.any?(composed1["entries"], fn e -> e["blake3"] == @blake3 end)
    assert Enum.any?(composed1["entries"], fn e -> e["blake3"] == scene_blake3 end)

    assert {:ok, _} = Rooms.handover(room_id, @owner, nil)
    assert {:ok, after_dormant} = Rooms.composed_scene(room_id)
    # Overlay entry was not saved to canonical — dormant clear drops it.
    refute Enum.any?(after_dormant["entries"], fn e -> e["blake3"] == @blake3 end)
    assert Enum.any?(after_dormant["entries"], fn e -> e["blake3"] == scene_blake3 end)
  end

  test "empty overlay at stride ceiling: empty Save stays stuck; scene CAS unlocks (x011b)" do
    scene_blake3 = String.duplicate("ee", 32)

    assert {:ok, room_id, _, _} = Rooms.create("ov-empty-ceil-scene", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, _} = Rooms.unpack_revision(composed0["revision"])

    ceiling = %{"revision" => 999_999, "entries" => []}

    assert {:ok, _} =
             World.Repo.query("UPDATE rooms SET session_overlay = ? WHERE room_id = ?", [
               Jason.encode!(ceiling),
               room_id
             ])

    assert {:ok, at_ceiling} = Rooms.composed_scene(room_id)
    assert {:ok, ^canon0, 999_999} = Rooms.unpack_revision(at_ceiling["revision"])
    packed_ceiling = at_ceiling["revision"]
    assert {:error, :invalid_revision} = Rooms.handover(room_id, @owner, nil)

    assert {:ok, stuck} = Rooms.save_overlay_to_canonical(room_id, canon0, 999_999)
    assert stuck["revision"] == packed_ceiling
    assert {:ok, ^canon0, 999_999} = Rooms.unpack_revision(stuck["revision"])
    assert {:error, :invalid_revision} = Rooms.handover(room_id, @owner, nil)

    assert {:ok, _} =
             Rooms.append_scene_entry(room_id, %{"blake3" => scene_blake3}, canon0, 999_999)

    assert {:ok, composed1} = Rooms.composed_scene(room_id)
    assert {:ok, canon1, 0} = Rooms.unpack_revision(composed1["revision"])
    assert canon1 == canon0 + 1
    assert composed1["revision"] > packed_ceiling
    assert Enum.any?(composed1["entries"], fn e -> e["blake3"] == scene_blake3 end)

    assert {:ok, _} = Rooms.handover(room_id, @owner, nil)
    assert {:ok, after_dormant} = Rooms.composed_scene(room_id)
    assert Enum.any?(after_dormant["entries"], fn e -> e["blake3"] == scene_blake3 end)
  end

  test "empty overlay at stride ceiling: non-empty Save resets rev and unlocks dormant (x011b)" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-empty-ceil-save", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, _} = Rooms.unpack_revision(composed0["revision"])

    [a, b | _] = composed0["entries"]
    a_id = a["entity_id"]
    b_id = b["entity_id"]

    ceiling = %{"revision" => 999_999, "entries" => []}

    assert {:ok, _} =
             World.Repo.query("UPDATE rooms SET session_overlay = ? WHERE room_id = ?", [
               Jason.encode!(ceiling),
               room_id
             ])

    assert {:ok, at_ceiling} = Rooms.composed_scene(room_id)
    assert {:ok, ^canon0, 999_999} = Rooms.unpack_revision(at_ceiling["revision"])
    packed_ceiling = at_ceiling["revision"]

    assert {:error, :invalid_revision} = Rooms.handover(room_id, @owner, nil)

    assert {:ok, after_save} =
             Rooms.save_overlay_to_canonical(room_id, canon0, 999_999, %{
               "parents" => [%{"entity_id" => a_id, "parent_entity_id" => b_id}],
               "fields" => [
                 %{
                   "entity_id" => a_id,
                   "r" => 0.25,
                   "g" => 0.5,
                   "b" => 0.75,
                   "a" => 1.0,
                   "flags" => 1
                 }
               ]
             })

    assert {:ok, canon1, 0} = Rooms.unpack_revision(after_save["revision"])
    assert canon1 == canon0 + 1
    assert after_save["revision"] > packed_ceiling

    entry = Enum.find(after_save["entries"], &(&1["entity_id"] == a_id))
    assert entry["parent_entity_id"] == b_id
    assert entry["r"] == 0.25

    assert {:ok, _} = Rooms.handover(room_id, @owner, nil)
    assert {:ok, after_dormant} = Rooms.composed_scene(room_id)
    kept = Enum.find(after_dormant["entries"], &(&1["entity_id"] == a_id))
    assert kept["parent_entity_id"] == b_id
    assert kept["r"] == 0.25
  end

  test "save_overlay_to_canonical persists box and mesh subtree duplicates with components (S12)" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-save-duplicates", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])

    box_src =
      Enum.find(composed0["entries"], fn e ->
        (e["blake3"] || "") == "" and (e["half_extent"] || 0.0) > 0.0
      end)

    mesh_src =
      Enum.find(composed0["entries"], fn e ->
        is_binary(e["blake3"]) and byte_size(e["blake3"]) == 64
      end)

    assert box_src != nil
    assert mesh_src != nil

    dup_box_id = 51_001
    dup_mesh_id = 51_002

    assert {:ok, saved} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "duplicates" => [
                 %{
                   "entity_id" => dup_box_id,
                   "source_entity_id" => box_src["entity_id"],
                   "parent_entity_id" => 0,
                   "blake3" => "",
                   "half_extent" => box_src["half_extent"],
                   "flags" => box_src["flags"],
                   "x" => 3.5,
                   "y" => 1.25,
                   "z" => -2.0,
                   "sx" => 1.5,
                   "sy" => 1.5,
                   "sz" => 1.5,
                   "r" => 0.1,
                   "g" => 0.9,
                   "b" => 0.2,
                   "a" => 1.0
                 },
                 %{
                   "entity_id" => dup_mesh_id,
                   "source_entity_id" => mesh_src["entity_id"],
                   "parent_entity_id" => dup_box_id,
                   "blake3" => mesh_src["blake3"],
                   "half_extent" => 0.0,
                   "flags" => 0,
                   "x" => 4.0,
                   "y" => 1.5,
                   "z" => -2.0
                 }
               ],
               "components" => [
                 %{
                   "component_id" => 701,
                   "owner_entity_id" => dup_box_id,
                   "kind" => 2,
                   "enabled" => true,
                   "props" => [%{"prop_key" => 20, "value_hex" => "02000000"}]
                 }
               ]
             })

    dup_box = Enum.find(saved["entries"], &(&1["entity_id"] == dup_box_id))
    dup_mesh = Enum.find(saved["entries"], &(&1["entity_id"] == dup_mesh_id))
    assert dup_box["half_extent"] == box_src["half_extent"]
    assert dup_box["x"] == 3.5
    assert dup_box["sx"] == 1.5
    assert dup_mesh["blake3"] == mesh_src["blake3"]
    assert dup_mesh["parent_entity_id"] == dup_box_id
    assert Enum.any?(saved["components"], &(&1["owner_entity_id"] == dup_box_id))
  end

  test "save_overlay_to_canonical rejects tampered or unauthenticated duplicates (S12)" do
    assert {:ok, room_id, _, _} = Rooms.create("ov-save-duplicates-reject", @owner)
    assert {:ok, _} = Rooms.activate_as_host(room_id, @owner)
    assert {:ok, composed0} = Rooms.composed_scene(room_id)
    assert {:ok, canon0, overlay0} = Rooms.unpack_revision(composed0["revision"])

    box_src =
      Enum.find(composed0["entries"], fn e ->
        (e["blake3"] || "") == "" and (e["half_extent"] || 0.0) > 0.0
      end)

    mesh_src =
      Enum.find(composed0["entries"], fn e ->
        is_binary(e["blake3"]) and byte_size(e["blake3"]) == 64
      end)

    forged_blake3 = String.duplicate("de", 32)

    # Forged blake3 on a box duplicate must fail closed.
    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "duplicates" => [
                 %{
                   "entity_id" => 52_001,
                   "source_entity_id" => box_src["entity_id"],
                   "blake3" => forged_blake3,
                   "half_extent" => 0.0
                 }
               ]
             })

    # Forged blake3 swapped on a mesh duplicate must fail closed.
    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "duplicates" => [
                 %{
                   "entity_id" => 52_002,
                   "source_entity_id" => mesh_src["entity_id"],
                   "blake3" => forged_blake3,
                   "half_extent" => 0.0
                 }
               ]
             })

    # Tampered half_extent on a box duplicate must fail closed.
    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "duplicates" => [
                 %{
                   "entity_id" => 52_003,
                   "source_entity_id" => box_src["entity_id"],
                   "blake3" => "",
                   "half_extent" => box_src["half_extent"] + 1.0
                 }
               ]
             })

    # Missing source_entity_id must fail closed.
    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "duplicates" => [
                 %{
                   "entity_id" => 52_004,
                   "source_entity_id" => 99_999,
                   "blake3" => "",
                   "half_extent" => 0.25
                 }
               ]
             })

    # Malformed scale (string / oversize) and zero-norm quaternion must fail closed.
    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "duplicates" => [
                 %{
                   "entity_id" => 52_005,
                   "source_entity_id" => box_src["entity_id"],
                   "blake3" => "",
                   "half_extent" => box_src["half_extent"],
                   "sx" => "1.5abc"
                 }
               ]
             })

    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "duplicates" => [
                 %{
                   "entity_id" => 52_006,
                   "source_entity_id" => box_src["entity_id"],
                   "blake3" => "",
                   "half_extent" => box_src["half_extent"],
                   "sx" => 1001.0
                 }
               ]
             })

    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon0, overlay0, %{
               "duplicates" => [
                 %{
                   "entity_id" => 52_007,
                   "source_entity_id" => box_src["entity_id"],
                   "blake3" => "",
                   "half_extent" => box_src["half_extent"],
                   "qx" => 0.0,
                   "qy" => 0.0,
                   "qz" => 0.0,
                   "qw" => 0.0
                 }
               ]
             })

    # Canonical Box despawn succeeds on Save (owner actor); user_root despawn stays fail-closed.
    assert {:ok, after_box_despawn} =
             Rooms.save_overlay_to_canonical(
               room_id,
               canon0,
               overlay0,
               %{"despawns" => [box_src["entity_id"]]},
               %{actor_sub: @owner}
             )

    refute Enum.any?(after_box_despawn["entries"], &(&1["entity_id"] == box_src["entity_id"]))
    assert {:ok, canon1, overlay1} = Rooms.unpack_revision(after_box_despawn["revision"])

    assert {:error, :invalid_entry} =
             Rooms.save_overlay_to_canonical(room_id, canon1, overlay1, %{
               "despawns" => [10_000]
             })
  end
end
