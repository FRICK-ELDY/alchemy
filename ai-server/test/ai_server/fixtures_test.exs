defmodule AiServer.FixturesTest do
  use ExUnit.Case, async: true

  alias AiServer.Framing
  alias AiServer.Session

  @fixtures_path Path.expand("../../testdata/fixtures.json", __DIR__)

  setup do
    fixtures = @fixtures_path |> File.read!() |> JSON.decode!()
    {:ok, fixtures: fixtures}
  end

  defp start_mock_session(slow_delay_ms) do
    test_pid = self()
    {:ok, worker_sup} = start_supervised(Task.Supervisor)

    {:ok, session} =
      start_supervised(
        {Session,
         worker_supervisor: worker_sup,
         backend_opts: [slow_delay_ms: slow_delay_ms],
         timeout_ms: 2_000,
         reply_fun: fn frame ->
           send(test_pid, {:reply_frame, frame})
           :ok
         end}
      )

    session
  end

  defp send_map(session, map) do
    {:ok, frame} = map |> JSON.encode!() |> Framing.encode()
    assert :ok = Session.feed_bytes(session, frame)
  end

  defp recv_map(timeout \\ 1_000) do
    assert_receive {:reply_frame, frame}, timeout
    {:ok, [payload], <<>>} = Framing.decode_all(frame)
    JSON.decode!(payload)
  end

  test "normal_explain fixture matches Mock output exactly", %{fixtures: fixtures} do
    session = start_mock_session(50)
    %{"request" => req, "expected_response" => expected} = fixtures["cases"]["normal_explain"]

    send_map(session, req)
    assert recv_map() == expected
  end

  test "slow_explain fixture matches Mock output exactly", %{fixtures: fixtures} do
    session = start_mock_session(40)
    %{"request" => req, "expected_response" => expected} = fixtures["cases"]["slow_explain"]

    send_map(session, req)
    assert recv_map() == expected
  end

  test "cancel_in_flight fixture cancels slow explain cleanly", %{fixtures: fixtures} do
    session = start_mock_session(1_000)

    %{
      "explain_request" => explain_req,
      "cancel_request" => cancel_req,
      "expected_explain_error" => expected_err,
      "expected_cancel_response" => expected_cancel
    } = fixtures["cases"]["cancel_in_flight"]

    send_map(session, explain_req)
    assert Session.in_flight?(session)

    send_map(session, cancel_req)
    assert recv_map() == expected_err
    assert recv_map() == expected_cancel
    refute_receive {:reply_frame, _}, 100
  end

  test "reject_cases fixtures return expected error codes", %{fixtures: fixtures} do
    session = start_mock_session(50)

    for %{"request" => req, "expected_error_code" => expected_code} <-
          fixtures["cases"]["reject_cases"] do
      send_map(session, req)
      resp = recv_map()
      assert resp["status"] == "error"
      assert resp["error"]["code"] == expected_code
      assert resp["request_id"] == req["request_id"]
    end
  end
end
