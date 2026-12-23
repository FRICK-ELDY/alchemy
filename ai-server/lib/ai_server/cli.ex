defmodule AiServer.CLI do
  @moduledoc """
  `ai-server` を任意起動するための CLI / escript エントリポイント。

  利用例:

      mix escript.build
      escript _build/dev/escript/ai_server

  対応オプション（検証用）:
  - `--backend mock|rust_port` — 推論バックエンド（既定: `mock`）
  - `--timeout-ms <正の整数>` — 推論実行期限（既定: 5000 ms）
  - `--max-frame-bytes <正の整数>` — 最大フレーム長（既定: 16384 バイト）
  - `--slow-delay-ms <0 以上の整数>` — Mock 遅延シナリオの待機時間（既定: 150 ms）
  - `--inference-bin <path>` — `rust_port` 時の独立 Rust 実行ファイルパス（必須）
  - `--model-path <path>` — `rust_port` 時の承認済み GGUF モデルパス（必須）
  - `--expected-sha256 <64-hex>` — `rust_port` 時の期待 SHA-256（必須）
  - `--max-model-bytes <正の整数>` — `rust_port` 時のモデルサイズ上限（任意）
  - `--max-input-tokens <0 以上の整数>` — `rust_port` 時の入力トークン上限（任意）
  - `--max-output-tokens <0 以上の整数>` — `rust_port` 時の出力トークン上限（任意）
  """

  alias AiServer.Backend.Mock
  alias AiServer.Backend.RustPort
  alias AiServer.StdioTransport

  @doc """
  escript / CLI のメイン関数。
  """
  @spec main([String.t()]) :: no_return()
  def main(args \\ []) do
    _ = :logger.update_handler_config(:default, :config, %{type: :standard_error})
    {:ok, _apps} = Application.ensure_all_started(:ai_server)

    case parse_args(args) do
      {:ok, transport_opts} ->
        case StdioTransport.run(transport_opts) do
          :ok -> System.halt(0)
          {:error, _reason} -> System.halt(1)
        end

      {:error, :invalid_args} ->
        IO.puts(:stderr, "invalid CLI arguments")
        System.halt(2)
    end
  end

  @doc false
  @spec parse_args([String.t()]) :: {:ok, keyword()} | {:error, :invalid_args}
  def parse_args(args) when is_list(args) do
    do_parse(args, [], [])
  end

  defp do_parse([], opts, backend_opts) do
    backend = Keyword.get(opts, :backend, Mock)

    with :ok <- validate_backend_config(backend, backend_opts) do
      final_opts =
        if backend_opts == [] do
          opts
        else
          Keyword.put(opts, :backend_opts, backend_opts)
        end

      {:ok, final_opts}
    end
  end

  defp do_parse(["--backend", "mock" | rest], opts, backend_opts) do
    do_parse(rest, Keyword.put(opts, :backend, Mock), backend_opts)
  end

  defp do_parse(["--backend", "rust_port" | rest], opts, backend_opts) do
    do_parse(rest, Keyword.put(opts, :backend, RustPort), backend_opts)
  end

  defp do_parse(["--timeout-ms", raw | rest], opts, backend_opts) do
    case parse_pos_int(raw) do
      {:ok, val} -> do_parse(rest, Keyword.put(opts, :timeout_ms, val), backend_opts)
      :error -> {:error, :invalid_args}
    end
  end

  defp do_parse(["--max-frame-bytes", raw | rest], opts, backend_opts) do
    case parse_pos_int(raw) do
      {:ok, val} -> do_parse(rest, Keyword.put(opts, :max_frame_bytes, val), backend_opts)
      :error -> {:error, :invalid_args}
    end
  end

  defp do_parse(["--slow-delay-ms", raw | rest], opts, backend_opts) do
    case parse_non_neg_int(raw) do
      {:ok, val} -> do_parse(rest, opts, Keyword.put(backend_opts, :slow_delay_ms, val))
      :error -> {:error, :invalid_args}
    end
  end

  defp do_parse(["--inference-bin", path | rest], opts, backend_opts)
       when is_binary(path) and byte_size(path) > 0 do
    do_parse(rest, opts, Keyword.put(backend_opts, :inference_bin, path))
  end

  defp do_parse(["--model-path", path | rest], opts, backend_opts)
       when is_binary(path) and byte_size(path) > 0 do
    do_parse(rest, opts, Keyword.put(backend_opts, :model_path, path))
  end

  defp do_parse(["--expected-sha256", sha | rest], opts, backend_opts) do
    if valid_sha256_hex?(sha) do
      do_parse(rest, opts, Keyword.put(backend_opts, :expected_sha256, sha))
    else
      {:error, :invalid_args}
    end
  end

  defp do_parse(["--max-model-bytes", raw | rest], opts, backend_opts) do
    case parse_pos_int(raw) do
      {:ok, val} -> do_parse(rest, opts, Keyword.put(backend_opts, :max_model_bytes, val))
      :error -> {:error, :invalid_args}
    end
  end

  defp do_parse(["--max-input-tokens", raw | rest], opts, backend_opts) do
    case parse_non_neg_int(raw) do
      {:ok, val} -> do_parse(rest, opts, Keyword.put(backend_opts, :max_input_tokens, val))
      :error -> {:error, :invalid_args}
    end
  end

  defp do_parse(["--max-output-tokens", raw | rest], opts, backend_opts) do
    case parse_non_neg_int(raw) do
      {:ok, val} -> do_parse(rest, opts, Keyword.put(backend_opts, :max_output_tokens, val))
      :error -> {:error, :invalid_args}
    end
  end

  defp do_parse(_unknown, _opts, _backend_opts) do
    {:error, :invalid_args}
  end

  defp validate_backend_config(RustPort, backend_opts) do
    has_bin = is_binary(Keyword.get(backend_opts, :inference_bin))
    has_model = is_binary(Keyword.get(backend_opts, :model_path))
    has_sha = is_binary(Keyword.get(backend_opts, :expected_sha256))

    if has_bin and has_model and has_sha do
      :ok
    else
      {:error, :invalid_args}
    end
  end

  defp validate_backend_config(_mock, _backend_opts), do: :ok

  defp valid_sha256_hex?(sha) when is_binary(sha) do
    byte_size(sha) == 64 and Regex.match?(~r/\A[0-9a-f]{64}\z/, sha)
  end

  defp valid_sha256_hex?(_), do: false

  defp parse_pos_int(raw) do
    case Integer.parse(raw) do
      {val, ""} when val > 0 -> {:ok, val}
      _ -> :error
    end
  end

  defp parse_non_neg_int(raw) do
    case Integer.parse(raw) do
      {val, ""} when val >= 0 -> {:ok, val}
      _ -> :error
    end
  end
end
