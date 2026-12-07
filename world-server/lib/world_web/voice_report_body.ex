defmodule WorldWeb.VoiceReportBody do
  @moduledoc """
  x0153: bounded read of the voice-report request body.

  Guarantees:

  - A declared `content-length` above `:voice_report_max_body_bytes` is refused **before any body
    byte is read**.
  - Otherwise the body is read in 64 KiB chunks and the **actually received** byte count is
    checked after every chunk, so a missing / lying `content-length` or chunked upload cannot
    exceed the limit by more than one chunk (and never reaches the Port or the verifier).
  - A total deadline (`:voice_report_read_timeout_ms`) bounds slow senders; each chunk read is
    capped by the remaining time.

  Non-guarantees: protection from the connection staying open after an error (the HTTP server
  closes it); bandwidth shaping.
  """

  alias World.Moderation.VoiceReportConfig

  @chunk 65_536

  @type error :: :voice_report_too_large | :request_timeout | :invalid_body

  @spec read(Plug.Conn.t()) :: {:ok, binary(), Plug.Conn.t()} | {:error, error()}
  def read(%Plug.Conn{} = conn) do
    max = VoiceReportConfig.max_body_bytes()

    if declared_too_large?(conn, max) do
      {:error, :voice_report_too_large}
    else
      deadline = System.monotonic_time(:millisecond) + VoiceReportConfig.read_timeout_ms()
      loop(conn, [], 0, max, deadline)
    end
  end

  defp declared_too_large?(conn, max) do
    with [raw] <- Plug.Conn.get_req_header(conn, "content-length"),
         {len, ""} <- Integer.parse(raw) do
      len > max
    else
      _ -> false
    end
  end

  defp loop(conn, acc, size, max, deadline) do
    remaining = deadline - System.monotonic_time(:millisecond)

    if remaining <= 0 do
      {:error, :request_timeout}
    else
      opts = [length: @chunk, read_length: @chunk, read_timeout: min(remaining, 5_000)]

      case Plug.Conn.read_body(conn, opts) do
        {:ok, chunk, conn} ->
          finish(conn, acc, chunk, size, max)

        {:more, chunk, conn} ->
          step(conn, acc, chunk, size, max, deadline)

        {:error, :timeout} ->
          {:error, :request_timeout}

        {:error, _} ->
          {:error, :invalid_body}
      end
    end
  end

  defp finish(conn, acc, chunk, size, max) do
    if size + byte_size(chunk) > max,
      do: {:error, :voice_report_too_large},
      else: {:ok, IO.iodata_to_binary([acc, chunk]), conn}
  end

  defp step(conn, acc, chunk, size, max, deadline) do
    total = size + byte_size(chunk)

    if total > max,
      do: {:error, :voice_report_too_large},
      else: loop(conn, [acc, chunk], total, max, deadline)
  end
end
