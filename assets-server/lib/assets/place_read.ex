defmodule Assets.PlaceRead do
  @moduledoc """
  Verifies world-issued PlaceRead JWTs and resolves allowed blake3s (x006b / s-1116).

  Guarantees:
  - `typ=place_read` / `aud=alchemy-assets-place-read`; `room_id` is strictly a single
    URL path segment; allowlist = seal-time scene hashes only (`extra_blake3` must be empty).
  - Local path (`verify/2`, `allows_blake3?/3`): `sub` must match the connected-site assets
    auth JWT subject.
  - Federated path (`verify_federated/1`, `authorize_federated_blake3/2`, s-1116): only
    operator-approved external Worlds in `Assets.World.FederatedWorlds` are trusted; local-site
    issuer tokens are rejected; ledger removal or `jwks_url` rotation invalidates cached
    verifications immediately; verify cache TTL is capped to JWT `exp`.

  Non-guarantees: issuing PlaceRead (world only); automatic federation discovery; GET default
  capability flip (案 B).
  """

  alias Assets.PlaceHashCache
  alias Assets.World.FederatedWorlds
  alias Assets.World.Jwks

  @typ "place_read"
  @aud "alchemy-assets-place-read"
  @blake3_hex_bytes 64
  @verify_cache_table __MODULE__.VerifyCache
  @default_verify_ttl_ms 5_000
  @default_verify_cache_max 4_096

  @doc false
  def ensure_verify_cache! do
    case :ets.whereis(@verify_cache_table) do
      :undefined ->
        :ets.new(@verify_cache_table, [
          :named_table,
          :public,
          :set,
          read_concurrency: true,
          write_concurrency: true
        ])

      _ ->
        @verify_cache_table
    end
  end

  @doc "Verify PlaceRead JWT and ensure claims.sub == auth_sub (short-memoized)."
  @spec verify(String.t(), String.t()) :: {:ok, map()} | {:error, term()}
  def verify(token, auth_sub)
      when is_binary(token) and is_binary(auth_sub) do
    ensure_verify_cache!()
    cache_key = {:v1, :crypto.hash(:sha256, token), auth_sub}

    case :ets.lookup(@verify_cache_table, cache_key) do
      [{^cache_key, claims, exp}] when is_map(claims) ->
        if System.monotonic_time(:millisecond) < exp do
          {:ok, claims}
        else
          :ets.delete(@verify_cache_table, cache_key)
          verify_uncached(token, auth_sub, cache_key)
        end

      _ ->
        verify_uncached(token, auth_sub, cache_key)
    end
  end

  def verify(_, _), do: {:error, :invalid_args}

  @doc """
  True when PlaceRead authorizes GET of `blake3` for `auth_sub`.

  Scene hashes only (no `extra_blake3` bypass).
  """
  @spec allows_blake3?(String.t(), String.t(), String.t()) :: boolean()
  def allows_blake3?(token, auth_sub, blake3)
      when is_binary(token) and is_binary(auth_sub) and is_binary(blake3) do
    down = String.downcase(blake3)

    case verify(token, auth_sub) do
      {:ok, claims} ->
        case PlaceHashCache.resolve(token, claims) do
          {:ok, scene_hashes} -> down in scene_hashes
          {:error, _} -> false
        end

      {:error, _} ->
        false
    end
  end

  def allows_blake3?(_, _, _), do: false

  @doc """
  Verify a federated World-issued PlaceRead JWT against `Assets.World.FederatedWorlds` (s-1116).

  Guarantees:
  - Rejects unregistered issuers fail-closed with `{:error, :untrusted_federated_world}`
    and zero outbound HTTP requests.
  - Rejects local-site issuer tokens on the federated path (local tokens require User Bearer).
  - Enforces `typ=place_read`, `aud=alchemy-assets-place-read`, valid signature via the
    registered World's JWKS, and empty `extra_blake3`.
  """
  @spec verify_federated(String.t()) ::
          {:ok, map(), FederatedWorlds.world_entry()} | {:error, term()}
  def verify_federated(token) when is_binary(token) do
    ensure_verify_cache!()

    with {:ok, iss} <- peek_federated_issuer(token),
         :ok <- reject_local_issuer(iss),
         {:ok, entry} <- FederatedWorlds.lookup_world(iss) do
      # Bind verify cache key to `(token_hash, iss, jwks_url)` so removing a World or
      # rotating its jwks_url revokes cached verifications immediately.
      cache_key = {:federated_v1, :crypto.hash(:sha256, token), iss, entry.jwks_url}
      lookup_or_verify_federated(token, iss, entry, cache_key)
    end
  end

  def verify_federated(_), do: {:error, :invalid_args}

  defp lookup_or_verify_federated(token, iss, entry, cache_key) do
    case :ets.lookup(@verify_cache_table, cache_key) do
      [{^cache_key, claims, exp}] when is_map(claims) ->
        if System.monotonic_time(:millisecond) < exp do
          {:ok, claims, entry}
        else
          :ets.delete(@verify_cache_table, cache_key)
          verify_federated_uncached(token, iss, cache_key)
        end

      _ ->
        verify_federated_uncached(token, iss, cache_key)
    end
  end

  @doc """
  Authorizes an external (no local User Bearer) GET of `blake3` via an approved
  federated World's PlaceRead JWT (s-1116).

  Returns:
  - `:ok` when the World is approved, signature/claims are valid, and `blake3` is in
    that World's verified seal-time scene hashes.
  - `{:error, :unauthorized}` when the World is unregistered or the token is invalid.
  - `{:error, :forbidden}` when the token is valid for an approved World but does not
    cover `blake3`.
  """
  @spec authorize_federated_blake3(String.t(), String.t()) ::
          :ok | {:error, :unauthorized | :forbidden}
  def authorize_federated_blake3(token, blake3)
      when is_binary(token) and is_binary(blake3) do
    down = String.downcase(blake3)

    case verify_federated(token) do
      {:ok, claims, entry} ->
        check_federated_scene_membership(entry, token, claims, down)

      {:error, _} ->
        {:error, :unauthorized}
    end
  end

  def authorize_federated_blake3(_, _), do: {:error, :unauthorized}

  defp check_federated_scene_membership(entry, token, claims, down) do
    case PlaceHashCache.resolve_federated(
           entry.issuer,
           entry.place_hashes_base_url,
           token,
           claims
         ) do
      {:ok, scene_hashes} ->
        if down in scene_hashes, do: :ok, else: {:error, :forbidden}

      {:error, _} ->
        {:error, :forbidden}
    end
  end

  defp verify_federated_uncached(token, iss, cache_key) do
    with {:ok, %{"kid" => kid}} <- peek_kid(token),
         {:ok, signer, entry} <- FederatedWorlds.signer_for(iss, kid),
         {:ok, claims} <- Joken.verify_and_validate(verify_config(iss), token, signer),
         :ok <- require_empty_extra(Map.get(claims, "extra_blake3", [])) do
      cache_verified_claims!(cache_key, claims)
      {:ok, claims, entry}
    else
      {:error, reason} -> {:error, reason}
      other -> {:error, {:unexpected, other}}
    end
  end

  defp peek_federated_issuer(token) do
    case Joken.peek_claims(token) do
      {:ok, %{"iss" => iss}} when is_binary(iss) and iss != "" ->
        {:ok, iss}

      {:ok, _} ->
        {:error, :missing_iss}

      {:error, reason} ->
        {:error, reason}
    end
  end

  defp reject_local_issuer(iss) do
    local_issuer = Application.get_env(:assets, :world_jwt_issuer, "alchemy-world")
    if iss == local_issuer, do: {:error, :local_issuer_requires_user_auth}, else: :ok
  end

  defp verify_uncached(token, auth_sub, cache_key) do
    with {:ok, %{"kid" => kid}} <- peek_kid(token),
         {:ok, signer} <- Jwks.signer_for_kid(kid),
         {:ok, claims} <- Joken.verify_and_validate(verify_config(), token, signer),
         :ok <- match_sub(claims, auth_sub),
         :ok <- require_empty_extra(Map.get(claims, "extra_blake3", [])) do
      cache_verified_claims!(cache_key, claims)
      {:ok, claims}
    else
      {:error, reason} -> {:error, reason}
      other -> {:error, {:unexpected, other}}
    end
  end

  defp cache_verified_claims!(cache_key, claims) do
    ttl = Application.get_env(:assets, :place_read_verify_ttl_ms, @default_verify_ttl_ms)
    effective_ttl = cap_ttl_to_jwt_exp(ttl, claims)

    if effective_ttl > 0 do
      prune_verify_cache!()

      :ets.insert(
        @verify_cache_table,
        {cache_key, claims, System.monotonic_time(:millisecond) + effective_ttl}
      )
    end
  end

  defp cap_ttl_to_jwt_exp(ttl, %{"exp" => exp}) when is_integer(exp) do
    remaining_ms = exp * 1_000 - System.system_time(:millisecond)
    min(ttl, max(remaining_ms, 0))
  end

  defp cap_ttl_to_jwt_exp(ttl, _claims), do: ttl

  defp match_sub(%{"sub" => sub}, auth_sub) when sub == auth_sub, do: :ok
  defp match_sub(_, _), do: {:error, :sub_mismatch}

  defp require_empty_extra([]), do: :ok
  defp require_empty_extra(_), do: {:error, :extra_blake3_disabled}

  defp verify_config do
    issuer = Application.get_env(:assets, :world_jwt_issuer, "alchemy-world")
    verify_config(issuer)
  end

  defp verify_config(issuer) when is_binary(issuer) do
    Joken.Config.default_claims(iss: issuer, aud: @aud)
    |> Joken.Config.add_claim("typ", fn -> nil end, &(&1 == @typ))
    |> Joken.Config.add_claim("sub", fn -> nil end, &is_binary/1)
    |> Joken.Config.add_claim("room_id", fn -> nil end, &valid_room_id?/1)
    |> Joken.Config.add_claim("revision", fn -> nil end, &is_integer/1)
    |> Joken.Config.add_claim("host_generation", fn -> nil end, &is_integer/1)
    |> Joken.Config.add_claim("manifest_blake3", fn -> nil end, &valid_blake3?/1)
    |> Joken.Config.add_claim("extra_blake3", fn -> [] end, &valid_extra_claim?/1)
    |> Joken.Config.add_claim("jti", fn -> nil end, &is_binary/1)
  end

  defp valid_room_id?(room_id) when is_binary(room_id) do
    room_id not in ["", ".", ".."] and Regex.match?(~r/\A[A-Za-z0-9._-]{1,128}\z/, room_id)
  end

  defp valid_room_id?(_), do: false

  defp valid_extra_claim?([]), do: true
  defp valid_extra_claim?(_), do: false

  defp peek_kid(token) do
    case Joken.peek_header(token) do
      {:ok, %{"kid" => kid}} when is_binary(kid) and kid != "" ->
        {:ok, %{"kid" => kid}}

      {:ok, _} ->
        {:error, :missing_kid}

      {:error, reason} ->
        {:error, reason}
    end
  end

  defp valid_blake3?(hex) when is_binary(hex) do
    byte_size(hex) == @blake3_hex_bytes and Regex.match?(~r/\A[0-9a-f]+\z/, hex)
  end

  defp valid_blake3?(_), do: false

  defp prune_verify_cache! do
    max = Application.get_env(:assets, :place_read_verify_cache_max, @default_verify_cache_max)
    now = System.monotonic_time(:millisecond)

    :ets.foldl(
      fn
        {key, _claims, exp}, acc when is_integer(exp) and exp <= now ->
          :ets.delete(@verify_cache_table, key)
          acc

        _, acc ->
          acc
      end,
      :ok,
      @verify_cache_table
    )

    size = :ets.info(@verify_cache_table, :size)

    if is_integer(size) and size >= max do
      :ets.foldl(
        fn
          {key, _claims, exp}, acc when is_integer(exp) -> [{key, exp} | acc]
          _, acc -> acc
        end,
        [],
        @verify_cache_table
      )
      |> Enum.sort_by(fn {_k, exp} -> exp end)
      |> Enum.take(size - max + 1)
      |> Enum.each(fn {key, _} -> :ets.delete(@verify_cache_table, key) end)
    end
  end
end
