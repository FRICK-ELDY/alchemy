defmodule World.RoomParticipantsTest do
  use World.DataCase, async: false

  alias World.RoomParticipants
  alias World.Rooms
  alias World.TestPruneMetaHelpers

  @owner "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
  @editor "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"
  @stranger "cccccccc-cccc-cccc-cccc-cccccccccccc"

  setup do
    RoomParticipants.ensure_table!()
    :ok
  end

  test "editor_subs JSON path works without Room Token ledger (x00b5)" do
    room_id = "rp-editor-json"
    assert {:ok, ^room_id, _, _} = Rooms.create(room_id, @owner)
    assert :ok = Rooms.set_editor_subs(room_id, @owner, [@editor])

    # No RoomParticipants.note/3 for editor — role path must decode JSON column.
    assert RoomParticipants.participant?(room_id, @owner)
    assert RoomParticipants.participant?(room_id, @editor)
    refute RoomParticipants.participant?(room_id, @stranger)
  end

  test "List.wrap on raw editor_subs string would miss editor (regression guard)" do
    room_id = "rp-editor-raw"
    assert {:ok, ^room_id, _, _} = Rooms.create(room_id, @owner)
    assert :ok = Rooms.set_editor_subs(room_id, @owner, [@editor])
    assert {:ok, room} = Rooms.get(room_id)

    # Column is JSON text, not a list — wrapping it never matches the UUID.
    refute is_list(room.editor_subs)
    refute @editor in List.wrap(room.editor_subs)
    assert @editor in Rooms.editor_subs(room)
  end

  describe "automatic prune (s-1185)" do
    setup do
      TestPruneMetaHelpers.isolate_last_prune!(RoomParticipants)

      now = System.system_time(:second)
      room_id = "rp-prune-#{System.unique_integer([:positive])}"
      insert_expired!(room_id, now)
      %{room_id: room_id, now: now}
    end

    test "first note/3 after boot prunes expired rows and keeps live ones", ctx do
      live_room = ctx.room_id <> "-live"
      :ets.insert(RoomParticipants, {{live_room, @editor}, ctx.now + 300})

      assert :ok = RoomParticipants.note(ctx.room_id, @editor, ctx.now + 300)

      refute expired_row?(ctx.room_id)
      assert RoomParticipants.participant?(live_room, @editor)
      assert RoomParticipants.participant?(ctx.room_id, @editor)
    end

    test "first participant?/2 after boot prunes rows other than the queried key", ctx do
      refute RoomParticipants.participant?(ctx.room_id, @editor)
      refute expired_row?(ctx.room_id)
    end

    test "second call within the interval does not prune", ctx do
      assert :ok = RoomParticipants.note(ctx.room_id, @editor, ctx.now + 300)
      refute expired_row?(ctx.room_id)
      insert_expired!(ctx.room_id, ctx.now)

      assert :ok = RoomParticipants.note(ctx.room_id, @editor, ctx.now + 600)
      assert RoomParticipants.participant?(ctx.room_id, @editor)
      assert expired_row?(ctx.room_id)
    end

    test "prunes again once the interval has elapsed", ctx do
      TestPruneMetaHelpers.put_last_prune_ago!(RoomParticipants, 30_000)

      assert :ok = RoomParticipants.note(ctx.room_id, @editor, ctx.now + 300)
      refute expired_row?(ctx.room_id)
    end
  end

  defp insert_expired!(room_id, now) do
    :ets.insert(RoomParticipants, {{room_id, @stranger}, now - 60})
  end

  # Raw lookup: `participant?/2` would itself delete the expired row it is asked about.
  defp expired_row?(room_id), do: :ets.member(RoomParticipants, {room_id, @stranger})
end
