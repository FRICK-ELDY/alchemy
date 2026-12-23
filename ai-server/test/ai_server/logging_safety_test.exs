defmodule AiServer.LoggingSafetyTest do
  use ExUnit.Case, async: false

  import ExUnit.CaptureLog

  alias AiServer.Framing
  alias AiServer.Session

  defmodule CrashingBackend do
    @behaviour AiServer.Backend

    @impl true
    def explain(_input, opts) do
      case Keyword.get(opts, :mode) do
        :crash -> exit(:boom_for_log_test)
        :slow -> Process.sleep(500)
        _ -> {:ok, %{"candidate_id" => "missing_rigid_body", "mock" => true}}
      end
    end
  end

  test "canary identifier never appears in normal logs or failure logs" do
    canary_req = "CANARY-REQ-ID-999-DO-NOT-LOG"
    canary_field = "CANARY-FIELD-VALUE-999-DO-NOT-LOG"
    canary_raw = "CANARY-BROKEN-JSON-999-DO-NOT-LOG"

    log_output =
      capture_log(fn ->
        {:ok, worker_sup} = start_supervised(Task.Supervisor)
        test_pid = self()

        reply_fun = fn frame ->
          send(test_pid, {:frame, frame})
          :ok
        end

        # 1. 正常・拒否・壊れた入力・取消・期限超過
        {:ok, s1} =
          start_supervised(
            {Session,
             worker_supervisor: worker_sup,
             reply_fun: reply_fun,
             backend: CrashingBackend,
             backend_opts: [mode: :ok],
             timeout_ms: 1_000},
            id: :log_s1
          )

        {:ok, ok_frame} =
          %{
            "version" => 1,
            "request_id" => canary_req,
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
          |> JSON.encode!()
          |> Framing.encode()

        assert :ok = Session.feed_bytes(s1, ok_frame)
        assert_receive {:frame, _}, 500

        {:ok, reject_frame} =
          %{
            "version" => 1,
            "request_id" => canary_req,
            "kind" => "explain",
            "unknown_secret" => canary_field,
            "payload" => %{}
          }
          |> JSON.encode!()
          |> Framing.encode()

        assert :ok = Session.feed_bytes(s1, reject_frame)
        assert_receive {:frame, _}, 500

        {:ok, broken_frame} = Framing.encode("{broken:" <> canary_raw)
        assert :ok = Session.feed_bytes(s1, broken_frame)
        assert_receive {:frame, _}, 500

        # 2. ワーカー異常終了（障害ログ）
        {:ok, s2} =
          start_supervised(
            {Session,
             worker_supervisor: worker_sup,
             reply_fun: reply_fun,
             backend: CrashingBackend,
             backend_opts: [mode: :crash],
             timeout_ms: 1_000},
            id: :log_s2
          )

        assert :ok = Session.feed_bytes(s2, ok_frame)
        assert_receive {:frame, _}, 500

        # 3. 取消（cancel 経路）
        {:ok, s3} =
          start_supervised(
            {Session,
             worker_supervisor: worker_sup,
             reply_fun: reply_fun,
             backend: CrashingBackend,
             backend_opts: [mode: :slow],
             timeout_ms: 5_000},
            id: :log_s3
          )

        assert :ok = Session.feed_bytes(s3, ok_frame)

        {:ok, cancel_frame} =
          %{
            "version" => 1,
            "request_id" => canary_req <> "-cancel",
            "kind" => "cancel",
            "payload" => %{"target_request_id" => canary_req}
          }
          |> JSON.encode!()
          |> Framing.encode()

        assert :ok = Session.feed_bytes(s3, cancel_frame)
        assert_receive {:frame, _}, 500
        assert_receive {:frame, _}, 500

        # 4. 期限超過（障害ログ）
        {:ok, s4} =
          start_supervised(
            {Session,
             worker_supervisor: worker_sup,
             reply_fun: reply_fun,
             backend: CrashingBackend,
             backend_opts: [mode: :slow],
             timeout_ms: 30},
            id: :log_s4
          )

        assert :ok = Session.feed_bytes(s4, ok_frame)
        assert_receive {:frame, _}, 500

        # 5. フレーム境界破損による session_closed ログ
        assert {:error, :frame_too_large} =
                 Session.feed_bytes(s4, <<16_385::unsigned-big-integer-size(32)>> <> canary_raw)
      end)

    refute String.contains?(log_output, canary_req)
    refute String.contains?(log_output, canary_field)
    refute String.contains?(log_output, canary_raw)
  end
end
