defmodule Mix.Tasks.World.VoiceReport.Close do
  @shortdoc "Operator: close a voice-report case and delete its clip + metadata"

  @moduledoc """
  x0153: close a case (after review). Records an access-audit row, marks the case closed, then
  deletes the clip from the quarantine store and the row from `voice_reports`.

      mix world.voice_report.close REPORT_ID --operator NAME

  If the object delete fails the case stays `closed` and the periodic purge retries it
  (`pending_delete`). Reviewer identity is self-declared (see `world.voice_report.fetch`).
  """

  use Mix.Task

  alias Mix.Tasks.World.VoiceReport.Fetch
  alias World.Moderation.VoiceReports

  @impl Mix.Task
  def run(args) do
    {opts, rest, invalid} = OptionParser.parse(args, strict: [operator: :string])

    with [report_id] <- rest,
         [] <- invalid,
         operator when is_binary(operator) <- opts[:operator] do
      Fetch.boot()

      case VoiceReports.close(report_id, operator) do
        {:ok, :deleted} ->
          Mix.shell().info("closed and deleted: #{report_id}")

        {:ok, :pending_delete} ->
          Mix.shell().info("closed; clip delete deferred (will retry): #{report_id}")

        {:error, reason} ->
          Mix.raise("close refused: #{inspect(reason)}")
      end
    else
      _ -> Mix.raise("usage: mix world.voice_report.close REPORT_ID --operator NAME")
    end
  end
end
