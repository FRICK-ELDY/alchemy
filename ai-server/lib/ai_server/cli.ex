defmodule AiServer.CLI do
  @moduledoc """
  `ai-server` を任意起動するための CLI / escript エントリポイント。

  利用例:

      mix escript.build
      escript _build/dev/escript/ai_server

  対応オプション（検証用）:
  - `--timeout-ms <正の整数>` — 推論実行期限（既定: 5000 ms）
  - `--max-frame-bytes <正の整数>` — 最大フレーム長（既定: 16384 バイト）
  - `--slow-delay-ms <0 以上の整数>` — Mock 遅延シナリオの待機時間（既定: 150 ms）
  """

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
    final_opts =
      if backend_opts == [] do
        opts
      else
        Keyword.put(opts, :backend_opts, backend_opts)
      end

    {:ok, final_opts}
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

  defp do_parse(_unknown, _opts, _backend_opts) do
    {:error, :invalid_args}
  end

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
