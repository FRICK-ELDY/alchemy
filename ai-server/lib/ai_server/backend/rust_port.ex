defmodule AiServer.Backend.RustPort do
  @moduledoc """
  Elixir `Port` 経由で独立した Rust 推論バイナリ（`ai-inference`）を起動・通信するバックエンド。

  ## 保証する

  - 実推論を BEAM VM に組み込まず、明示指定された単体実行ファイルのみを起動する（自動探索なし）。
  - 親子間は 4 バイト big-endian 長さ付き UTF-8 JSON フレーム（既定最大 16 KiB）のみで通信する。
  - 親プロセスの環境変数（資格情報・トークン等）を既定で子プロセスへ引き渡さない。
  - 応答のトップレベル・`result` フィールド・`mock == false`・許可 `candidate_id` を fail-closed で検証する。
  - タイムアウト・取消・異常終了時に Port と OS 子プロセスを確実に回収し、自動再送や Mock への自動切替を行わない。

  ## 保証しない

  - 実行時モデルダウンロード、外部 API へのフォールバック、GPU 推論。
  """

  @behaviour AiServer.Backend

  alias AiServer.Framing
  alias AiServer.Protocol

  @allowed_candidates MapSet.new([
                        "missing_rigid_body",
                        "rigid_body_unknown",
                        "check_rigid_body_constraints"
                      ])

  @allowed_summaries MapSet.new([
                       "No active RigidBody was observed on the box or its parent.",
                       "RigidBody state could not be confirmed from the provided observation.",
                       "An active RigidBody was observed; check kinematic or gravity constraints."
                     ])

  @allowed_checks MapSet.new([
                    "Inspect whether a RigidBody component is attached to this box.",
                    "Confirm whether RigidBody is enabled on the box or an ancestor slot.",
                    "Verify that the RigidBody is not kinematic or locked on the vertical axis.",
                    "Collider is present; check if it rests on another surface.",
                    "No Collider was observed; attach one if contact is expected.",
                    "Collider state is unknown; inspect Collider settings locally."
                  ])

  @allowed_ok_top_keys MapSet.new(["version", "kind", "status", "result"])
  @allowed_err_top_keys MapSet.new(["version", "kind", "status", "error"])
  @allowed_result_keys MapSet.new([
                         "candidate_id",
                         "mock",
                         "model_id",
                         "input_tokens",
                         "output_tokens",
                         "summary",
                         "checks"
                       ])
  @allowed_box_row_result_keys MapSet.new([
                                 "proposal_id",
                                 "shape",
                                 "color",
                                 "count",
                                 "spacing_m",
                                 "mock",
                                 "model_id",
                                 "input_tokens",
                                 "output_tokens"
                               ])
  @min_box_row_spacing_m 0.60
  @max_box_row_spacing_m 2.50

  @default_port_timeout_ms 30_000
  @default_rayon_threads "4"

  @doc """
  正規化済み `explain` 入力を独立した Rust プロセスへ送信し、検証済み応答マップを返す。
  """
  @impl true
  @spec explain(Protocol.explain_input(), keyword()) :: {:ok, map()} | {:error, atom()}
  def explain(%{question_id: :why_box_not_falling, subject: subject}, opts) when is_list(opts) do
    max_frame_bytes = Keyword.get(opts, :max_frame_bytes, Framing.default_max_frame_bytes())
    timeout_ms = Keyword.get(opts, :port_timeout_ms, @default_port_timeout_ms)

    with {:ok, bin_path} <- fetch_executable_path(opts),
         {:ok, args} <- build_args(opts),
         {:ok, req_frame} <- encode_explain_frame(:why_box_not_falling, subject, max_frame_bytes) do
      run_port_request(bin_path, args, req_frame, :explain, max_frame_bytes, timeout_ms, opts)
    end
  end

  def explain(%{question_id: _unsupported}, _opts) do
    {:error, :invalid_request}
  end

  @doc """
  正規化済み `propose_box_row` 入力を独立した Rust プロセスへ送信し、検証済み配置案マップを返す（s-1002）。
  """
  @impl true
  @spec propose_box_row(Protocol.propose_box_row_input(), keyword()) ::
          {:ok, map()} | {:error, atom()}
  def propose_box_row(%{proposal_id: :red_box_row_three}, opts) when is_list(opts) do
    max_frame_bytes = Keyword.get(opts, :max_frame_bytes, Framing.default_max_frame_bytes())
    timeout_ms = Keyword.get(opts, :port_timeout_ms, @default_port_timeout_ms)

    with {:ok, bin_path} <- fetch_executable_path(opts),
         {:ok, args} <- build_args(opts),
         {:ok, req_frame} <-
           encode_propose_box_row_frame(:red_box_row_three, max_frame_bytes) do
      run_port_request(
        bin_path,
        args,
        req_frame,
        :propose_box_row,
        max_frame_bytes,
        timeout_ms,
        opts
      )
    end
  end

  def propose_box_row(%{proposal_id: _unsupported}, _opts) do
    {:error, :invalid_request}
  end

  @doc false
  @spec build_sanitized_env(keyword()) :: [{charlist(), charlist() | false}]
  def build_sanitized_env(opts \\ []) do
    threads = Keyword.get(opts, :rayon_threads, @default_rayon_threads)
    extra_pairs = Keyword.get(opts, :extra_env, [])

    override_keys =
      extra_pairs
      |> Enum.map(fn {k, _v} -> k end)
      |> MapSet.new()
      |> MapSet.put("RAYON_NUM_THREADS")

    cleared =
      System.get_env()
      |> Map.keys()
      |> Enum.reject(fn key -> MapSet.member?(override_keys, key) end)
      |> Enum.map(fn key -> {String.to_charlist(key), false} end)

    extra =
      Enum.map(extra_pairs, fn {k, v} -> {String.to_charlist(k), String.to_charlist(v)} end)

    cleared ++ [{~c"RAYON_NUM_THREADS", String.to_charlist(threads)} | extra]
  end

  defp fetch_executable_path(opts) do
    case Keyword.get(opts, :inference_bin) do
      path when is_binary(path) and byte_size(path) > 0 ->
        if File.regular?(path) do
          {:ok, path}
        else
          {:error, :inference_unavailable}
        end

      _ ->
        {:error, :inference_unavailable}
    end
  end

  defp build_args(opts) do
    case Keyword.get(opts, :raw_args) do
      raw when is_list(raw) ->
        {:ok, raw}

      nil ->
        with {:ok, model_path} <- require_non_empty_string(opts, :model_path),
             {:ok, sha256} <- require_non_empty_string(opts, :expected_sha256) do
          base = ["--model-path", model_path, "--expected-sha256", sha256]

          optional =
            []
            |> maybe_add_int_arg("--max-model-bytes", Keyword.get(opts, :max_model_bytes))
            |> maybe_add_int_arg("--max-frame-bytes", Keyword.get(opts, :max_frame_bytes))
            |> maybe_add_int_arg("--max-input-tokens", Keyword.get(opts, :max_input_tokens))
            |> maybe_add_int_arg("--max-output-tokens", Keyword.get(opts, :max_output_tokens))

          {:ok, base ++ optional}
        end
    end
  end

  defp require_non_empty_string(opts, key) do
    case Keyword.get(opts, key) do
      val when is_binary(val) and byte_size(val) > 0 -> {:ok, val}
      _ -> {:error, :inference_unavailable}
    end
  end

  defp maybe_add_int_arg(acc, _flag, nil), do: acc

  defp maybe_add_int_arg(acc, flag, val) when is_integer(val) do
    acc ++ [flag, Integer.to_string(val)]
  end

  defp encode_explain_frame(question_id, subject, max_frame_bytes) do
    payload =
      JSON.encode!(%{
        "version" => Protocol.version(),
        "kind" => "explain",
        "payload" => %{
          "question_id" => Atom.to_string(question_id),
          "subject" => %{
            "shape" => Atom.to_string(subject.shape),
            "collider" => Atom.to_string(subject.collider),
            "rigid_body" => Atom.to_string(subject.rigid_body)
          }
        }
      })

    case Framing.encode(payload, max_frame_bytes) do
      {:ok, frame} -> {:ok, frame}
      {:error, _reason} -> {:error, :invalid_request}
    end
  end

  defp encode_propose_box_row_frame(proposal_id, max_frame_bytes) do
    payload =
      JSON.encode!(%{
        "version" => Protocol.version(),
        "kind" => "propose_box_row",
        "payload" => %{
          "proposal_id" => Atom.to_string(proposal_id)
        }
      })

    case Framing.encode(payload, max_frame_bytes) do
      {:ok, frame} -> {:ok, frame}
      {:error, _reason} -> {:error, :invalid_request}
    end
  end

  defp run_port_request(
         bin_path,
         args,
         req_frame,
         expected_kind,
         max_frame_bytes,
         timeout_ms,
         opts
       ) do
    # 親（Task.Supervisor.terminate_child）からの :shutdown を捕捉し、OS 子プロセスを確実に回収する。
    prev_trap = Process.flag(:trap_exit, true)

    port_opts = [
      :binary,
      :stream,
      :eof,
      :exit_status,
      {:args, args},
      {:env, build_sanitized_env(opts)}
    ]

    try do
      port = Port.open({:spawn_executable, bin_path}, port_opts)
      os_pid = extract_os_pid(port)
      deadline_ms = System.monotonic_time(:millisecond) + timeout_ms

      try do
        true = Port.command(port, req_frame)
        recv_response(port, <<>>, expected_kind, max_frame_bytes, deadline_ms)
      after
        safe_close_and_reap(port, os_pid)
      end
    rescue
      _ -> {:error, :inference_unavailable}
    catch
      _, _ -> {:error, :inference_unavailable}
    after
      Process.flag(:trap_exit, prev_trap)
    end
  end

  defp recv_response(port, buffer, expected_kind, max_frame_bytes, deadline_ms) do
    case Framing.decode_all(buffer, max_frame_bytes) do
      {:ok, [payload | _], _rest} ->
        decode_backend_response(payload, expected_kind)

      {:ok, [], rest} ->
        remaining_ms = max(0, deadline_ms - System.monotonic_time(:millisecond))

        receive do
          {^port, {:data, chunk}} ->
            recv_response(port, rest <> chunk, expected_kind, max_frame_bytes, deadline_ms)

          {^port, :eof} ->
            {:error, :inference_unavailable}

          {^port, {:exit_status, _status}} ->
            {:error, :inference_unavailable}

          {:EXIT, ^port, _reason} ->
            {:error, :inference_unavailable}

          {:EXIT, from, _reason} when is_pid(from) ->
            {:error, :cancelled}
        after
          remaining_ms ->
            {:error, :timeout}
        end

      {:error, _frame_err} ->
        {:error, :invalid_backend_response}
    end
  end

  defp decode_backend_response(payload, expected_kind) do
    with true <- String.valid?(payload),
         {:ok, decoded} when is_map(decoded) <- JSON.decode(payload) do
      validate_backend_map(decoded, expected_kind)
    else
      _ -> {:error, :invalid_backend_response}
    end
  end

  defp validate_backend_map(
         %{
           "version" => 1,
           "kind" => "explain_result",
           "status" => "ok",
           "result" => result
         } = top,
         :explain
       )
       when is_map(result) do
    with :ok <- check_known_keys(top, @allowed_ok_top_keys),
         :ok <- check_known_keys(result, @allowed_result_keys),
         {:ok, validated} <- validate_result_fields(result) do
      {:ok, validated}
    else
      _ -> {:error, :invalid_backend_response}
    end
  end

  defp validate_backend_map(
         %{
           "version" => 1,
           "kind" => "propose_box_row_result",
           "status" => "ok",
           "result" => result
         } = top,
         :propose_box_row
       )
       when is_map(result) do
    with :ok <- check_known_keys(top, @allowed_ok_top_keys),
         :ok <- check_known_keys(result, @allowed_box_row_result_keys),
         {:ok, validated} <- validate_box_row_result_fields(result) do
      {:ok, validated}
    else
      _ -> {:error, :invalid_backend_response}
    end
  end

  defp validate_backend_map(
         %{
           "version" => 1,
           "kind" => "error",
           "status" => "error",
           "error" => %{"code" => code}
         } = top,
         _expected_kind
       )
       when is_binary(code) do
    case check_known_keys(top, @allowed_err_top_keys) do
      :ok -> {:error, map_wire_error_code(code)}
      :error -> {:error, :invalid_backend_response}
    end
  end

  defp validate_backend_map(_other, _expected_kind) do
    {:error, :invalid_backend_response}
  end

  defp check_known_keys(map, allowed) do
    if Enum.all?(Map.keys(map), &MapSet.member?(allowed, &1)), do: :ok, else: :error
  end

  defp validate_result_fields(
         %{
           "candidate_id" => cand,
           "mock" => false,
           "model_id" => model_id,
           "input_tokens" => in_tok,
           "output_tokens" => out_tok
         } = result
       )
       when is_binary(cand) and is_binary(model_id) and byte_size(model_id) > 0 and
              byte_size(model_id) <= 128 and is_integer(in_tok) and in_tok >= 0 and
              is_integer(out_tok) and out_tok >= 0 do
    with true <- MapSet.member?(@allowed_candidates, cand),
         true <- Protocol.valid_request_id?(model_id),
         :ok <- validate_optional_allowed_string(result, "summary", @allowed_summaries),
         :ok <- validate_optional_allowed_string_list(result, "checks", @allowed_checks) do
      {:ok, result}
    else
      _ -> :error
    end
  end

  defp validate_result_fields(_other), do: :error

  defp validate_box_row_result_fields(
         %{
           "proposal_id" => "red_box_row_three",
           "shape" => "box",
           "color" => "red",
           "count" => 3,
           "spacing_m" => spacing_m,
           "mock" => false,
           "model_id" => model_id,
           "input_tokens" => in_tok,
           "output_tokens" => out_tok
         } = result
       )
       when is_number(spacing_m) and spacing_m >= @min_box_row_spacing_m and
              spacing_m <= @max_box_row_spacing_m and is_binary(model_id) and
              byte_size(model_id) > 0 and byte_size(model_id) <= 128 and is_integer(in_tok) and
              in_tok >= 0 and is_integer(out_tok) and out_tok >= 0 do
    if Protocol.valid_request_id?(model_id) do
      {:ok, result}
    else
      :error
    end
  end

  defp validate_box_row_result_fields(_other), do: :error

  defp validate_optional_allowed_string(map, key, allowed_set) do
    case Map.fetch(map, key) do
      :error -> :ok
      {:ok, v} when is_binary(v) -> if(MapSet.member?(allowed_set, v), do: :ok, else: :error)
      _ -> :error
    end
  end

  defp validate_optional_allowed_string_list(map, key, allowed_set) do
    case Map.fetch(map, key) do
      :error ->
        :ok

      {:ok, list} when is_list(list) ->
        if Enum.all?(list, &(is_binary(&1) and MapSet.member?(allowed_set, &1))) do
          :ok
        else
          :error
        end

      _ ->
        :error
    end
  end

  defp map_wire_error_code("input_token_limit_exceeded"), do: :input_token_limit_exceeded
  defp map_wire_error_code("output_token_limit_exceeded"), do: :output_token_limit_exceeded
  defp map_wire_error_code("invalid_request"), do: :invalid_request
  defp map_wire_error_code("inference_failed"), do: :inference_unavailable
  defp map_wire_error_code(_other), do: :invalid_backend_response

  defp extract_os_pid(port) do
    case Port.info(port, :os_pid) do
      {:os_pid, pid} when is_integer(pid) -> pid
      _ -> nil
    end
  end

  defp safe_close_and_reap(port, os_pid) do
    if Port.info(port) != nil do
      Port.close(port)
      if is_integer(os_pid), do: reap_os_process(os_pid)
    end

    receive do
      {:EXIT, ^port, _reason} -> :ok
    after
      0 -> :ok
    end

    :ok
  catch
    _, _ -> :ok
  end

  defp reap_os_process(os_pid) do
    case :os.type() do
      {:unix, _} ->
        _ = System.cmd("kill", ["-9", Integer.to_string(os_pid)], stderr_to_stdout: true)
        :ok

      {:win32, _} ->
        _ =
          System.cmd("taskkill", ["/PID", Integer.to_string(os_pid), "/F"],
            stderr_to_stdout: true
          )

        :ok
    end
  rescue
    _ -> :ok
  end
end
