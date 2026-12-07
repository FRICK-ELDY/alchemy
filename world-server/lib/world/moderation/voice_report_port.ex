defmodule World.Moderation.VoiceReportPort do
  @moduledoc """
  x0153: pooled Port to `voice-report-intake --serve` (`alchemy-protocol`; Erlang `{:packet, 4}`),
  `PartitionSupervisor`-backed like `World.ManifestSealHash.Worker` but **separate**: different
  binary, different trust surface (untrusted client bytes), different packet ceiling.

  Guarantees:

  - Bounded parse: the Port decodes with `decode_voice_report_clip_checked` (byte ceiling,
    allocation-free count pre-scan, post-decode limits) — no Protobuf / BLAKE3 Hex dependency.
  - At most `:voice_report_port_partitions` concurrent parses; each call has a hard timeout and
    a timed-out / crashed Port is closed and reopened lazily on the next call.
  - The Port is opened **lazily**: a missing binary never prevents boot (it only makes
    `intake/1` return `{:error, :unavailable}` → HTTP 503 for clip-bearing reports).
  - The request packet ceiling passed to the Port equals the configured body limit.

  Non-guarantees: signature verification / issuance attribution (OTP side), more parallelism
  than the partition count, cancellation of an in-flight parse after its caller timed out.
  """

  use GenServer

  require Logger

  alias World.Moderation.VoiceReportConfig

  @partitioner World.Moderation.VoiceReportPort.Partitioner
  @magic "VR1"

  @type reply ::
          {:ok, binary()}
          | {:error, :unavailable | :timeout | :bad_reply | {:rejected, String.t()}}

  @doc false
  def partitioner_name, do: @partitioner

  def start_link(opts \\ []) when is_list(opts), do: GenServer.start_link(__MODULE__, opts)

  @doc """
  Parse `body` (raw `VoiceReportClip`). `{:ok, reply}` is the binary for
  `World.Moderation.VoiceReportIntake.parse/1`; `{:error, {:rejected, code}}` is a stable Port
  rejection code (e.g. `"duplicate_seq"`).
  """
  @spec intake(binary()) :: reply()
  def intake(body) when is_binary(body) do
    key = :erlang.unique_integer([:positive])

    GenServer.call(
      {:via, PartitionSupervisor, {@partitioner, key}},
      {:intake, body},
      VoiceReportConfig.port_timeout_ms() + 1_000
    )
  catch
    :exit, {:noproc, _} -> {:error, :unavailable}
    :exit, {:timeout, _} -> {:error, :timeout}
  end

  @impl true
  def init(opts), do: {:ok, %{partition: Keyword.get(opts, :partition), port: nil}}

  @impl true
  def handle_call({:intake, body}, _from, state) do
    case ensure_port(state) do
      {:ok, state} -> run(state, body)
      {:error, reason} -> {:reply, {:error, reason}, state}
    end
  end

  @impl true
  def handle_info({port, {:exit_status, _}}, %{port: port} = state),
    do: {:noreply, %{state | port: nil}}

  def handle_info(_msg, state), do: {:noreply, state}

  @impl true
  def terminate(_reason, %{port: port}), do: close(port)

  defp run(%{port: port} = state, body) do
    true = Port.command(port, body)

    receive do
      {^port, {:data, @magic <> _ = reply}} ->
        {:reply, {:ok, reply}, state}

      {^port, {:data, "!" <> reason}} ->
        {:reply, {:error, {:rejected, rejection_code(reason)}}, state}

      {^port, {:data, _other}} ->
        {:reply, {:error, :bad_reply}, reopen(state)}

      {^port, {:exit_status, _status}} ->
        {:reply, {:error, :unavailable}, %{state | port: nil}}
    after
      VoiceReportConfig.port_timeout_ms() ->
        {:reply, {:error, :timeout}, reopen(state)}
    end
  rescue
    # `Port.command/2` raises when the Port already died between calls.
    ArgumentError -> {:reply, {:error, :unavailable}, reopen(state)}
  end

  # "code: detail" → "code"; only the stable code reaches HTTP.
  defp rejection_code(reason) do
    reason |> String.split(":", parts: 2) |> hd() |> String.trim()
  end

  defp ensure_port(%{port: port} = state) when is_port(port) do
    if Port.info(port) == nil, do: open(%{state | port: nil}), else: {:ok, state}
  end

  defp ensure_port(state), do: open(state)

  defp open(state) do
    case resolve_executable() do
      nil ->
        {:error, :unavailable}

      path ->
        port =
          Port.open({:spawn_executable, String.to_charlist(path)}, [
            :binary,
            :exit_status,
            :use_stdio,
            :hide,
            {:packet, 4},
            {:args, ["--serve"]},
            {:env,
             [
               {~c"VOICE_REPORT_INTAKE_MAX_LEN",
                String.to_charlist(Integer.to_string(VoiceReportConfig.max_body_bytes()))}
             ]}
          ])

        {:ok, %{state | port: port}}
    end
  rescue
    e in ErlangError ->
      Logger.error("voice-report-intake open failed: #{Exception.message(e)}")
      {:error, :unavailable}
  end

  defp reopen(%{port: port} = state) do
    close(port)
    %{state | port: nil}
  end

  defp close(port) when is_port(port) do
    if Port.info(port) != nil do
      try do
        Port.close(port)
      rescue
        _ -> :ok
      end
    end

    :ok
  end

  defp close(_), do: :ok

  defp resolve_executable do
    case configured_path() do
      path when is_binary(path) ->
        if File.exists?(path), do: Path.expand(path), else: System.find_executable(path)

      _ ->
        nil
    end
  end

  defp configured_path do
    configured =
      case Application.get_env(:world, :voice_report_intake_bin) do
        path when is_binary(path) and path != "" -> path
        _ -> nil
      end

    configured ||
      System.get_env("VOICE_REPORT_INTAKE_BIN") ||
      protocol_bin() ||
      System.find_executable("voice-report-intake")
  end

  # Prefer the in-tree / CARGO_TARGET_DIR build over PATH (same reasoning as the seal Port).
  defp protocol_bin do
    exe =
      case :os.type() do
        {:win32, _} -> "voice-report-intake.exe"
        _ -> "voice-report-intake"
      end

    cargo_target = System.get_env("CARGO_TARGET_DIR")
    cwd = File.cwd!()

    [
      cargo_target && Path.join([cargo_target, "debug", exe]),
      cargo_target && Path.join([cargo_target, "release", exe]),
      Path.expand("../protocol/target/debug/#{exe}", cwd),
      Path.expand("../protocol/target/release/#{exe}", cwd),
      Path.expand("protocol/target/debug/#{exe}", cwd)
    ]
    |> Enum.reject(&is_nil/1)
    |> Enum.find(&File.exists?/1)
  end
end
