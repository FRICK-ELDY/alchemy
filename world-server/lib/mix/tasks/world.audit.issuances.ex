defmodule Mix.Tasks.World.Audit.Issuances do
  @shortdoc "Operator: list Room Token issuance rows for one session key (attribution fields only)"

  @moduledoc """
  x0154: read `connection_audit_logs` from inside the deployment (no HTTP route exists).

      mix world.audit.issuances --user=SUB --room=ROOM_ID --spk=SESSION_PUB_SPK --epoch=N

  Pass values as `--switch=value`: a base64url session key may start with `-`, and
  `--spk -abc…` would parse `-abc…` as another switch.

  Prints one JSON object per matching row (oldest first) with the attribution fields of
  `World.Audit.ConnectionAuditLog.list_issuances_for_key/4` only — IP, port, certificate
  fingerprint and rating are never printed. Exits non-zero on a storage error; an empty result
  prints nothing and succeeds.

  Non-guarantees: who may run this task (an operational control, like
  `world.voice_report.fetch`); that an issuance means the user joined or spoke.
  """

  use Mix.Task

  alias World.Audit.ConnectionAuditLog

  @switches [user: :string, room: :string, spk: :string, epoch: :integer]

  @impl Mix.Task
  def run(args) do
    {opts, rest, invalid} = OptionParser.parse(args, strict: @switches)

    with [] <- rest,
         [] <- invalid,
         user when is_binary(user) and user != "" <- opts[:user],
         room when is_binary(room) and room != "" <- opts[:room],
         spk when is_binary(spk) and spk != "" <- opts[:spk],
         epoch when is_integer(epoch) and epoch >= 0 <- opts[:epoch] do
      World.MixBoot.boot()
      list(user, room, spk, epoch)
    else
      _ ->
        Mix.raise(
          "usage: mix world.audit.issuances --user=SUB --room=ROOM_ID --spk=SESSION_PUB_SPK --epoch=N"
        )
    end
  end

  defp list(user, room, spk, epoch) do
    case ConnectionAuditLog.list_issuances_for_key(user, room, spk, epoch) do
      {:ok, rows} -> Enum.each(rows, &Mix.shell().info(Jason.encode!(&1)))
      {:error, reason} -> Mix.raise("audit lookup failed: #{inspect(reason)}")
    end
  end
end
