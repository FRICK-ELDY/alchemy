defmodule World.AudioWireVectorTest do
  @moduledoc """
  x0149: the Rust-generated audio signature vector (`protocol/testdata/audio/`) verifies under
  OTP `:crypto` — pins the cross-language canonical-bytes contract.

  P1-3: the fixtures live outside `world-server/`. The directory is resolved once per run by
  `World.TestProtocolTestdata` and a missing directory fails the suite (never skipped).
  """
  use ExUnit.Case, async: true

  alias World.TestProtocolTestdata, as: Testdata

  setup_all do
    case Testdata.audio_dir() do
      {:ok, dir} -> %{dir: dir}
      {:error, message} -> raise message
    end
  end

  defp hex!(dir, name) do
    dir
    |> Path.join(name)
    |> File.read!()
    |> String.trim()
    |> Base.decode16!(case: :lower)
  end

  defp verify(msg, sig, pub), do: :crypto.verify(:eddsa, :none, msg, sig, [pub, :ed25519])

  test "frame and checkpoint signatures verify; domains are separated", %{dir: dir} do
    pub = hex!(dir, "session_pub.hex")
    frame = hex!(dir, "frame_canonical.hex")
    frame_sig = hex!(dir, "frame_sig.hex")
    ckpt = hex!(dir, "checkpoint_canonical.hex")
    ckpt_sig = hex!(dir, "checkpoint_sig.hex")

    assert verify(frame, frame_sig, pub)
    assert verify(ckpt, ckpt_sig, pub)

    # A signature of one domain never verifies the other message.
    refute verify(ckpt, frame_sig, pub)
    refute verify(frame, ckpt_sig, pub)

    assert String.starts_with?(frame, "alchemy/audio/v1|")
    assert String.starts_with?(ckpt, "alchemy/audio-ckpt/v1|")
  end

  test "tampering epoch / seq / last payload byte breaks the signature", %{dir: dir} do
    pub = hex!(dir, "session_pub.hex")
    frame = hex!(dir, "frame_canonical.hex")
    sig = hex!(dir, "frame_sig.hex")

    # Layout: domain(17) room(2+9) sub(2+36) session_pub(32) epoch(8) seq(8) …
    epoch_off = 17 + 2 + 9 + 2 + 36 + 32
    seq_off = epoch_off + 8

    for idx <- [epoch_off, seq_off, byte_size(frame) - 1] do
      b = :binary.at(frame, idx)
      head = binary_part(frame, 0, idx)
      tail = binary_part(frame, idx + 1, byte_size(frame) - idx - 1)
      tampered = <<head::binary, Bitwise.bxor(b, 1), tail::binary>>
      refute verify(tampered, sig, pub)
    end
  end

  test "checkpoint canonical bytes end with span, count and the 32-byte digest", %{dir: dir} do
    assert byte_size(hex!(dir, "checkpoint_digest.hex")) == 32
    ckpt = hex!(dir, "checkpoint_canonical.hex")
    # …|start_seq u64 | end_seq u64 | frame_count u32 | digest[32]
    tail = binary_part(ckpt, byte_size(ckpt) - 52, 52)
    <<start_seq::little-64, end_seq::little-64, count::little-32, digest::binary-size(32)>> = tail

    assert {start_seq, end_seq, count} == {42, 44, 3}
    assert digest == hex!(dir, "checkpoint_digest.hex")
  end
end
