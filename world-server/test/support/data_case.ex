defmodule World.DataCase do
  @moduledoc """
  Setup for tests that touch World.Repo (x0028 SQLite sandbox).
  """

  use ExUnit.CaseTemplate

  alias Ecto.Adapters.SQL.Sandbox
  alias World.Repo

  using do
    quote do
      alias World.Repo

      import Ecto
      import Ecto.Changeset
      import Ecto.Query
      import World.DataCase
    end
  end

  setup tags do
    setup_sandbox(tags)
    :ok
  end

  def setup_sandbox(tags) do
    pid = Sandbox.start_owner!(Repo, shared: not tags[:async])
    on_exit(fn -> Sandbox.stop_owner(pid) end)
  end

  @doc """
  Rolls back everything the current test wrote and returns once its SQLite write lock is released.

  Call this before stopping `World.Repo`. An open sandbox transaction outlives the Repo, so its
  lock could otherwise fail the next test, which gets a connection from the new pool (#1196).
  Only for `async: false` tests. Relies on `pool_size: 1`: the checkout below has to wait until the
  test's connection has been rolled back and returned.
  """
  def rollback_sandbox! do
    Sandbox.mode(Repo, :manual)
    :ok = Sandbox.checkout(Repo)
    :ok = Sandbox.checkin(Repo)
  end
end
