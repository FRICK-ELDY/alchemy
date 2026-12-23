defmodule AiServer.StdioTransport do
  @moduledoc """
  親子専用の標準入出力（fd 0 / fd 1）でバイナリフレームを中継するトランスポート。

  ## 保証する

  - 標準出力（stdout）には長さ付き JSON フレームバイト列のみを書き込む。
  - Logger の出力先を標準エラー出力（stderr）へ固定し、診断ログが stdout へ混入しないようにする。
  - 親プロセスの切断（stdin EOF）またはフレーム境界復元不能エラー時に、
    `AiServer.Session` を停止して実行中ワーカーを確実に回収し、ポートを閉じる。
  """

  alias AiServer.Session

  @doc """
  stdin/stdout ポートを開き、`AiServer.Session` と接続して EOF またはプロトコルエラーまで実行する。
  """
  @spec run(keyword()) :: :ok | {:error, atom()}
  def run(opts \\ []) when is_list(opts) do
    ensure_stderr_logger()

    port = Port.open({:fd, 0, 1}, [:binary, :stream, :eof])

    reply_fun = fn frame_bytes ->
      try do
        Port.command(port, frame_bytes)
        :ok
      rescue
        ArgumentError -> {:error, :port_closed}
      end
    end

    session_opts = Keyword.put(opts, :reply_fun, reply_fun)
    {:ok, session} = Session.start(session_opts)
    session_ref = Process.monitor(session)

    try do
      loop(port, session, session_ref)
    after
      Process.demonitor(session_ref, [:flush])
      stop_session_safely(session)
      close_port_safely(port)
    end
  end

  defp loop(port, session, session_ref) do
    receive do
      {^port, {:data, chunk}} ->
        case Session.feed_bytes(session, chunk) do
          :ok ->
            loop(port, session, session_ref)

          {:error, reason} ->
            {:error, reason}
        end

      {^port, :eof} ->
        case Session.eof(session) do
          :ok -> :ok
          {:error, reason} -> {:error, reason}
        end

      {:DOWN, ^session_ref, :process, ^session, _reason} ->
        {:error, :session_terminated}
    end
  end

  defp ensure_stderr_logger do
    _ = :logger.update_handler_config(:default, :config, %{type: :standard_error})
    :ok
  end

  defp stop_session_safely(session) do
    if Process.alive?(session) do
      try do
        GenServer.stop(session, :normal, 5_000)
      catch
        :exit, _ -> :ok
      end
    end

    :ok
  end

  defp close_port_safely(port) do
    if Port.info(port) != nil do
      try do
        Port.close(port)
      rescue
        ArgumentError -> :ok
      end
    end

    :ok
  end
end
