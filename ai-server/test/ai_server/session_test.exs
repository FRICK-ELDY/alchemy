defmodule AiServer.SessionTest do
  use ExUnit.Case, async: true

  alias AiServer.Framing
  alias AiServer.Session

  defmodule ControlledBackend do
    @behaviour AiServer.Backend

    @impl true
    def explain(_input, opts) do
      if notify = Keyword.get(opts, :notify_pid) do
        send(notify, {:worker_started, self()})
      end

      case Keyword.get(opts, :mode, :ok) do
        :ok ->
          {:ok, %{"candidate_id" => "missing_rigid_body", "mock" => true}}

        :block ->
          receive do
            :unblock -> {:ok, %{"candidate_id" => "late_result", "mock" => true}}
          end

        :crash_raise ->
          raise "simulated worker exception"

        :unexpected_return ->
          :invalid_backend_return

        :crash_once_then_ok ->
          counter = Keyword.fetch!(opts, :counter)

          if :atomics.add_get(counter, 1, 1) == 1 do
            exit(:first_attempt_crash)
          else
            {:ok, %{"candidate_id" => "recovered_ok", "mock" => true}}
          end
      end
    end
  end

  defp start_session(opts \\ []) do
    test_pid = self()
    {:ok, worker_sup} = start_supervised(Task.Supervisor)

    reply_fun = fn frame_bytes ->
      send(test_pid, {:reply_frame, frame_bytes})
      :ok
    end

    session_opts =
      opts
      |> Keyword.put_new(:worker_supervisor, worker_sup)
      |> Keyword.put(:reply_fun, reply_fun)

    {:ok, session} = start_supervised({Session, session_opts})
    {session, worker_sup}
  end

  defp send_json(session, map) do
    {:ok, frame} = map |> JSON.encode!() |> Framing.encode()
    Session.feed_bytes(session, frame)
  end

  defp receive_response(timeout \\ 1_000) do
    assert_receive {:reply_frame, frame_bytes}, timeout
    {:ok, [payload], <<>>} = Framing.decode_all(frame_bytes)
    JSON.decode!(payload)
  end

  defp explain_map(req_id, question_id \\ "why_box_not_falling") do
    %{
      "version" => 1,
      "request_id" => req_id,
      "kind" => "explain",
      "payload" => %{
        "question_id" => question_id,
        "subject" => %{
          "shape" => "box",
          "collider" => "present",
          "rigid_body" => "none"
        }
      }
    }
  end

  defp pad_valid_json(map, target_bytes) do
    base = JSON.encode!(map)
    pad = target_bytes - byte_size(base)
    assert pad >= 0
    base <> String.duplicate(" ", pad)
  end

  test "returns single response with matching request_id" do
    {session, _sup} = start_session()
    assert :ok = send_json(session, explain_map("req-match-1"))

    resp = receive_response()
    assert resp["version"] == 1
    assert resp["request_id"] == "req-match-1"
    assert resp["kind"] == "explain_result"
    assert resp["status"] == "ok"
    assert resp["result"]["candidate_id"] == "missing_rigid_body"

    refute_receive {:reply_frame, _}, 50
  end

  test "verifies frame length boundaries max-1, max, and closes session on max+1" do
    {session, _sup} = start_session()
    max = Framing.default_max_frame_bytes()

    below_json = pad_valid_json(explain_map("req-below"), max - 1)
    {:ok, frame_below} = Framing.encode(below_json)
    assert :ok = Session.feed_bytes(session, frame_below)
    assert receive_response()["request_id"] == "req-below"

    exact_json = pad_valid_json(explain_map("req-exact"), max)
    {:ok, frame_exact} = Framing.encode(exact_json)
    assert :ok = Session.feed_bytes(session, frame_exact)
    assert receive_response()["request_id"] == "req-exact"

    oversize_header = <<max + 1::unsigned-big-integer-size(32)>>
    assert {:error, :frame_too_large} = Session.feed_bytes(session, oversize_header)

    # セッション閉鎖後は追加入力を受け付けない
    assert {:error, :session_closed} = send_json(session, explain_map("req-after-close"))
  end

  test "rejects concurrent explain with busy without queueing" do
    {session, worker_sup} =
      start_session(
        backend: ControlledBackend,
        backend_opts: [mode: :block, notify_pid: self()],
        timeout_ms: 5_000
      )

    assert :ok = send_json(session, explain_map("req-1"))
    assert_receive {:worker_started, worker_pid}, 500

    assert :ok = send_json(session, explain_map("req-2"))
    busy_resp = receive_response()
    assert busy_resp["request_id"] == "req-2"
    assert busy_resp["status"] == "error"
    assert busy_resp["error"]["code"] == "busy"

    # 1 件目が完了しても 2 件目は自動実行されない
    send(worker_pid, :unblock)
    ok_resp = receive_response()
    assert ok_resp["request_id"] == "req-1"
    assert ok_resp["status"] == "ok"

    refute_receive {:reply_frame, _}, 100
    assert Task.Supervisor.children(worker_sup) == []
  end

  test "cancels in-flight request without duplicate reply or leaked worker" do
    {session, worker_sup} =
      start_session(
        backend: ControlledBackend,
        backend_opts: [mode: :block, notify_pid: self()],
        timeout_ms: 5_000
      )

    assert :ok = send_json(session, explain_map("req-cancel-target"))
    assert_receive {:worker_started, worker_pid}, 500
    worker_mon = Process.monitor(worker_pid)

    assert :ok =
             send_json(session, %{
               "version" => 1,
               "request_id" => "cmd-cancel-1",
               "kind" => "cancel",
               "payload" => %{"target_request_id" => "req-cancel-target"}
             })

    first = receive_response()
    second = receive_response()

    assert first["request_id"] == "req-cancel-target"
    assert first["error"]["code"] == "cancelled"

    assert second["request_id"] == "cmd-cancel-1"
    assert second["kind"] == "cancel_result"
    assert second["result"]["cancelled"] == true

    assert_receive {:DOWN, ^worker_mon, :process, ^worker_pid, _reason}, 500
    assert Task.Supervisor.children(worker_sup) == []
    refute Session.in_flight?(session)
    refute_receive {:reply_frame, _}, 100
  end

  test "handles timeout, kills worker, and avoids duplicate replies" do
    {session, worker_sup} =
      start_session(
        backend: ControlledBackend,
        backend_opts: [mode: :block, notify_pid: self()],
        timeout_ms: 60
      )

    assert :ok = send_json(session, explain_map("req-timeout"))
    assert_receive {:worker_started, worker_pid}, 500
    worker_mon = Process.monitor(worker_pid)

    resp = receive_response(500)
    assert resp["request_id"] == "req-timeout"
    assert resp["status"] == "error"
    assert resp["error"]["code"] == "timeout"

    assert_receive {:DOWN, ^worker_mon, :process, ^worker_pid, _reason}, 500
    assert Task.Supervisor.children(worker_sup) == []
    refute Session.in_flight?(session)
    refute_receive {:reply_frame, _}, 100
  end

  test "handles worker crash without auto-retry and processes next explicit request" do
    counter = :atomics.new(1, [])

    {session, worker_sup} =
      start_session(
        backend: ControlledBackend,
        backend_opts: [mode: :crash_once_then_ok, counter: counter],
        timeout_ms: 1_000
      )

    assert :ok = send_json(session, explain_map("req-crash-1"))
    crash_resp = receive_response()
    assert crash_resp["request_id"] == "req-crash-1"
    assert crash_resp["status"] == "error"
    assert crash_resp["error"]["code"] == "worker_crashed"

    # 自動再送されないこと
    refute_receive {:reply_frame, _}, 100
    assert :atomics.get(counter, 1) == 1
    assert Task.Supervisor.children(worker_sup) == []

    # 障害後に明示した次の要求は正常処理できること
    assert :ok = send_json(session, explain_map("req-after-crash-2"))
    ok_resp = receive_response()
    assert ok_resp["request_id"] == "req-after-crash-2"
    assert ok_resp["status"] == "ok"
    assert ok_resp["result"]["candidate_id"] == "recovered_ok"
    assert :atomics.get(counter, 1) == 2
  end

  test "terminates in-flight worker cleanly on parent EOF" do
    {session, worker_sup} =
      start_session(
        backend: ControlledBackend,
        backend_opts: [mode: :block, notify_pid: self()],
        timeout_ms: 5_000
      )

    assert :ok = send_json(session, explain_map("req-eof"))
    assert_receive {:worker_started, worker_pid}, 500
    worker_mon = Process.monitor(worker_pid)

    assert :ok = Session.eof(session)
    assert_receive {:DOWN, ^worker_mon, :process, ^worker_pid, _reason}, 500
    assert Task.Supervisor.children(worker_sup) == []
    refute Session.in_flight?(session)
    # 閉鎖済みセッションへの再度の eof 通知は冪等
    assert :ok = Session.eof(session)
  end

  test "reports truncated_frame on EOF with incomplete frame and stays closed" do
    {session, _worker_sup} = start_session()
    assert :ok = Session.feed_bytes(session, <<0, 0, 0, 10, "part">>)
    assert {:error, :truncated_frame} = Session.eof(session)
    assert {:error, :session_closed} = send_json(session, explain_map("req-after-trunc"))
  end

  test "handles unexpected backend return value without crashing Session" do
    {session, _worker_sup} =
      start_session(
        backend: ControlledBackend,
        backend_opts: [mode: :unexpected_return],
        timeout_ms: 1_000
      )

    assert :ok = send_json(session, explain_map("req-bad-return"))
    resp = receive_response()
    assert resp["request_id"] == "req-bad-return"
    assert resp["status"] == "error"
    assert resp["error"]["code"] == "worker_crashed"
    assert Process.alive?(session)
  end

  test "handles worker raise exception without crashing Session or leaking workers" do
    {session, worker_sup} =
      start_session(
        backend: ControlledBackend,
        backend_opts: [mode: :crash_raise],
        timeout_ms: 1_000
      )

    assert :ok = send_json(session, explain_map("req-raise"))
    resp = receive_response()
    assert resp["request_id"] == "req-raise"
    assert resp["status"] == "error"
    assert resp["error"]["code"] == "worker_crashed"
    assert Process.alive?(session)
    assert Task.Supervisor.children(worker_sup) == []
  end
end
