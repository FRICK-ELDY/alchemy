defmodule Mix.Tasks.World.Federation.Peer do
  @shortdoc "Manage explicit federation peer ledger entries (s-1115)"
  @moduledoc """
  Operator CLI for managing `federation_peers` (s-1115).

  Subcommands:
    * `mix world.federation.peer list`
    * `mix world.federation.peer upsert --operator-id UUID --display-name NAME --exhibit-endpoint URL --entry-endpoint URL [--[no-]receive] [--[no-]publish] [--suspended] [--outbound-token-env VAR] [--inbound-token-env VAR]`
    * `mix world.federation.peer suspend --operator-id UUID`
    * `mix world.federation.peer resume --operator-id UUID`
    * `mix world.federation.peer flags --operator-id UUID [--receive true|false] [--publish true|false] [--suspended true|false] [--allow-external-assets true|false]`
    * `mix world.federation.peer delete --operator-id UUID`

  `upsert` changes only the flags given on the command line; omitted flags keep their value
  (`false` for a new peer). It never resumes a suspended peer: use `resume` or
  `flags --suspended false` (s-1186).

  Peers listed in `WORLD_FEDERATION_PEERS_JSON` are seeded again at every `world-server` start, and
  also when its federation fetcher is restarted after a crash:
    * `delete` must be paired with removing the peer from that variable, otherwise the peer is
      registered again as a new one with the configured flags.
    * For an existing peer, only flags that stop it (`"suspended": true`,
      `"receive_exhibits": false`, ...) are applied. A peer resumed here is therefore stopped
      again at the next seeding while such a flag remains; fix the variable as well.
    * Loosening a flag there has no effect on an existing peer; use `flags`.

  Tokens are read from environment variables (`--outbound-token-env` / `--inbound-token-env`)
  so secrets are not exposed in command-line arguments or printed in output.

  Boots only `World.Repo` (`World.MixBoot`), so it can run next to a live `world-server`
  without binding its HTTP port. It does not touch the running server's exhibit cache:
  `suspend`, `--receive false`, and `delete` hide a peer immediately because every listing is
  filtered by the ledger, but a `resume` before the cached TTL expires shows those entries again.
  """

  use Mix.Task

  alias World.Federation

  @impl true
  def run(args) do
    World.MixBoot.boot()

    case args do
      ["list"] ->
        list_peers()

      ["upsert" | rest] ->
        upsert_peer(rest)

      ["suspend" | rest] ->
        suspend_peer(rest)

      ["resume" | rest] ->
        resume_peer(rest)

      ["flags" | rest] ->
        update_flags(rest)

      ["delete" | rest] ->
        delete_peer(rest)

      _ ->
        Mix.raise(
          "Usage: mix world.federation.peer <list|upsert|suspend|resume|flags|delete> [options]"
        )
    end
  end

  defp list_peers do
    peers = Federation.list_peers()

    Enum.each(peers, fn p ->
      Mix.shell().info(
        "#{p.operator_id} | #{p.display_name} | receive=#{p.receive_exhibits} publish=#{p.publish_exhibits} suspended=#{p.suspended} allow_external_assets=#{p.allow_external_assets} | entry=#{p.entry_endpoint}"
      )
    end)
  end

  defp upsert_peer(args) do
    opts =
      parse_strict!(args,
        operator_id: :string,
        display_name: :string,
        exhibit_endpoint: :string,
        entry_endpoint: :string,
        receive: :boolean,
        publish: :boolean,
        suspended: :boolean,
        outbound_token_env: :string,
        inbound_token_env: :string
      )

    attrs =
      %{
        operator_id: opts[:operator_id],
        display_name: opts[:display_name],
        exhibit_endpoint: opts[:exhibit_endpoint],
        entry_endpoint: opts[:entry_endpoint]
      }
      |> maybe_put_flag(:receive_exhibits, opts[:receive])
      |> maybe_put_flag(:publish_exhibits, opts[:publish])
      |> maybe_put_flag(:suspended, opts[:suspended])
      |> maybe_put_env(:outbound_token, opts[:outbound_token_env])
      |> maybe_put_env(:inbound_token, opts[:inbound_token_env])

    case Federation.upsert_peer(attrs) do
      {:ok, peer} ->
        Mix.shell().info("Upserted peer #{peer.operator_id} (#{peer.display_name})")

      {:error, changeset} ->
        Mix.raise("Failed to upsert peer: " <> upsert_error(changeset))
    end
  end

  defp upsert_error(%Ecto.Changeset{data: peer, errors: errors}) do
    with {_message, meta} <- errors[:suspended],
         :resume_required <- meta[:reason] do
      "#{peer.operator_id} is suspended and upsert cannot resume it. " <>
        "Run `mix world.federation.peer resume --operator-id #{peer.operator_id}` instead."
    else
      _ -> inspect(errors)
    end
  end

  defp suspend_peer(args) do
    opts = parse_strict!(args, operator_id: :string)

    case Federation.suspend_peer(opts[:operator_id] || "") do
      {:ok, peer} -> Mix.shell().info("Suspended peer #{peer.operator_id}")
      {:error, reason} -> Mix.raise("Failed to suspend peer: #{inspect(reason)}")
    end
  end

  defp resume_peer(args) do
    opts = parse_strict!(args, operator_id: :string)

    case Federation.resume_peer(opts[:operator_id] || "") do
      {:ok, peer} -> Mix.shell().info("Resumed peer #{peer.operator_id}")
      {:error, reason} -> Mix.raise("Failed to resume peer: #{inspect(reason)}")
    end
  end

  defp update_flags(args) do
    opts =
      parse_strict!(args,
        operator_id: :string,
        receive: :string,
        publish: :string,
        suspended: :string,
        allow_external_assets: :string
      )

    flags =
      %{}
      |> maybe_put_bool(:receive_exhibits, opts[:receive])
      |> maybe_put_bool(:publish_exhibits, opts[:publish])
      |> maybe_put_bool(:suspended, opts[:suspended])
      |> maybe_put_bool(:allow_external_assets, opts[:allow_external_assets])

    case Federation.set_flags(opts[:operator_id] || "", flags) do
      {:ok, peer} ->
        Mix.shell().info(
          "Updated flags for #{peer.operator_id}: receive=#{peer.receive_exhibits} publish=#{peer.publish_exhibits} suspended=#{peer.suspended} allow_external_assets=#{peer.allow_external_assets}"
        )

      {:error, reason} ->
        Mix.raise("Failed to update flags: #{inspect(reason)}")
    end
  end

  defp delete_peer(args) do
    opts = parse_strict!(args, operator_id: :string)

    case Federation.delete_peer(opts[:operator_id] || "") do
      :ok -> Mix.shell().info("Deleted peer #{opts[:operator_id]}")
      {:error, reason} -> Mix.raise("Failed to delete peer: #{inspect(reason)}")
    end
  end

  defp parse_strict!(args, strict) do
    case OptionParser.parse(args, strict: strict) do
      {opts, [], []} ->
        opts

      {_opts, rest, invalid} ->
        Mix.raise(
          "Invalid or unexpected CLI arguments: rest=#{inspect(rest)} invalid=#{inspect(invalid)}"
        )
    end
  end

  defp maybe_put_env(map, _key, nil), do: map

  defp maybe_put_env(map, key, env_var) when is_binary(env_var) do
    case System.get_env(env_var) do
      val when is_binary(val) and val != "" -> Map.put(map, key, val)
      _ -> Mix.raise("Environment variable #{env_var} is not set or empty.")
    end
  end

  defp maybe_put_flag(map, _key, nil), do: map
  defp maybe_put_flag(map, key, value) when is_boolean(value), do: Map.put(map, key, value)

  defp maybe_put_bool(map, _key, nil), do: map
  defp maybe_put_bool(map, key, "true"), do: Map.put(map, key, true)
  defp maybe_put_bool(map, key, "false"), do: Map.put(map, key, false)

  defp maybe_put_bool(_map, key, other),
    do: Mix.raise("Invalid boolean for #{key}: #{inspect(other)}")
end
