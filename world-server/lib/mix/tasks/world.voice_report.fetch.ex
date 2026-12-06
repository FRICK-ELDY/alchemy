defmodule Mix.Tasks.World.VoiceReport.Fetch do
  @shortdoc "Operator: export a quarantined voice-report clip (writes an access-audit row)"

  @moduledoc """
  x0153: the **only** way to read a stored voice-report clip (no HTTP route exists).

      mix world.voice_report.fetch REPORT_ID --operator NAME --out PATH

  Every call first records `(operator, report_id, time)` in `voice_report_access_logs`; if that
  write fails nothing is read. The clip bytes go to `--out` (never printed; an existing file is
  not overwritten). Reviewer identity (`--operator`) is self-declared here — separation of duty
  (who may run this task, who holds R2 read credentials) is an operational control, see
  `trust-boundary.md`.
  """

  use Mix.Task

  alias World.Moderation.VoiceReports

  @switches [operator: :string, out: :string]

  @impl Mix.Task
  def run(args) do
    {opts, rest, invalid} = OptionParser.parse(args, strict: @switches)

    with [report_id] <- rest,
         [] <- invalid,
         operator when is_binary(operator) <- opts[:operator],
         out when is_binary(out) <- opts[:out] do
      boot()
      fetch(report_id, operator, out)
    else
      _ -> Mix.raise("usage: mix world.voice_report.fetch REPORT_ID --operator NAME --out PATH")
    end
  end

  defp fetch(report_id, operator, out) do
    case VoiceReports.fetch_clip(report_id, operator) do
      {:ok, bytes, view} ->
        case File.write(out, bytes, [:binary, :exclusive]) do
          :ok ->
            _ = File.chmod(out, 0o600)

            Mix.shell().info(
              "clip written: #{out} (#{byte_size(bytes)} bytes, clip_blake3=#{view.clip_blake3}, integrity=#{view.integrity})"
            )

          {:error, reason} ->
            Mix.raise("cannot write #{out}: #{inspect(reason)} (access was recorded)")
        end

      {:error, reason} ->
        Mix.raise("fetch refused: #{inspect(reason)}")
    end
  end

  @doc false
  def boot do
    Mix.Task.run("app.config")
    {:ok, _} = Application.ensure_all_started(:ecto_sqlite3)
    {:ok, _} = Application.ensure_all_started(:req)

    case World.Repo.start_link(pool_size: 2) do
      {:ok, _} -> :ok
      {:error, {:already_started, _}} -> :ok
    end
  end
end
