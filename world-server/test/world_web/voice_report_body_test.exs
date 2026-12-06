defmodule WorldWeb.VoiceReportBodyTest do
  @moduledoc "x0153: bounded body read (byte ceiling, declared length, lying length, deadline)."
  use ExUnit.Case, async: false

  alias WorldWeb.VoiceReportBody

  setup do
    previous = Enum.map([:voice_report_max_body_bytes], &{&1, Application.fetch_env(:world, &1)})
    Application.put_env(:world, :voice_report_max_body_bytes, 1_024)

    on_exit(fn ->
      for {key, prev} <- previous do
        case prev do
          {:ok, v} -> Application.put_env(:world, key, v)
          :error -> Application.delete_env(:world, key)
        end
      end
    end)

    :ok
  end

  defp conn(body), do: Plug.Test.conn(:post, "/api/v1/moderation/voice_reports", body)

  test "a body within the limit is returned whole" do
    body = :binary.copy(<<7>>, 1_024)
    assert {:ok, ^body, _conn} = VoiceReportBody.read(conn(body))
  end

  test "a declared content-length above the limit is refused before any byte is read" do
    conn = conn(:binary.copy(<<1>>, 10)) |> Plug.Conn.put_req_header("content-length", "9999999")
    assert {:error, :voice_report_too_large} = VoiceReportBody.read(conn)
  end

  test "the actually received bytes are bounded even without / against content-length" do
    big = :binary.copy(<<1>>, 4 * 65_536)
    assert {:error, :voice_report_too_large} = VoiceReportBody.read(conn(big))

    lying = conn(big) |> Plug.Conn.put_req_header("content-length", "10")
    assert {:error, :voice_report_too_large} = VoiceReportBody.read(lying)
  end
end
