defmodule World.TestVoiceClip do
  @moduledoc """
  x0153 test helper: builds signed `VoiceReportClip` protobuf bodies in pure Elixir.

  The canonical signing layout mirrors `alchemy_protocol::audio_wire` (x0149; shared test
  vectors in `protocol/testdata/audio/`). Checkpoint digests need BLAKE3, which OTP lacks, so
  they are produced by the `blake3-hash` binary (`:blake3_hash_bin`, set in `test_helper.exs`).
  """

  import Bitwise

  @frame_domain "alchemy/audio/v1|"
  @ckpt_domain "alchemy/audio-ckpt/v1|"

  @doc "Ed25519 session keypair `{pub, priv}`."
  def keypair, do: :crypto.generate_key(:eddsa, :ed25519)

  @doc "Unsigned frame (`tick` defaults to `seq`; 60-byte payload)."
  def frame(seq, opts \\ []) do
    tick = Keyword.get(opts, :tick, seq)

    %{
      seq: seq,
      tick: tick,
      ts: Keyword.fetch!(opts, :ts_base) + tick * 20,
      payload: Keyword.get(opts, :payload, :binary.copy(<<rem(seq, 251)>>, 60)),
      sig: ""
    }
  end

  @doc "Stream context for signing: `%{room, sub, pub, priv, epoch}`."
  def ctx(room, sub, {pub, priv}, epoch),
    do: %{room: room, sub: sub, pub: pub, priv: priv, epoch: epoch}

  def frame_canon(ctx, f) do
    [
      @frame_domain,
      ctx_bytes(ctx),
      <<f.seq::little-64, f.tick::little-64, f.ts::little-64, 1::little-32,
        byte_size(f.payload)::little-32>>,
      f.payload
    ]
    |> IO.iodata_to_binary()
  end

  def sign_frame(ctx, f), do: %{f | sig: sign(ctx, frame_canon(ctx, f))}

  @doc "Frames `from..to` (tick = seq), signed."
  def signed_frames(ctx, from, to, ts_base) do
    for seq <- from..to//1, do: sign_frame(ctx, frame(seq, ts_base: ts_base))
  end

  @doc "Signed checkpoint over `frames` (contiguous, seq-ordered)."
  def checkpoint(ctx, frames) do
    start_seq = List.first(frames).seq
    end_seq = List.last(frames).seq
    count = length(frames)
    digest = frames |> Enum.map(&frame_canon(ctx, &1)) |> IO.iodata_to_binary() |> blake3()

    canon =
      IO.iodata_to_binary([
        @ckpt_domain,
        ctx_bytes(ctx),
        <<start_seq::little-64, end_seq::little-64, count::little-32>>,
        digest
      ])

    %{start_seq: start_seq, end_seq: end_seq, count: count, digest: digest, sig: sign(ctx, canon)}
  end

  @doc "A stream map for `encode_clip/2`."
  def stream(ctx, frames, checkpoints \\ []),
    do: %{sub: ctx.sub, pub: ctx.pub, epoch: ctx.epoch, frames: frames, checkpoints: checkpoints}

  @doc "Encode a `VoiceReportClip` (`room_id = 1`, `streams = 2`)."
  def encode_clip(room, streams) do
    IO.iodata_to_binary([ld(1, room) | Enum.map(streams, &ld(2, encode_stream(&1)))])
  end

  defp encode_stream(s) do
    [
      ld(1, s.sub),
      ld(2, s.pub),
      varint_field(3, s.epoch),
      Enum.map(s.frames, &ld(4, encode_frame(&1))),
      Enum.map(s.checkpoints, &ld(5, encode_checkpoint(&1)))
    ]
  end

  defp encode_frame(f) do
    [
      varint_field(1, f.seq),
      varint_field(2, f.tick),
      varint_field(3, f.ts),
      varint_field(4, 1),
      ld(5, f.payload),
      ld(6, f.sig)
    ]
  end

  defp encode_checkpoint(c) do
    [
      varint_field(1, c.start_seq),
      varint_field(2, c.end_seq),
      varint_field(3, c.count),
      ld(4, c.digest),
      ld(5, c.sig)
    ]
  end

  # -- low level ------------------------------------------------------------------------

  defp ctx_bytes(%{room: room, sub: sub, pub: pub, epoch: epoch}) do
    <<byte_size(room)::little-16, room::binary, byte_size(sub)::little-16, sub::binary,
      pub::binary, epoch::little-64>>
  end

  defp sign(%{priv: priv}, msg), do: :crypto.sign(:eddsa, :none, msg, [priv, :ed25519])

  defp ld(field, bytes) when is_binary(bytes),
    do: [varint(field <<< 3 ||| 2), varint(byte_size(bytes)), bytes]

  defp ld(field, iodata), do: ld(field, IO.iodata_to_binary(iodata))

  defp varint_field(field, value), do: [varint(field <<< 3), varint(value)]

  defp varint(n) when n < 128, do: <<n>>
  defp varint(n), do: <<1::1, band(n, 0x7F)::7, varint(n >>> 7)::binary>>

  @doc "Lowercase-hex BLAKE3 → raw 32 bytes via the `blake3-hash` one-shot CLI."
  def blake3(bytes) do
    bin = Application.fetch_env!(:world, :blake3_hash_bin)
    path = Path.join(System.tmp_dir!(), "world-test-b3-#{System.unique_integer([:positive])}.bin")
    File.write!(path, bytes)

    try do
      {hex, 0} = System.cmd(bin, [path])
      Base.decode16!(String.trim(hex), case: :lower)
    after
      File.rm(path)
    end
  end
end
