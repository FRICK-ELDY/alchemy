defmodule AiServer.Framing do
  @moduledoc """
  親子専用 stdio ストリーム向けの長さ付きバイナリフレーミング。

  フレーム形式は `<<length::unsigned-big-integer-size(32), payload::binary-size(length)>>`。

  ## 保証する

  - 長さヘッダ（4 バイト）を読んだ時点で `length == 0` または `length > max_frame_bytes`
    を検出し、ペイロード確保・蓄積前にエラーを返す。
  - 分割受信・連結受信の双方から完全なフレーム列を順序どおりに復元する。
  - EOF 時に未完了の残余バイトが残っている場合、途中切断（`:truncated_frame`）として検出する。

  ## 保証しない

  - ペイロードの UTF-8 妥当性や JSON スキーマ検証（`AiServer.Protocol` の責務）。
  - 不正なフレーム長・途中切断からのストリーム再同期（境界復元不能のため接続を閉じる）。
  """

  @default_max_frame_bytes 16_384

  @type decode_error :: :empty_frame | :frame_too_large | :truncated_frame
  @type encode_error :: :empty_frame | :frame_too_large

  @doc """
  既定の最大フレームバイト数（16 KiB）を返す。
  """
  @spec default_max_frame_bytes() :: pos_integer()
  def default_max_frame_bytes, do: @default_max_frame_bytes

  @doc """
  ペイロードを長さ付きフレームへエンコードする。
  """
  @spec encode(binary(), pos_integer()) :: {:ok, binary()} | {:error, encode_error()}
  def encode(payload, max_frame_bytes \\ @default_max_frame_bytes)
      when is_binary(payload) and is_integer(max_frame_bytes) and max_frame_bytes > 0 do
    size = byte_size(payload)

    cond do
      size == 0 ->
        {:error, :empty_frame}

      size > max_frame_bytes ->
        {:error, :frame_too_large}

      true ->
        {:ok, <<size::unsigned-big-integer-size(32), payload::binary>>}
    end
  end

  @doc """
  受信済みバッファから完全なフレームをすべて取り出し、未完了の残余バッファを返す。

  長さヘッダが `0` または `max_frame_bytes` 超過の場合はペイロードを待たず即座にエラーを返す。
  """
  @spec decode_all(binary(), pos_integer()) ::
          {:ok, [binary()], binary()} | {:error, :empty_frame | :frame_too_large}
  def decode_all(buffer, max_frame_bytes \\ @default_max_frame_bytes)
      when is_binary(buffer) and is_integer(max_frame_bytes) and max_frame_bytes > 0 do
    do_decode_all(buffer, max_frame_bytes, [])
  end

  @doc """
  EOF 到達時に残余バッファが空であるかを検証する。
  """
  @spec eof_check(binary()) :: :ok | {:error, :truncated_frame}
  def eof_check(<<>>), do: :ok
  def eof_check(rest) when is_binary(rest), do: {:error, :truncated_frame}

  defp do_decode_all(<<>>, _max_frame_bytes, acc) do
    {:ok, Enum.reverse(acc), <<>>}
  end

  defp do_decode_all(buffer, _max_frame_bytes, acc) when byte_size(buffer) < 4 do
    {:ok, Enum.reverse(acc), buffer}
  end

  defp do_decode_all(
         <<len::unsigned-big-integer-size(32), rest::binary>> = buffer,
         max_frame_bytes,
         acc
       ) do
    cond do
      len == 0 ->
        {:error, :empty_frame}

      len > max_frame_bytes ->
        {:error, :frame_too_large}

      byte_size(rest) < len ->
        {:ok, Enum.reverse(acc), buffer}

      true ->
        <<payload::binary-size(^len), tail::binary>> = rest
        do_decode_all(tail, max_frame_bytes, [payload | acc])
    end
  end
end
