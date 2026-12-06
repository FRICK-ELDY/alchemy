defmodule World.Release do
  @moduledoc """
  Release tasks (x0028): run Ecto migrations against the configured Repo.
  """

  alias World.Moderation.VoiceReports

  @app :world

  def migrate do
    load_app()

    for repo <- repos() do
      {:ok, _, _} = Ecto.Migrator.with_repo(repo, &Ecto.Migrator.run(&1, :up, all: true))
    end
  end

  @doc """
  x0153: operator export of a quarantined voice-report clip from a **release** (no `mix` there):

      bin/world rpc 'World.Release.voice_report_fetch("REPORT_ID", "operator-name", "/tmp/clip.bin")'

  Runs inside the live node. The access-audit row is written first (fail-closed); the clip goes
  to `out` (mode 0600, never overwritten) and is never returned or printed.
  """
  @spec voice_report_fetch(String.t(), String.t(), Path.t()) ::
          {:ok,
           %{clip_blake3: String.t(), integrity: atom() | String.t(), bytes: non_neg_integer()}}
          | {:error, term()}
  def voice_report_fetch(report_id, operator, out)
      when is_binary(report_id) and is_binary(operator) and is_binary(out) do
    with {:ok, bytes, view} <- VoiceReports.fetch_clip(report_id, operator),
         :ok <- File.write(out, bytes, [:binary, :exclusive]) do
      _ = File.chmod(out, 0o600)
      {:ok, %{clip_blake3: view.clip_blake3, integrity: view.integrity, bytes: byte_size(bytes)}}
    end
  end

  @doc """
  x0153: close a voice-report case after review (release counterpart of
  `mix world.voice_report.close`):

      bin/world rpc 'World.Release.voice_report_close("REPORT_ID", "operator-name")'
  """
  @spec voice_report_close(String.t(), String.t()) ::
          {:ok, :deleted | :pending_delete} | {:error, term()}
  def voice_report_close(report_id, operator) when is_binary(report_id) and is_binary(operator),
    do: VoiceReports.close(report_id, operator)

  defp repos, do: Application.fetch_env!(@app, :ecto_repos)

  defp load_app do
    Application.load(@app)
  end
end
