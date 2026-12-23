defmodule AiServer.FramingTest do
  use ExUnit.Case, async: true

  alias AiServer.Framing

  test "accepts exact boundary sizes: max-1 and max (16 KiB)" do
    max = Framing.default_max_frame_bytes()
    assert max == 16_384

    below = String.duplicate("a", max - 1)
    exact = String.duplicate("b", max)

    assert {:ok, frame_below} = Framing.encode(below)
    assert {:ok, frame_exact} = Framing.encode(exact)

    assert {:ok, [^below], <<>>} = Framing.decode_all(frame_below)
    assert {:ok, [^exact], <<>>} = Framing.decode_all(frame_exact)
  end

  test "rejects max+1 payload on encode and on header-only decode before payload allocation" do
    max = Framing.default_max_frame_bytes()
    above = String.duplicate("c", max + 1)

    assert {:error, :frame_too_large} = Framing.encode(above)

    # ペイロード本体が届く前の 4 バイトヘッダのみで即拒否すること（確保前検査）
    header_only = <<max + 1::unsigned-big-integer-size(32)>>
    assert {:error, :frame_too_large} = Framing.decode_all(header_only)
  end

  test "rejects zero-length frame on encode and decode" do
    assert {:error, :empty_frame} = Framing.encode(<<>>)
    assert {:error, :empty_frame} = Framing.decode_all(<<0::unsigned-big-integer-size(32)>>)
  end

  test "reconstructs split and concatenated frames" do
    {:ok, f1} = Framing.encode("hello")
    {:ok, f2} = Framing.encode("world!")
    combined = f1 <> f2

    <<part1::binary-size(3), part2::binary-size(5), part3::binary>> = combined

    assert {:ok, [], rest1} = Framing.decode_all(part1)
    assert {:ok, [], rest2} = Framing.decode_all(rest1 <> part2)
    assert {:ok, ["hello", "world!"], <<>>} = Framing.decode_all(rest2 <> part3)
  end

  test "detects truncated frame on EOF" do
    assert :ok = Framing.eof_check(<<>>)
    assert {:error, :truncated_frame} = Framing.eof_check(<<0, 0, 0, 10, "abc">>)
    assert {:error, :truncated_frame} = Framing.eof_check(<<0, 0>>)
  end
end
