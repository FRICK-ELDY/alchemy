defmodule Mix.Tasks.World.Federation.PeerTest do
  @moduledoc """
  s-1115: `mix world.federation.peer` manages the ledger and never prints S2S tokens.
  """
  use World.DataCase, async: false

  alias Mix.Tasks.World.Federation.Peer, as: PeerTask
  alias World.Federation

  @op_id "33333333-3333-4333-8333-333333333333"
  @token_env "ALCHEMY_TEST_FED_OUTBOUND_TOKEN"
  @token "task-secret-outbound-token"

  setup do
    shell = Mix.shell()
    Mix.shell(Mix.Shell.Process)
    System.put_env(@token_env, @token)

    on_exit(fn ->
      Mix.shell(shell)
      System.delete_env(@token_env)
    end)

    :ok
  end

  test "upsert, list, suspend, resume, flags and delete update the ledger" do
    PeerTask.run([
      "upsert",
      "--operator-id",
      @op_id,
      "--display-name",
      "Mori Town",
      "--exhibit-endpoint",
      "https://world.mori.example/api/v1/federation/export/exhibits",
      "--entry-endpoint",
      "https://mori.example",
      "--outbound-token-env",
      @token_env,
      "--receive"
    ])

    assert_received {:mix_shell, :info, [upserted]}
    assert upserted =~ @op_id
    refute upserted =~ @token
    assert {:ok, %{receive_exhibits: true, outbound_token: @token}} = Federation.get_peer(@op_id)

    PeerTask.run(["list"])
    assert_received {:mix_shell, :info, [listed]}
    assert listed =~ "receive=true publish=false suspended=false"
    refute listed =~ @token

    PeerTask.run(["suspend", "--operator-id", @op_id])
    assert {:ok, %{suspended: true}} = Federation.get_peer(@op_id)

    PeerTask.run(["resume", "--operator-id", @op_id])
    assert {:ok, %{suspended: false}} = Federation.get_peer(@op_id)

    PeerTask.run(["flags", "--operator-id", @op_id, "--publish", "true"])
    assert {:ok, %{publish_exhibits: true}} = Federation.get_peer(@op_id)

    PeerTask.run(["delete", "--operator-id", @op_id])
    assert {:error, :not_found} = Federation.get_peer(@op_id)
  end

  test "an unknown subcommand raises the usage" do
    assert_raise Mix.Error, ~r/Usage/, fn -> PeerTask.run(["unknown"]) end
  end
end
