defmodule AiServer.StdioE2eTest do
  use ExUnit.Case, async: false

  alias AiServer.Framing

  @escript_path Path.expand("../../_build/test/escript/ai_server", __DIR__)

  setup_all do
    Mix.Task.reenable("escript.build")
    Mix.Task.run("escript.build")
    assert File.exists?(@escript_path)
    {:ok, escript_exe: System.find_executable("escript")}
  end

  defp spawn_ai_server(escript_exe, extra_args \\ []) do
    Port.open(
      {:spawn_executable, escript_exe},
      [
        :binary,
        :stream,
        :eof,
        :exit_status,
        args: [@escript_path | extra_args]
      ]
    )
  end

  defp recv_one_frame(port, acc \\ <<>>, timeout \\ 5_000) do
    case Framing.decode_all(acc) do
      {:ok, [payload | _], _rest} ->
        {:ok, JSON.decode!(payload)}

      {:ok, [], rest} ->
        receive do
          {^port, {:data, chunk}} ->
            recv_one_frame(port, rest <> chunk, timeout)

          {^port, :eof} ->
            {:error, {:eof, rest}}

          {^port, {:exit_status, status}} ->
            {:error, {:exit_status, status, rest}}
        after
          timeout -> {:error, {:timeout, rest}}
        end

      {:error, reason} ->
        {:error, {:framing_error, reason, acc}}
    end
  end

  test "stdio process returns framed response with matching request_id and no stdout log pollution",
       %{escript_exe: escript_exe} do
    port = spawn_ai_server(escript_exe)

    req = %{
      "version" => 1,
      "request_id" => "e2e-req-001",
      "kind" => "explain",
      "payload" => %{
        "question_id" => "why_box_not_falling",
        "subject" => %{
          "shape" => "box",
          "collider" => "present",
          "rigid_body" => "none"
        }
      }
    }

    {:ok, frame} = req |> JSON.encode!() |> Framing.encode()
    Port.command(port, frame)

    # stdout からの全データが純粋にフレームとして復号できること（診断ログ混入なし）
    assert {:ok, resp} = recv_one_frame(port)
    assert resp["version"] == 1
    assert resp["request_id"] == "e2e-req-001"
    assert resp["kind"] == "explain_result"
    assert resp["status"] == "ok"
    assert resp["result"]["candidate_id"] == "missing_rigid_body"

    # 応答後のログ出力等でも stdout に余剰バイトが混入しないこと
    refute_receive {^port, {:data, _extra}}, 150

    Port.close(port)
  end

  test "stdio process closes connection and exits non-zero on unrecoverable frame headers",
       %{escript_exe: escript_exe} do
    # 16 KiB + 1 の不正長さヘッダ → 境界復元不能として接続を閉じる
    port_oversize = spawn_ai_server(escript_exe)
    Port.command(port_oversize, <<16_385::unsigned-big-integer-size(32)>>)
    assert_receive {^port_oversize, {:exit_status, 1}}, 5_000

    # 長さ 0 の不正ヘッダ → 境界復元不能として接続を閉じる
    port_zero = spawn_ai_server(escript_exe)
    Port.command(port_zero, <<0::unsigned-big-integer-size(32)>>)
    assert_receive {^port_zero, {:exit_status, 1}}, 5_000
  end

  test "stdio process exits cleanly when parent closes pipe during slow in-flight work",
       %{escript_exe: escript_exe} do
    port = spawn_ai_server(escript_exe, ["--slow-delay-ms", "10000", "--timeout-ms", "15000"])
    os_pid = Port.info(port)[:os_pid]
    assert is_integer(os_pid)

    req = %{
      "version" => 1,
      "request_id" => "e2e-slow-eof-001",
      "kind" => "explain",
      "payload" => %{
        "question_id" => "slow_mock_explain",
        "subject" => %{
          "shape" => "box",
          "collider" => "present",
          "rigid_body" => "none"
        }
      }
    }

    {:ok, frame} = req |> JSON.encode!() |> Framing.encode()
    Port.command(port, frame)
    Process.sleep(100)

    # 親がパイプを閉じる（ポートクローズ）→ 子プロセスが速やかに終了すること
    Port.close(port)
    assert wait_for_os_pid_exit(os_pid, 3_000)
  end

  defp wait_for_os_pid_exit(os_pid, timeout_ms) do
    deadline = System.monotonic_time(:millisecond) + timeout_ms
    do_wait_exit(os_pid, deadline)
  end

  defp do_wait_exit(os_pid, deadline) do
    if os_pid_alive?(os_pid) do
      if System.monotonic_time(:millisecond) >= deadline do
        false
      else
        Process.sleep(50)
        do_wait_exit(os_pid, deadline)
      end
    else
      true
    end
  end

  defp os_pid_alive?(os_pid) do
    case :os.type() do
      {:win32, _} ->
        {out, 0} = System.cmd("tasklist", ["/FI", "PID eq #{os_pid}", "/NH"])
        String.contains?(out, Integer.to_string(os_pid))

      {:unix, _} ->
        case System.cmd("kill", ["-0", Integer.to_string(os_pid)], stderr_to_stdout: true) do
          {_, 0} -> true
          _ -> false
        end
    end
  end
end
