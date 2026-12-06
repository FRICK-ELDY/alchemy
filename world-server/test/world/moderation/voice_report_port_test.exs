defmodule World.Moderation.VoiceReportPortTest do
  @moduledoc "x0153: intake Port (bounded parse) and reply parser; VerifySlots semaphore."
  use ExUnit.Case, async: false

  alias World.Moderation.{VerifySlots, VoiceReportIntake, VoiceReportPort}
  alias World.TestVoiceClip, as: Clip

  @room "port-room"

  defp clip(frame_count \\ 3) do
    kp = Clip.keypair()
    ctx = Clip.ctx(@room, "sender-1", kp, 1)
    frames = Clip.signed_frames(ctx, 1, frame_count, 1_700_000_000_000)

    {ctx, frames,
     Clip.encode_clip(@room, [Clip.stream(ctx, frames, [Clip.checkpoint(ctx, frames)])])}
  end

  describe "intake/1" do
    test "returns a reply the parser understands (digest audit over the checkpoint span)" do
      {ctx, frames, body} = clip(5)
      assert {:ok, reply} = VoiceReportPort.intake(body)
      assert {:ok, parsed} = VoiceReportIntake.parse(reply)

      assert parsed.room_id == @room
      assert parsed.total_frames == 5
      assert parsed.clip_blake3 == Clip.blake3(body) |> Base.encode16(case: :lower)
      assert [stream] = parsed.streams
      assert stream.sender_sub == "sender-1"
      assert stream.session_pub == ctx.pub
      assert stream.epoch == 1
      assert stream.frame_count == length(frames)
      assert [%{audit: :verified}] = stream.checkpoints
      assert stream.verified_frames == 5
    end

    test "stable rejection codes for malformed clips, Port stays usable" do
      assert {:error, {:rejected, code}} = VoiceReportPort.intake(:crypto.strong_rand_bytes(64))
      assert is_binary(code) and code != ""

      {_ctx, _frames, body} = clip()
      assert {:ok, _} = VoiceReportPort.intake(body)
    end

    test "a missing binary is :unavailable, not a crash" do
      previous = Application.fetch_env!(:world, :voice_report_intake_bin)
      Application.put_env(:world, :voice_report_intake_bin, "/nonexistent/voice-report-intake")
      on_exit(fn -> Application.put_env(:world, :voice_report_intake_bin, previous) end)

      {:ok, pid} = VoiceReportPort.start_link(partition: 0)
      assert {:error, :unavailable} = GenServer.call(pid, {:intake, "x"})
      GenServer.stop(pid)
    end

    test "a body above the Port packet ceiling is refused by the Port, not parsed" do
      previous = Application.fetch_env(:world, :voice_report_max_body_bytes)
      Application.put_env(:world, :voice_report_max_body_bytes, 512)

      on_exit(fn ->
        case previous do
          {:ok, v} -> Application.put_env(:world, :voice_report_max_body_bytes, v)
          :error -> Application.delete_env(:world, :voice_report_max_body_bytes)
        end
      end)

      {:ok, pid} = VoiceReportPort.start_link(partition: 0)
      {_ctx, _frames, body} = clip(10)
      assert byte_size(body) > 512
      # Oversize is a framing error: the Port exits instead of parsing, so the caller sees
      # `:unavailable` (and the next call respawns it), never a parsed reply.
      assert {:error, :unavailable} = GenServer.call(pid, {:intake, body})
      GenServer.stop(pid)
    end
  end

  describe "VoiceReportIntake.parse/1" do
    test "rejects truncated and foreign replies" do
      {_ctx, _frames, body} = clip()
      {:ok, reply} = VoiceReportPort.intake(body)

      assert {:error, :bad_reply} = VoiceReportIntake.parse("")

      assert {:error, :bad_reply} =
               VoiceReportIntake.parse("XYZ" <> binary_part(reply, 3, byte_size(reply) - 3))

      assert {:error, :bad_reply} =
               VoiceReportIntake.parse(binary_part(reply, 0, byte_size(reply) - 1))

      assert {:error, :bad_reply} = VoiceReportIntake.parse(reply <> <<0>>)
    end
  end

  describe "VerifySlots" do
    setup do
      previous = Application.fetch_env(:world, :voice_report_verify_concurrency)
      Application.put_env(:world, :voice_report_verify_concurrency, 2)

      on_exit(fn ->
        case previous do
          {:ok, v} -> Application.put_env(:world, :voice_report_verify_concurrency, v)
          :error -> Application.delete_env(:world, :voice_report_verify_concurrency)
        end
      end)

      assert VerifySlots.inflight() == 0
      :ok
    end

    test "caps concurrency and releases on return, raise, throw and exit" do
      assert :ok = VerifySlots.acquire()
      assert :ok = VerifySlots.acquire()
      assert {:error, :busy} = VerifySlots.acquire()
      assert {:error, :verification_busy} = VerifySlots.with_slot(fn -> :never end)
      # A refused acquire must not leak its own increment.
      assert VerifySlots.inflight() == 2
      VerifySlots.release()
      VerifySlots.release()
      assert VerifySlots.inflight() == 0

      assert :done = VerifySlots.with_slot(fn -> :done end)
      assert_raise RuntimeError, fn -> VerifySlots.with_slot(fn -> raise "boom" end) end
      assert catch_throw(VerifySlots.with_slot(fn -> throw(:t) end)) == :t
      assert catch_exit(VerifySlots.with_slot(fn -> exit(:x) end)) == :x
      assert VerifySlots.inflight() == 0
    end

    test "release never goes negative" do
      VerifySlots.release()
      VerifySlots.release()
      assert VerifySlots.inflight() == 0
    end
  end
end
