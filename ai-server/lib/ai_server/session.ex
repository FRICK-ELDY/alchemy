defmodule AiServer.Session do
  @moduledoc """
  入力受付ループと推論仕事実行を分離・調停する GenServer。

  ## 保証する

  - フレームの蓄積・境界検査（`AiServer.Framing`）とメッセージ検証（`AiServer.Protocol`）を
    ワーカー実行から分離し、推論処理中でも `cancel` を即座に受け付ける。
  - 同時実行数は 1 件・待ち行列なしとし、実行中の追加 `explain` は即座に `busy` で拒否する。
  - `explain` 要求 1 件につき応答は厳密に 1 回のみ（`explain_result` または `error`）。
    取消・期限超過・ワーカー異常終了・遅延完了のいずれでも二重応答や自動再送を行わない。
  - 取消・期限超過・プロトコル境界破損・親切断（EOF）・Session 終了時に
    実行中ワーカーを確実に停止・回収し、子プロセスを残留させない。
  - ワーカーへは正規化済み入力のみを渡し、`request_id` や生ペイロードを渡さない。
  """

  use GenServer

  alias AiServer.Backend.Mock
  alias AiServer.Framing
  alias AiServer.Protocol
  alias AiServer.TelemetryLog

  @default_timeout_ms 5_000

  defstruct [
    :backend,
    :backend_opts,
    :timeout_ms,
    :max_frame_bytes,
    :reply_fun,
    :worker_supervisor,
    buffer: <<>>,
    in_flight: nil,
    closed: false
  ]

  @type option ::
          {:backend, module()}
          | {:backend_opts, keyword()}
          | {:timeout_ms, pos_integer()}
          | {:max_frame_bytes, pos_integer()}
          | {:reply_fun, (binary() -> :ok | {:error, term()})}
          | {:worker_supervisor, GenServer.server()}
          | {:name, GenServer.name()}

  @doc """
  セッション調停 GenServer をリンク付きで起動する。
  """
  @spec start_link([option()]) :: GenServer.on_start()
  def start_link(opts) when is_list(opts) do
    {gen_opts, session_opts} = Keyword.split(opts, [:name])
    GenServer.start_link(__MODULE__, session_opts, gen_opts)
  end

  @doc """
  セッション調停 GenServer を非リンクで起動する（呼び出し元が `Process.monitor/1` で監視する用途）。
  """
  @spec start([option()]) :: GenServer.on_start()
  def start(opts) when is_list(opts) do
    {gen_opts, session_opts} = Keyword.split(opts, [:name])
    GenServer.start(__MODULE__, session_opts, gen_opts)
  end

  @doc """
  親から受信したバイト列を投入する。

  フレーム境界を復元できないエラー（長さ 0・上限超過）が発生した場合は
  実行中ワーカーを回収してセッションを閉じ、`{:error, reason}` を返す。
  """
  @spec feed_bytes(GenServer.server(), binary()) :: :ok | {:error, atom()}
  def feed_bytes(server, chunk) when is_binary(chunk) do
    GenServer.call(server, {:feed_bytes, chunk}, :infinity)
  end

  @doc """
  親からの入力ストリーム切断（EOF）を通知し、実行中ワーカーを回収してセッションを閉じる。
  """
  @spec eof(GenServer.server()) :: :ok | {:error, :truncated_frame}
  def eof(server) do
    GenServer.call(server, :eof, :infinity)
  end

  @doc """
  現在実行中の推論仕事があるかを返す（テスト・監視用）。
  """
  @spec in_flight?(GenServer.server()) :: boolean()
  def in_flight?(server) do
    GenServer.call(server, :in_flight?)
  end

  @impl true
  def init(opts) do
    reply_fun = Keyword.fetch!(opts, :reply_fun)

    state = %__MODULE__{
      backend: Keyword.get(opts, :backend, Mock),
      backend_opts: Keyword.get(opts, :backend_opts, []),
      timeout_ms: Keyword.get(opts, :timeout_ms, @default_timeout_ms),
      max_frame_bytes: Keyword.get(opts, :max_frame_bytes, Framing.default_max_frame_bytes()),
      reply_fun: reply_fun,
      worker_supervisor: Keyword.get(opts, :worker_supervisor, AiServer.WorkerSupervisor)
    }

    {:ok, state}
  end

  @impl true
  def handle_call({:feed_bytes, _chunk}, _from, %__MODULE__{closed: true} = state) do
    {:reply, {:error, :session_closed}, state}
  end

  def handle_call({:feed_bytes, chunk}, _from, state) do
    combined = state.buffer <> chunk

    case Framing.decode_all(combined, state.max_frame_bytes) do
      {:ok, frames, rest} ->
        next_state =
          Enum.reduce(frames, %{state | buffer: rest}, fn frame, acc ->
            handle_frame(frame, acc)
          end)

        {:reply, :ok, next_state}

      {:error, reason} ->
        next_state = close_session(state, reason)
        {:reply, {:error, reason}, next_state}
    end
  end

  def handle_call(:eof, _from, %__MODULE__{closed: true} = state) do
    {:reply, :ok, state}
  end

  def handle_call(:eof, _from, state) do
    eof_result = Framing.eof_check(state.buffer)

    reason =
      case eof_result do
        :ok -> :eof
        {:error, err} -> err
      end

    next_state = close_session(state, reason)
    {:reply, eof_result, next_state}
  end

  def handle_call(:in_flight?, _from, state) do
    {:reply, state.in_flight != nil, state}
  end

  @impl true
  def handle_info(
        {:worker_result, work_ref, outcome},
        %__MODULE__{in_flight: %{work_ref: work_ref} = job} = state
      ) do
    duration_ms = elapsed_ms(job.started_at_ms)
    cleanup_job_handles(job)
    next_state = %{state | in_flight: nil}

    case outcome do
      {:ok, result} when is_map(result) ->
        encoded =
          case job.kind do
            :explain -> Protocol.encode_explain_ok(job.request_id, result)
            :propose_box_row -> Protocol.encode_propose_box_row_ok(job.request_id, result)
          end

        send_payload(next_state, encoded)

        TelemetryLog.log_event(:explain_completed,
          kind: job.kind,
          status: :ok,
          duration_ms: duration_ms,
          in_flight_count: 0
        )

      {:error, reason} ->
        code = map_backend_error(reason)
        send_payload(next_state, Protocol.encode_error(job.request_id, code))

        TelemetryLog.log_event(:explain_failed,
          level: :warning,
          kind: job.kind,
          status: :error,
          error_code: code,
          duration_ms: duration_ms,
          in_flight_count: 0
        )

      _unexpected ->
        send_payload(next_state, Protocol.encode_error(job.request_id, :worker_crashed))

        TelemetryLog.log_event(:explain_failed,
          level: :error,
          kind: job.kind,
          status: :error,
          error_code: :worker_crashed,
          duration_ms: duration_ms,
          in_flight_count: 0
        )
    end

    {:noreply, next_state}
  end

  # 取消・期限超過などで既に完了済みの遅着結果は破棄し、二重応答しない。
  def handle_info({:worker_result, _stale_ref, _outcome}, state) do
    {:noreply, state}
  end

  def handle_info(
        {:worker_timeout, work_ref},
        %__MODULE__{in_flight: %{work_ref: work_ref} = job} = state
      ) do
    duration_ms = elapsed_ms(job.started_at_ms)
    terminate_job(state.worker_supervisor, job)
    next_state = %{state | in_flight: nil}

    send_payload(next_state, Protocol.encode_error(job.request_id, :timeout))

    TelemetryLog.log_event(:explain_timeout,
      level: :warning,
      kind: :explain,
      status: :error,
      error_code: :timeout,
      duration_ms: duration_ms,
      in_flight_count: 0
    )

    {:noreply, next_state}
  end

  def handle_info({:worker_timeout, _stale_ref}, state) do
    {:noreply, state}
  end

  def handle_info(
        {:DOWN, monitor_ref, :process, _pid, _reason},
        %__MODULE__{in_flight: %{monitor_ref: monitor_ref} = job} = state
      ) do
    duration_ms = elapsed_ms(job.started_at_ms)
    cancel_timer(job.timer_ref)
    next_state = %{state | in_flight: nil}

    send_payload(next_state, Protocol.encode_error(job.request_id, :worker_crashed))

    TelemetryLog.log_event(:worker_crashed,
      level: :error,
      kind: :explain,
      status: :error,
      error_code: :worker_crashed,
      duration_ms: duration_ms,
      in_flight_count: 0
    )

    {:noreply, next_state}
  end

  def handle_info({:DOWN, _stale_ref, :process, _pid, _reason}, state) do
    {:noreply, state}
  end

  def handle_info(_other, state) do
    {:noreply, state}
  end

  @impl true
  def terminate(_reason, state) do
    if state.in_flight != nil do
      terminate_job(state.worker_supervisor, state.in_flight)
    end

    :ok
  end

  defp handle_frame(frame_payload, state) do
    case Protocol.decode_request(frame_payload) do
      {:ok, {:explain, req_id, input}} ->
        handle_work(:explain, req_id, input, state)

      {:ok, {:propose_box_row, req_id, input}} ->
        handle_work(:propose_box_row, req_id, input, state)

      {:ok, {:cancel, req_id, target_req_id}} ->
        handle_cancel(req_id, target_req_id, state)

      {:error, code, safe_req_id} ->
        send_payload(state, Protocol.encode_error(safe_req_id, code))

        TelemetryLog.log_event(:request_rejected,
          level: :warning,
          status: :error,
          error_code: code,
          in_flight_count: in_flight_count(state)
        )

        state
    end
  end

  defp handle_work(kind, req_id, _input, %__MODULE__{in_flight: job} = state) when job != nil do
    send_payload(state, Protocol.encode_error(req_id, :busy))

    TelemetryLog.log_event(:request_rejected,
      level: :warning,
      kind: kind,
      status: :error,
      error_code: :busy,
      in_flight_count: 1
    )

    state
  end

  defp handle_work(kind, req_id, input, state) do
    session_pid = self()
    work_ref = make_ref()
    backend = state.backend

    backend_opts =
      state.backend_opts
      |> Keyword.put_new(:max_frame_bytes, state.max_frame_bytes)
      |> Keyword.put_new(:port_timeout_ms, state.timeout_ms)

    started_at_ms = System.monotonic_time(:millisecond)

    worker_fun = fn ->
      outcome =
        case kind do
          :explain ->
            backend.explain(input, backend_opts)

          :propose_box_row ->
            if function_exported?(backend, :propose_box_row, 2) do
              backend.propose_box_row(input, backend_opts)
            else
              {:error, :inference_unavailable}
            end
        end

      send(session_pid, {:worker_result, work_ref, outcome})
    end

    case Task.Supervisor.start_child(state.worker_supervisor, worker_fun, restart: :temporary) do
      {:ok, pid} ->
        monitor_ref = Process.monitor(pid)
        timer_ref = Process.send_after(session_pid, {:worker_timeout, work_ref}, state.timeout_ms)

        job = %{
          kind: kind,
          request_id: req_id,
          work_ref: work_ref,
          pid: pid,
          monitor_ref: monitor_ref,
          timer_ref: timer_ref,
          started_at_ms: started_at_ms
        }

        TelemetryLog.log_event(:explain_started,
          kind: kind,
          status: :ok,
          in_flight_count: 1
        )

        %{state | in_flight: job}

      {:error, _reason} ->
        send_payload(state, Protocol.encode_error(req_id, :worker_crashed))

        TelemetryLog.log_event(:worker_start_failed,
          level: :error,
          kind: kind,
          status: :error,
          error_code: :worker_crashed,
          in_flight_count: 0
        )

        state
    end
  end

  defp handle_cancel(
         req_id,
         target_req_id,
         %__MODULE__{in_flight: %{request_id: target_req_id} = job} = state
       ) do
    duration_ms = elapsed_ms(job.started_at_ms)
    terminate_job(state.worker_supervisor, job)
    next_state = %{state | in_flight: nil}

    send_payload(next_state, Protocol.encode_error(target_req_id, :cancelled))
    send_payload(next_state, Protocol.encode_cancel_ok(req_id, target_req_id, true))

    TelemetryLog.log_event(:explain_cancelled,
      kind: :cancel,
      status: :ok,
      error_code: :cancelled,
      duration_ms: duration_ms,
      in_flight_count: 0
    )

    next_state
  end

  defp handle_cancel(req_id, target_req_id, state) do
    send_payload(state, Protocol.encode_cancel_ok(req_id, target_req_id, false))

    TelemetryLog.log_event(:cancel_noop,
      kind: :cancel,
      status: :ok,
      in_flight_count: in_flight_count(state)
    )

    state
  end

  defp close_session(state, reason) do
    if state.in_flight != nil do
      terminate_job(state.worker_supervisor, state.in_flight)
    end

    TelemetryLog.log_event(:session_closed,
      level: if(reason == :eof, do: :info, else: :warning),
      status: if(reason == :eof, do: :ok, else: :error),
      error_code: if(reason == :eof, do: nil, else: reason),
      in_flight_count: 0
    )

    %{state | in_flight: nil, buffer: <<>>, closed: true}
  end

  defp terminate_job(worker_supervisor, job) do
    cleanup_job_handles(job)
    _ = Task.Supervisor.terminate_child(worker_supervisor, job.pid)

    if Process.alive?(job.pid) do
      Process.exit(job.pid, :kill)
    end

    :ok
  end

  defp cleanup_job_handles(job) do
    cancel_timer(job.timer_ref)
    Process.demonitor(job.monitor_ref, [:flush])
    :ok
  end

  defp cancel_timer(timer_ref) do
    _ = Process.cancel_timer(timer_ref, async: false, info: false)
    :ok
  end

  defp send_payload(state, json_payload) do
    case Framing.encode(json_payload, state.max_frame_bytes) do
      {:ok, frame_bytes} ->
        _ = state.reply_fun.(frame_bytes)
        :ok

      {:error, reason} ->
        TelemetryLog.log_event(:encode_response_failed,
          level: :error,
          status: :error,
          error_code: reason,
          in_flight_count: in_flight_count(state)
        )

        :ok
    end
  end

  defp elapsed_ms(started_at_ms) do
    max(0, System.monotonic_time(:millisecond) - started_at_ms)
  end

  defp in_flight_count(%__MODULE__{in_flight: nil}), do: 0
  defp in_flight_count(%__MODULE__{in_flight: _}), do: 1

  defp map_backend_error(:timeout), do: :timeout
  defp map_backend_error(:inference_unavailable), do: :inference_unavailable
  defp map_backend_error(:input_token_limit_exceeded), do: :input_token_limit_exceeded
  defp map_backend_error(:output_token_limit_exceeded), do: :output_token_limit_exceeded
  defp map_backend_error(:invalid_backend_response), do: :invalid_backend_response
  defp map_backend_error(:invalid_request), do: :invalid_request
  defp map_backend_error(_other), do: :worker_crashed
end
