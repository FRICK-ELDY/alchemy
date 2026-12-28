defmodule Assets.DataCase do
  @moduledoc false
  use ExUnit.CaseTemplate

  alias Assets.CasTmp
  alias Assets.Repo
  alias Ecto.Adapters.SQL.Sandbox

  using opts do
    CasTmp.reject_async_cas!(opts)
    cas? = Keyword.get(opts, :cas, false)

    quote do
      alias Assets.Repo
      import Ecto
      import Ecto.Changeset
      import Ecto.Query
      import Assets.DataCase

      # x0086: CAS writers must isolate; forgetting cas: true leaves shared priv/cas_test dirty.
      if unquote(cas?) do
        @moduletag :tmp_dir
      end
    end
  end

  setup tags do
    pid = Sandbox.start_owner!(Repo, shared: not tags[:async])
    on_exit(fn -> Sandbox.stop_owner(pid) end)

    {:ok, CasTmp.install(tags)}
  end

  @doc """
  Rolls back everything the current test wrote and returns once its SQLite write lock is released.

  Call this before stopping `Assets.Repo`. An open sandbox transaction outlives the Repo, so its
  lock could otherwise fail the next test, which gets a connection from the new pool (#1198).
  Only for `async: false` tests. Relies on `pool_size: 1`: the checkout below has to wait until the
  test's connection has been rolled back and returned.
  """
  def rollback_sandbox! do
    Sandbox.mode(Repo, :manual)
    :ok = Sandbox.checkout(Repo)
    :ok = Sandbox.checkin(Repo)
  end
end
