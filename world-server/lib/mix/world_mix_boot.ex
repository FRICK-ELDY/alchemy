defmodule World.MixBoot do
  @moduledoc """
  Boot for operator Mix tasks that read / write `World.Repo` without starting the server
  (`world.voice_report.*`, `world.audit.issuances`, `world.federation.peer`).

  Guarantees: app config loaded; SQLite adapter and `Req` started; `World.Repo` running
  (reused if already started). Non-guarantees: Zenoh, HTTP endpoints, supervisors of the
  running server.
  """

  @spec boot() :: :ok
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
