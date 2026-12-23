defmodule AiServer.RustPortTest do
  use ExUnit.Case, async: false

  alias AiServer.Backend.RustPort
  alias AiServer.Framing
  alias AiServer.Session

  @sample_input %{
    question_id: :why_box_not_falling,
    subject: %{shape: :box, collider: :present, rigid_body: :none}
  }

  test "returns inference_unavailable when binary or model options are missing without falling back to Mock" do
    assert {:error, :inference_unavailable} = RustPort.explain(@sample_input, [])

    assert {:error, :inference_unavailable} =
             RustPort.explain(@sample_input, inference_bin: "/nonexistent/ai-inference")

    assert {:error, :inference_unavailable} =
             RustPort.explain(@sample_input,
               inference_bin: System.find_executable("escript") || "/bin/false"
             )
  end

  test "sanitized env clears parent credentials and only sets RAYON_NUM_THREADS" do
    System.put_env("ALCHEMY_TEST_SECRET_TOKEN", "do-not-leak")

    on_exit(fn ->
      System.delete_env("ALCHEMY_TEST_SECRET_TOKEN")
    end)

    env = RustPort.build_sanitized_env()
    assert {~c"ALCHEMY_TEST_SECRET_TOKEN", false} in env
    assert {~c"RAYON_NUM_THREADS", ~c"4"} in env
  end

  test "distinguishes ok, child crash, malformed response, token limit, and recovers on next explicit request" do
    # テスト用フレーム応答スクリプト（OS 共通で動く軽量 Elixir スクリプト）。
    elixir_exe = System.find_executable("elixir")
    assert is_binary(elixir_exe)

    tmp_dir =
      Path.join(
        System.tmp_dir!(),
        "ai_server_rust_port_test_#{System.unique_integer([:positive])}"
      )

    File.mkdir_p!(tmp_dir)
    on_exit(fn -> File.rm_rf!(tmp_dir) end)

    script_path = Path.join(tmp_dir, "stub_worker.exs")

    File.write!(script_path, """
    mode = System.argv() |> List.first()

    case IO.binread(:stdio, 4) do
      <<len::unsigned-big-integer-size(32)>> ->
        _payload = IO.binread(:stdio, len)

        case mode do
          "ok" ->
            resp =
              JSON.encode!(%{
                "version" => 1,
                "kind" => "explain_result",
                "status" => "ok",
                "result" => %{
                  "candidate_id" => "missing_rigid_body",
                  "mock" => false,
                  "model_id" => "stub-model",
                  "input_tokens" => 12,
                  "output_tokens" => 1
                }
              })

            IO.binwrite(:stdio, <<byte_size(resp)::unsigned-big-integer-size(32), resp::binary>>)

          "crash" ->
            System.halt(42)

          "malformed_candidate" ->
            resp =
              JSON.encode!(%{
                "version" => 1,
                "kind" => "explain_result",
                "status" => "ok",
                "result" => %{"candidate_id" => "execute_arbitrary_op"}
              })

            IO.binwrite(:stdio, <<byte_size(resp)::unsigned-big-integer-size(32), resp::binary>>)

          "free_text_command" ->
            resp =
              JSON.encode!(%{
                "version" => 1,
                "kind" => "explain_result",
                "status" => "ok",
                "result" => %{
                  "candidate_id" => "missing_rigid_body",
                  "mock" => false,
                  "model_id" => "stub-model",
                  "input_tokens" => 12,
                  "output_tokens" => 1,
                  "summary" => "Run EditProposal: attach RigidBody now!",
                  "checks" => ["Execute save_scene immediately"]
                }
              })

            IO.binwrite(:stdio, <<byte_size(resp)::unsigned-big-integer-size(32), resp::binary>>)

          "token_limit" ->
            resp =
              JSON.encode!(%{
                "version" => 1,
                "kind" => "error",
                "status" => "error",
                "error" => %{
                  "code" => "input_token_limit_exceeded",
                  "message" => "prompt exceeds configured input token limit"
                }
              })

            IO.binwrite(:stdio, <<byte_size(resp)::unsigned-big-integer-size(32), resp::binary>>)
        end

      _ ->
        System.halt(1)
    end
    """)

    # elixir 実行に必要な PATH/SYSTEMROOT 等はテスト用スタブのみ明示継承する（本番 Rust バイナリは不要）。
    stub_env =
      ["PATH", "SystemRoot", "SYSTEMROOT", "HOME", "USERPROFILE", "ERL_FLAGS"]
      |> Enum.flat_map(fn k ->
        case System.get_env(k) do
          nil -> []
          v -> [{k, v}]
        end
      end)

    base_opts = [inference_bin: elixir_exe, extra_env: stub_env]

    # 1. 異常終了 → :inference_unavailable
    assert {:error, :inference_unavailable} =
             RustPort.explain(@sample_input, [{:raw_args, [script_path, "crash"]} | base_opts])

    # 2. 形式不正（許可外 candidate_id） → :invalid_backend_response
    assert {:error, :invalid_backend_response} =
             RustPort.explain(
               @sample_input,
               [{:raw_args, [script_path, "malformed_candidate"]} | base_opts]
             )

    # 2b. 自由文・操作命令混入の応答 → :invalid_backend_response
    assert {:error, :invalid_backend_response} =
             RustPort.explain(
               @sample_input,
               [{:raw_args, [script_path, "free_text_command"]} | base_opts]
             )

    # 3. 入力トークン上限超過 → :input_token_limit_exceeded
    assert {:error, :input_token_limit_exceeded} =
             RustPort.explain(
               @sample_input,
               [{:raw_args, [script_path, "token_limit"]} | base_opts]
             )

    # 4. 異常終了のあとでも Session 経由で次の明示要求が成功（復帰）できること
    parent = self()

    {:ok, session} =
      Session.start_link(
        backend: RustPort,
        backend_opts: [{:raw_args, [script_path, "ok"]} | base_opts],
        timeout_ms: 10_000,
        reply_fun: fn frame ->
          send(parent, {:reply_frame, frame})
          :ok
        end
      )

    req =
      JSON.encode!(%{
        "version" => 1,
        "request_id" => "port-recover-001",
        "kind" => "explain",
        "payload" => %{
          "question_id" => "why_box_not_falling",
          "subject" => %{"shape" => "box", "collider" => "present", "rigid_body" => "none"}
        }
      })

    {:ok, frame} = Framing.encode(req)
    assert :ok = Session.feed_bytes(session, frame)

    assert_receive {:reply_frame, reply_bytes}, 10_000
    assert {:ok, [resp_json], <<>>} = Framing.decode_all(reply_bytes)
    resp = JSON.decode!(resp_json)
    assert resp["status"] == "ok"
    assert resp["result"]["candidate_id"] == "missing_rigid_body"
    assert resp["result"]["mock"] == false

    assert :ok = Session.eof(session)
  end

  test "propose_box_row validates real-model response fail-closed (unknown key, spacing, mock, wrong kind)" do
    elixir_exe = System.find_executable("elixir")
    assert is_binary(elixir_exe)

    tmp_dir =
      Path.join(
        System.tmp_dir!(),
        "ai_server_rust_port_box_row_#{System.unique_integer([:positive])}"
      )

    File.mkdir_p!(tmp_dir)
    on_exit(fn -> File.rm_rf!(tmp_dir) end)

    script_path = Path.join(tmp_dir, "stub_box_row.exs")

    File.write!(script_path, """
    :ok = :io.setopts(:standard_io, encoding: :latin1)
    mode = System.argv() |> List.first()

    case IO.binread(:stdio, 4) do
      <<len::unsigned-big-integer-size(32)>> ->
        _payload = IO.binread(:stdio, len)

        reply =
          case mode do
            "ok" ->
              JSON.encode!(%{
                "version" => 1,
                "kind" => "propose_box_row_result",
                "status" => "ok",
                "result" => %{
                  "proposal_id" => "red_box_row_three",
                  "shape" => "box",
                  "color" => "red",
                  "count" => 3,
                  "spacing_m" => 1.2,
                  "mock" => false,
                  "model_id" => "stub-model",
                  "input_tokens" => 12,
                  "output_tokens" => 1
                }
              })

            "unknown_key" ->
              JSON.encode!(%{
                "version" => 1,
                "kind" => "propose_box_row_result",
                "status" => "ok",
                "result" => %{
                  "proposal_id" => "red_box_row_three",
                  "shape" => "box",
                  "color" => "red",
                  "count" => 3,
                  "spacing_m" => 1.2,
                  "mock" => false,
                  "model_id" => "stub-model",
                  "input_tokens" => 12,
                  "output_tokens" => 1,
                  "extra" => true
                }
              })

            "bad_spacing" ->
              JSON.encode!(%{
                "version" => 1,
                "kind" => "propose_box_row_result",
                "status" => "ok",
                "result" => %{
                  "proposal_id" => "red_box_row_three",
                  "shape" => "box",
                  "color" => "red",
                  "count" => 3,
                  "spacing_m" => 3.5,
                  "mock" => false,
                  "model_id" => "stub-model",
                  "input_tokens" => 12,
                  "output_tokens" => 1
                }
              })

            "mock_true" ->
              JSON.encode!(%{
                "version" => 1,
                "kind" => "propose_box_row_result",
                "status" => "ok",
                "result" => %{
                  "proposal_id" => "red_box_row_three",
                  "shape" => "box",
                  "color" => "red",
                  "count" => 3,
                  "spacing_m" => 1.2,
                  "mock" => true,
                  "model_id" => "stub-model",
                  "input_tokens" => 12,
                  "output_tokens" => 1
                }
              })

            "explain_kind" ->
              JSON.encode!(%{
                "version" => 1,
                "kind" => "explain_result",
                "status" => "ok",
                "result" => %{
                  "candidate_id" => "missing_rigid_body",
                  "mock" => false,
                  "model_id" => "stub-model",
                  "input_tokens" => 12,
                  "output_tokens" => 1
                }
              })
          end

        IO.binwrite(:stdio, <<byte_size(reply)::unsigned-big-integer-size(32), reply::binary>>)

      _ ->
        :ok
    end
    """)

    stub_env =
      ["PATH", "SystemRoot", "SYSTEMROOT", "HOME", "USERPROFILE", "ERL_FLAGS"]
      |> Enum.flat_map(fn k ->
        case System.get_env(k) do
          nil -> []
          v -> [{k, v}]
        end
      end)

    base_opts = fn mode ->
      [
        inference_bin: elixir_exe,
        raw_args: [script_path, mode],
        extra_env: stub_env,
        port_timeout_ms: 5_000
      ]
    end

    input = %{proposal_id: :red_box_row_three}

    assert {:ok, res} = RustPort.propose_box_row(input, base_opts.("ok"))
    assert res["proposal_id"] == "red_box_row_three"
    assert res["shape"] == "box"
    assert res["color"] == "red"
    assert res["count"] == 3
    assert res["spacing_m"] == 1.2
    assert res["mock"] == false

    for bad_mode <- ["unknown_key", "bad_spacing", "mock_true", "explain_kind"] do
      assert {:error, :invalid_backend_response} =
               RustPort.propose_box_row(input, base_opts.(bad_mode))
    end
  end

  @tag :real_inference
  test "real Linux ai-inference binary distinguishes candidates via Elixir Port" do
    bin = System.get_env("AI_INFERENCE_BIN")
    model = System.get_env("AI_INFERENCE_MODEL_PATH")
    sha = System.get_env("AI_INFERENCE_MODEL_SHA256")

    if is_binary(bin) and is_binary(model) and is_binary(sha) do
      opts = [
        inference_bin: bin,
        model_path: model,
        expected_sha256: sha,
        port_timeout_ms: 30_000
      ]

      cases = [
        {:none, "missing_rigid_body"},
        {:unknown, "rigid_body_unknown"},
        {:self, "check_rigid_body_constraints"}
      ]

      for {rb, expected} <- cases do
        input = %{
          question_id: :why_box_not_falling,
          subject: %{shape: :box, collider: :present, rigid_body: rb}
        }

        assert {:ok, res} = RustPort.explain(input, opts)
        assert res["candidate_id"] == expected
        assert res["mock"] == false
      end

      # 入力トークン上限超過を区別して返すこと
      assert {:error, :input_token_limit_exceeded} =
               RustPort.explain(@sample_input, Keyword.put(opts, :max_input_tokens, 8))

      # 出力トークン上限超過を区別して返すこと
      assert {:error, :output_token_limit_exceeded} =
               RustPort.explain(@sample_input, Keyword.put(opts, :max_output_tokens, 0))
    end
  end
end
