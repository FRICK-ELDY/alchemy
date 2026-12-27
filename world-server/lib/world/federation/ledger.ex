defmodule World.Federation.Ledger do
  @moduledoc """
  Explicit operator-managed federation peer ledger (`federation_peers`, s-1115).

  Guarantees:
  - Peers are added/updated only by explicit operator action or validated startup seed config.
  - Independent flags (`receive_exhibits`, `publish_exhibits`, `allow_external_assets`,
    `suspended`) default to `false`; updating an existing peer never changes omitted flags.
  - An operator stop survives re-registration and restarts (s-1186): `suspended` is cleared only
    by `resume_peer/1` or `set_flags/2`. `upsert_peer/1` rejects such a request, and
    `seed_from_config!/0` only moves the flags of an existing peer toward "stopped".
  - Unilateral stop (`suspend_peer/1` or setting `receive_exhibits: false`) immediately hides
    that peer from exhibit listings, which are filtered by this ledger, without waiting for a
    remote response. It also purges `World.Federation.ExhibitCache` in the calling VM.
  - Inbound B-side S2S authentication (`authenticate_inbound_peer/2`) uses constant-time
    comparison against `inbound_token_hash` (SHA-256) and never logs secrets.
  - Peer inserts and updates (the writes that can carry tokens) are excluded from Ecto query
    logs, so `outbound_token` and `inbound_token_hash` never appear in SQL debug output.

  Non-guarantees:
  - Keeping a `resume_peer/1` across the next seeding (server start or a supervised restart of
    `World.Federation.Fetcher`) while the seed config still asks for a stop.
  - Remembering a deleted peer: one still present in the seed config is registered again.
  - Recording who stopped a peer, or an approval flow for resuming it.
  - Purging the cache of another running VM (e.g. when called from `mix world.federation.peer`).
  - Redacting bound parameters in Ecto telemetry events (only the log output is suppressed).
  - Automatic peer discovery, transitive trust propagation, or user self-registration of peers.
  """

  import Ecto.Query, only: [from: 2]

  alias Ecto.Changeset
  alias World.Federation.AssetAuthority
  alias World.Federation.ExhibitCache
  alias World.Federation.Peer
  alias World.Repo

  require Logger

  # The value of each flag that stops or narrows federation with a peer.
  @stop_values [
    suspended: true,
    receive_exhibits: false,
    publish_exhibits: false,
    allow_external_assets: false
  ]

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
  Creates or updates a peer in the ledger. Flags omitted from `attrs` keep their current value
  (`false` for a new peer).

  Never resumes a suspended peer: `suspended: false` for one returns a changeset error on
  `:suspended` with `reason: :resume_required` and leaves the ledger untouched.

  When the resulting peer has `suspended == true` or `receive_exhibits == false`,
  it is hidden from listings immediately and purged from the calling VM's `ExhibitCache`.
  """
  @spec upsert_peer(map()) :: {:ok, Peer.t()} | {:error, Ecto.Changeset.t()}
  def upsert_peer(attrs) when is_map(attrs) do
    attrs
    |> build_changeset()
    |> reject_resume()
    |> save_peer()
  end

  defp build_changeset(attrs) do
    Peer.changeset(lookup_existing_peer(attrs) || %Peer{}, attrs)
  end

  defp reject_resume(%Changeset{data: %Peer{suspended: true}} = changeset) do
    case Changeset.fetch_change(changeset, :suspended) do
      {:ok, _not_true} ->
        Changeset.add_error(changeset, :suspended, "cannot be cleared by upsert",
          reason: :resume_required
        )

      :error ->
        changeset
    end
  end

  defp reject_resume(changeset), do: changeset

  # Only changed fields are written, so a stop made after the row was read is not overwritten.
  defp save_peer(changeset) do
    case Repo.insert_or_update(changeset, @secret_write_opts) do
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

  A new peer takes every configured value. For an existing peer, every configured non-flag field
  (display name, URLs, `asset_authority`, tokens) is updated, but flags only move toward "stopped": such changes are applied and logged,
  while changes that would loosen a flag are ignored with a warning.

  An invalid entry is skipped with a warning, except that its valid stopping flags still apply to
  an existing peer. Runs whenever `World.Federation.Fetcher` starts, including a supervised
  restart while the server keeps running.
  """
  @spec seed_from_config!() :: :ok
  def seed_from_config! do
    peers = Application.get_env(:world, :federation_seed_peers, [])

    if is_list(peers) do
      Enum.each(peers, &seed_one_peer/1)
    end

    :ok
  end

  # The entry itself is not logged because it may contain a token.
  defp seed_one_peer(attrs) when not is_map(attrs) do
    Logger.warning("world.federation: skipping invalid seed peer: not an object")
  end

  defp seed_one_peer(attrs) do
    {changeset, stopped, ignored} = attrs |> build_changeset() |> keep_stops()

    case save_peer(changeset) do
      {:ok, %Peer{operator_id: operator_id}} ->
        log_seed_flags(operator_id, stopped, "seed config stopped flags")
        log_seed_flags(operator_id, ignored, "ignored seed config that would loosen flags")

      {:error, invalid} ->
        Logger.warning(
          "world.federation: skipping invalid seed peer: " <>
            "operator_id=#{inspect(Changeset.get_field(invalid, :operator_id))} " <>
            "errors=#{inspect(invalid.errors)}"
        )

        save_stops_only(invalid, stopped)
    end
  end

  # A mistake in another field must not keep federating with a peer the config asks to stop.
  defp save_stops_only(_invalid, []), do: :ok

  defp save_stops_only(%Changeset{data: peer, changes: changes}, stopped) do
    {:ok, _} = peer |> Changeset.change(Map.take(changes, stopped)) |> save_peer()
    log_seed_flags(peer.operator_id, stopped, "seed config stopped flags")
  end

  # Drops flag changes that would loosen an existing peer. Returns the changeset with the names of
  # the flags it will stop and of those it ignored.
  defp keep_stops(%Changeset{data: %Peer{operator_id: nil}} = changeset), do: {changeset, [], []}

  defp keep_stops(%Changeset{} = changeset) do
    changed = Enum.filter(@stop_values, fn {flag, _} -> Changeset.changed?(changeset, flag) end)

    {stopped, ignored} =
      Enum.split_with(changed, fn {flag, stop} -> changeset.changes[flag] == stop end)

    ignored = Keyword.keys(ignored)

    {Enum.reduce(ignored, changeset, &Changeset.delete_change(&2, &1)), Keyword.keys(stopped),
     ignored}
  end

  defp log_seed_flags(_operator_id, [], _message), do: :ok

  defp log_seed_flags(operator_id, flags, message) do
    Logger.warning(
      "world.federation: #{message}: operator_id=#{operator_id} flags=#{Enum.join(flags, ",")}"
    )
  end

  defp maybe_purge_cache(%Peer{operator_id: op_id, suspended: true}) do
    ExhibitCache.purge_operator(op_id)
  end

  defp maybe_purge_cache(%Peer{operator_id: op_id, receive_exhibits: false}) do
    ExhibitCache.purge_operator(op_id)
  end

  defp maybe_purge_cache(_peer), do: :ok
end
