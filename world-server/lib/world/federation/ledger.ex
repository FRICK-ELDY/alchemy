defmodule World.Federation.Ledger do
  @moduledoc """
  Explicit operator-managed federation peer ledger (`federation_peers`, s-1115).

  Guarantees:
  - Peers are added/updated only by explicit operator action or validated startup seed config.
  - Independent flags (`receive_exhibits`, `publish_exhibits`, `suspended`) default to `false`.
  - Unilateral stop (`suspend_peer/1` or setting `receive_exhibits: false`) immediately hides
    that peer from exhibit listings, which are filtered by this ledger, without waiting for a
    remote response. It also purges `World.Federation.ExhibitCache` in the calling VM.
  - Inbound B-side S2S authentication (`authenticate_inbound_peer/2`) uses constant-time
    comparison against `inbound_token_hash` (SHA-256) and never logs secrets.
  - Peer inserts and updates (the writes that can carry tokens) are excluded from Ecto query
    logs, so `outbound_token` and `inbound_token_hash` never appear in SQL debug output.

  Non-guarantees:
  - Purging the cache of another running VM (e.g. when called from `mix world.federation.peer`).
  - Redacting bound parameters in Ecto telemetry events (only the log output is suppressed).
  - Automatic peer discovery, transitive trust propagation, or user self-registration of peers.
  """

  import Ecto.Query, only: [from: 2]

  alias World.Federation.AssetAuthority
  alias World.Federation.ExhibitCache
  alias World.Federation.Peer
  alias World.Repo

  require Logger

  # Ecto debug logs print bound parameters, which would expose `outbound_token` in plaintext
  # and `inbound_token_hash`.
  @secret_write_opts [log: false]

  @doc "Lists all registered federation peers ordered by `operator_id`."
  @spec list_peers() :: [Peer.t()]
  def list_peers do
    Repo.all(from p in Peer, order_by: [asc: p.operator_id])
  end

  @doc "Lists peers eligible for A-side exhibit polling (`receive_exhibits == true` and not suspended)."
  @spec list_receivable_peers() :: [Peer.t()]
  def list_receivable_peers do
    Repo.all(
      from p in Peer,
        where: p.receive_exhibits == true and p.suspended == false,
        order_by: [asc: p.operator_id]
    )
  end

  @doc "Returns the set of `operator_id`s currently allowed to appear in A-side exhibit listings."
  @spec receivable_operator_ids() :: MapSet.t(String.t())
  def receivable_operator_ids do
    from(p in Peer,
      where: p.receive_exhibits == true and p.suspended == false,
      select: p.operator_id
    )
    |> Repo.all()
    |> MapSet.new()
  end

  @max_allowed_asset_authorities 64

  @doc """
  Lists normalized operator-approved external Assets authorities for authenticated clients (s-1116).

  Guarantees:
  - Returns `[]` by default (only peers with `allow_external_assets == true`,
    `suspended == false`, and a non-empty `asset_authority` are eligible).
  - Re-validates every authority via `World.Federation.AssetAuthority.validate/1` at
    distribution time so private networks, IP literals, ports, or reserved TLDs can never
    be distributed even if persisted out-of-band.
  - Always emits `scheme: "https"`, deduplicated by canonical authority, sorted by canonical
    authority, and capped at #{@max_allowed_asset_authorities} entries.
  """
  @spec list_allowed_asset_authorities() :: [
          %{authority: String.t(), scheme: String.t(), operator_id: String.t()}
        ]
  def list_allowed_asset_authorities do
    from(p in Peer,
      where:
        p.allow_external_assets == true and p.suspended == false and
          not is_nil(p.asset_authority),
      order_by: [asc: p.operator_id],
      select: {p.asset_authority, p.operator_id}
    )
    |> Repo.all()
    |> Enum.reduce([], fn {raw_authority, operator_id}, acc ->
      case AssetAuthority.validate(raw_authority) do
        {:ok, authority} ->
          [%{authority: authority, scheme: "https", operator_id: operator_id} | acc]

        {:error, :invalid_asset_authority} ->
          acc
      end
    end)
    |> Enum.sort_by(&{&1.authority, &1.operator_id})
    |> Enum.uniq_by(& &1.authority)
    |> Enum.take(@max_allowed_asset_authorities)
  end

  @doc "Fetches a single peer by `operator_id` (case-insensitive UUID)."
  @spec get_peer(String.t()) :: {:ok, Peer.t()} | {:error, :not_found | :invalid_operator_id}
  def get_peer(operator_id) when is_binary(operator_id) do
    case Ecto.UUID.cast(String.trim(operator_id)) do
      {:ok, uuid} ->
        case Repo.get(Peer, String.downcase(uuid)) do
          %Peer{} = peer -> {:ok, peer}
          nil -> {:error, :not_found}
        end

      :error ->
        {:error, :invalid_operator_id}
    end
  end

  def get_peer(_), do: {:error, :invalid_operator_id}

  @doc """
  Creates or updates a peer in the ledger.

  When the resulting peer has `suspended == true` or `receive_exhibits == false`,
  it is hidden from listings immediately and purged from the calling VM's `ExhibitCache`.
  """
  @spec upsert_peer(map()) :: {:ok, Peer.t()} | {:error, Ecto.Changeset.t()}
  def upsert_peer(attrs) when is_map(attrs) do
    existing = lookup_existing_peer(attrs)
    changeset = Peer.changeset(existing || %Peer{}, attrs)

    result =
      if existing do
        Repo.update(changeset, @secret_write_opts)
      else
        Repo.insert(changeset, @secret_write_opts)
      end

    case result do
      {:ok, %Peer{} = peer} ->
        maybe_purge_cache(peer)
        {:ok, peer}

      {:error, _} = err ->
        err
    end
  end

  defp lookup_existing_peer(attrs) do
    op_id = Map.get(attrs, :operator_id) || Map.get(attrs, "operator_id")

    with id when is_binary(id) <- op_id,
         {:ok, uuid} <- Ecto.UUID.cast(String.trim(id)) do
      Repo.get(Peer, String.downcase(uuid))
    else
      _ -> nil
    end
  end

  @doc """
  Updates independent capability flags (`receive_exhibits`, `publish_exhibits`,
  `allow_external_assets`, `suspended`).

  Purges the calling VM's `ExhibitCache` if `suspended` becomes `true` or `receive_exhibits`
  becomes `false`.
  """
  @spec set_flags(String.t(), map()) ::
          {:ok, Peer.t()} | {:error, :not_found | :invalid_operator_id | Ecto.Changeset.t()}
  def set_flags(operator_id, flags) when is_binary(operator_id) and is_map(flags) do
    with {:ok, %Peer{} = peer} <- get_peer(operator_id) do
      allowed =
        flags
        |> Enum.filter(fn {k, _v} ->
          k in [
            :receive_exhibits,
            :publish_exhibits,
            :allow_external_assets,
            :suspended,
            "receive_exhibits",
            "publish_exhibits",
            "allow_external_assets",
            "suspended"
          ]
        end)
        |> Map.new()

      case peer |> Peer.changeset(allowed) |> Repo.update(@secret_write_opts) do
        {:ok, %Peer{} = updated} ->
          maybe_purge_cache(updated)
          {:ok, updated}

        {:error, _} = err ->
          err
      end
    end
  end

  @doc "Unilaterally suspends `operator_id`: hidden from listings immediately, purged from the calling VM's cache."
  @spec suspend_peer(String.t()) ::
          {:ok, Peer.t()} | {:error, :not_found | :invalid_operator_id | Ecto.Changeset.t()}
  def suspend_peer(operator_id) when is_binary(operator_id) do
    set_flags(operator_id, %{suspended: true})
  end

  @doc "Clears the `suspended` flag for `operator_id` (does not auto-enable receive/publish)."
  @spec resume_peer(String.t()) ::
          {:ok, Peer.t()} | {:error, :not_found | :invalid_operator_id | Ecto.Changeset.t()}
  def resume_peer(operator_id) when is_binary(operator_id) do
    set_flags(operator_id, %{suspended: false})
  end

  @doc "Deletes a peer from the ledger and purges its exhibits from the calling VM's cache."
  @spec delete_peer(String.t()) :: :ok | {:error, :not_found | :invalid_operator_id}
  def delete_peer(operator_id) when is_binary(operator_id) do
    with {:ok, %Peer{} = peer} <- get_peer(operator_id),
         {:ok, _} <- Repo.delete(peer) do
      ExhibitCache.purge_operator(peer.operator_id)
      :ok
    end
  end

  @doc """
  Authenticates an inbound B-side exhibit export S2S request from `operator_id` with `token`.

  Returns:
  - `{:ok, %Peer{}}` when the peer exists, token matches `inbound_token_hash`,
    `suspended == false`, and `publish_exhibits == true`.
  - `{:error, :unauthorized}` on unknown peer, missing hash, or token mismatch.
  - `{:error, :peer_suspended}` when authenticated but `suspended == true`.
  - `{:error, :publish_disabled}` when authenticated and active but `publish_exhibits == false`.
  """
  @spec authenticate_inbound_peer(term(), term()) ::
          {:ok, Peer.t()}
          | {:error, :unauthorized | :peer_suspended | :publish_disabled}
  def authenticate_inbound_peer(operator_id, token)
      when is_binary(operator_id) and is_binary(token) and token != "" do
    case get_peer(operator_id) do
      {:ok, %Peer{inbound_token_hash: expected_hash} = peer}
      when is_binary(expected_hash) and byte_size(expected_hash) == 64 ->
        verify_inbound_peer(peer, expected_hash, Peer.hash_token(token))

      _ ->
        {:error, :unauthorized}
    end
  end

  def authenticate_inbound_peer(_, _), do: {:error, :unauthorized}

  defp verify_inbound_peer(peer, expected_hash, presented_hash) do
    cond do
      not Plug.Crypto.secure_compare(expected_hash, presented_hash) ->
        {:error, :unauthorized}

      peer.suspended ->
        {:error, :peer_suspended}

      not peer.publish_exhibits ->
        {:error, :publish_disabled}

      true ->
        {:ok, peer}
    end
  end

  @doc """
  Seeds peers configured via `:world, :federation_seed_peers` (e.g. Docker lab startup).
  """
  @spec seed_from_config!() :: :ok
  def seed_from_config! do
    peers = Application.get_env(:world, :federation_seed_peers, [])

    if is_list(peers) do
      Enum.each(peers, &seed_one_peer/1)
    end

    :ok
  end

  defp seed_one_peer(attrs) do
    case upsert_peer(attrs) do
      {:ok, _peer} ->
        :ok

      {:error, changeset} ->
        Logger.warning(
          "world.federation: skipping invalid seed peer: #{inspect(changeset.errors)}"
        )
    end
  end

  defp maybe_purge_cache(%Peer{operator_id: op_id, suspended: true}) do
    ExhibitCache.purge_operator(op_id)
  end

  defp maybe_purge_cache(%Peer{operator_id: op_id, receive_exhibits: false}) do
    ExhibitCache.purge_operator(op_id)
  end

  defp maybe_purge_cache(_peer), do: :ok
end
