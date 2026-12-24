defmodule Assets.World.FederatedWorlds do
  @moduledoc """
  Operator-approved federated World ledger and per-issuer JWKS cache (s-1116).

  Guarantees:
  - Empty (`[]`) by default; only explicitly configured federated Worlds are trusted.
  - Rejects private networks, IP literals, single-label hosts, reserved TLDs,
    userinfo, queries, fragments, and non-`https://` URLs at validation time (SSRF defense).
  - Fetches federated World JWKS with `redirect: false` (no 302 SSRF pivot) and caches
    RS256 signers isolated per issuer.
  - Unregistered issuers fail closed immediately with `{:error, :untrusted_federated_world}`
    and zero outbound HTTP requests.

  Non-guarantees:
  - Automatic discovery (WebFinger / `.well-known` probing from untrusted token `iss`).
  - Local site World JWKS (`Assets.World.Jwks`).
  """

  use GenServer

  require Logger

  @server __MODULE__
  @fetch_cooldown_ms 1_000
  @failure_cooldown_ms 5_000
  @jwks_ttl_ms 300_000
  @max_url_bytes 512
  @max_jwks_body_bytes 65_536
  @max_jwk_count 32

  @forbidden_tlds MapSet.new([
                    "local",
                    "localhost",
                    "internal",
                    "lan",
                    "home",
                    "arpa",
                    "intranet",
                    "corp",
                    "private",
                    "invalid",
                    "test"
                  ])

  @type world_entry :: %{
          issuer: String.t(),
          jwks_url: String.t(),
          place_hashes_base_url: String.t()
        }

  def child_spec(opts) do
    %{
      id: __MODULE__,
      start: {__MODULE__, :start_link, [opts]},
      type: :worker,
      restart: :permanent
    }
  end

  def start_link(opts \\ []) do
    GenServer.start_link(__MODULE__, opts, name: @server)
  end

  @doc """
  Validates a federated World HTTPS endpoint URL (`jwks_url` or `place_hashes_base_url`).

  Rejects non-HTTPS schemes, IP literals, private/reserved TLDs, single-label hosts,
  userinfo, query strings, fragments, and control characters.
  """
  @spec validate_url(term()) :: {:ok, String.t()} | {:error, :invalid_federated_url}
  def validate_url(url) when is_binary(url) do
    trimmed = String.trim(url)

    with :ok <- check_raw_url(trimmed),
         %URI{} = uri <- URI.parse(trimmed),
         "https" <- uri.scheme,
         true <- is_nil(uri.userinfo) and is_nil(uri.query) and is_nil(uri.fragment),
         host when is_binary(host) <- uri.host,
         lower_host <- String.downcase(host),
         true <- valid_public_dns_host?(lower_host),
         true <- valid_port?(uri.port),
         :ok <- validate_path(uri.path) do
      {:ok, format_url(lower_host, uri.port, uri.path)}
    else
      _ -> {:error, :invalid_federated_url}
    end
  end

  def validate_url(_), do: {:error, :invalid_federated_url}

  @doc """
  Resolves the RS256 signer and ledger entry for an approved federated World `(issuer, kid)`.

  Returns `{:error, :untrusted_federated_world}` without any HTTP request when `issuer`
  is not registered in the operator-approved ledger.
  """
  @spec signer_for(String.t(), String.t()) ::
          {:ok, Joken.Signer.t(), world_entry()}
          | {:error, :untrusted_federated_world | :unknown_kid | :empty_jwks}
  def signer_for(issuer, kid) when is_binary(issuer) and is_binary(kid) do
    GenServer.call(@server, {:signer_for, issuer, kid})
  end

  def signer_for(_, _), do: {:error, :untrusted_federated_world}

  @doc "Looks up a registered federated World entry by `issuer`."
  @spec lookup_world(String.t()) :: {:ok, world_entry()} | {:error, :untrusted_federated_world}
  def lookup_world(issuer) when is_binary(issuer) do
    GenServer.call(@server, {:lookup_world, issuer})
  end

  def lookup_world(_), do: {:error, :untrusted_federated_world}

  @doc false
  @spec install_test_world!(world_entry(), map()) :: :ok
  def install_test_world!(%{issuer: issuer} = entry, signers_by_kid)
      when is_binary(issuer) and is_map(signers_by_kid) do
    GenServer.call(@server, {:install_test_world, entry, signers_by_kid})
  end

  @doc false
  @spec clear_test_worlds!() :: :ok
  def clear_test_worlds! do
    GenServer.call(@server, :clear_test_worlds)
  end

  @impl true
  def init(_opts) do
    {:ok, %{cache: %{}, test_worlds: %{}}}
  end

  @impl true
  def handle_call({:lookup_world, issuer}, _from, state) do
    case resolve_entry(issuer, state) do
      {:ok, entry} -> {:reply, {:ok, entry}, state}
      :error -> {:reply, {:error, :untrusted_federated_world}, state}
    end
  end

  def handle_call({:signer_for, issuer, kid}, _from, state) do
    case resolve_entry(issuer, state) do
      :error ->
        {:reply, {:error, :untrusted_federated_world}, state}

      {:ok, entry} ->
        lookup_or_refresh_signer(entry, kid, state)
    end
  end

  def handle_call({:install_test_world, entry, signers_by_kid}, _from, state) do
    issuer = entry.issuer
    test_worlds = Map.put(state.test_worlds, issuer, entry)

    cache =
      Map.put(state.cache, issuer, %{
        jwks_url: entry.jwks_url,
        signers_by_kid: signers_by_kid,
        last_fetch_ms: now_ms(),
        last_fetch_failed?: false,
        pinned_test?: true
      })

    {:reply, :ok, %{state | test_worlds: test_worlds, cache: cache}}
  end

  def handle_call(:clear_test_worlds, _from, state) do
    {:reply, :ok, %{state | test_worlds: %{}, cache: %{}}}
  end

  defp lookup_or_refresh_signer(%{issuer: issuer, jwks_url: jwks_url} = entry, kid, state) do
    now = now_ms()
    raw_cached = Map.get(state.cache, issuer)

    # Invalidate cached signers immediately when the ledger's jwks_url rotates or TTL expires.
    cached =
      case raw_cached do
        %{jwks_url: ^jwks_url, pinned_test?: true} = pinned ->
          pinned

        %{jwks_url: ^jwks_url, last_fetch_ms: ts} = valid
        when is_integer(ts) and now - ts < @jwks_ttl_ms ->
          valid

        _ ->
          %{
            jwks_url: jwks_url,
            signers_by_kid: %{},
            last_fetch_ms: nil,
            last_fetch_failed?: false
          }
      end

    case Map.fetch(cached.signers_by_kid, kid) do
      {:ok, signer} ->
        {:reply, {:ok, signer, entry}, state}

      :error ->
        if Map.get(cached, :pinned_test?, false) do
          {:reply, {:error, :unknown_kid}, state}
        else
          refresh_and_lookup(entry, kid, cached, state)
        end
    end
  end

  defp refresh_and_lookup(entry, kid, cached, state) do
    if in_cooldown?(cached) do
      {:reply, {:error, missing_kid_error(cached.signers_by_kid)}, state}
    else
      fetch_and_cache_signers(entry, kid, cached, state)
    end
  end

  defp in_cooldown?(%{last_fetch_ms: ts, last_fetch_failed?: failed?}) when is_integer(ts) do
    cooldown = if failed?, do: @failure_cooldown_ms, else: @fetch_cooldown_ms
    now_ms() - ts < cooldown
  end

  defp in_cooldown?(_), do: false

  defp missing_kid_error(signers) when map_size(signers) == 0, do: :empty_jwks
  defp missing_kid_error(_signers), do: :unknown_kid

  defp fetch_and_cache_signers(%{issuer: issuer, jwks_url: jwks_url} = entry, kid, cached, state) do
    case do_fetch(jwks_url) do
      {:ok, signers} ->
        next_cache =
          Map.put(state.cache, issuer, %{
            jwks_url: jwks_url,
            signers_by_kid: signers,
            last_fetch_ms: now_ms(),
            last_fetch_failed?: false
          })

        reply_for_signers(signers, kid, entry, %{state | cache: next_cache})

      {:error, reason} ->
        Logger.warning("federated world JWKS fetch failed for #{issuer}: #{inspect(reason)}")

        # Record post-completion timestamp so a 2s connect/receive timeout cannot bypass
        # cooldown and head-of-line block the single JWKS GenServer.
        next_cache =
          Map.put(state.cache, issuer, %{
            jwks_url: jwks_url,
            signers_by_kid: cached.signers_by_kid,
            last_fetch_ms: now_ms(),
            last_fetch_failed?: true
          })

        {:reply, {:error, missing_kid_error(cached.signers_by_kid)}, %{state | cache: next_cache}}
    end
  end

  defp reply_for_signers(signers, kid, entry, next_state) do
    case Map.fetch(signers, kid) do
      {:ok, signer} -> {:reply, {:ok, signer, entry}, next_state}
      :error -> {:reply, {:error, :unknown_kid}, next_state}
    end
  end

  defp resolve_entry(issuer, state) do
    case Map.fetch(state.test_worlds, issuer) do
      {:ok, entry} ->
        {:ok, entry}

      :error ->
        configured_worlds()
        |> Enum.find(fn entry -> entry.issuer == issuer end)
        |> case do
          nil -> :error
          entry -> {:ok, entry}
        end
    end
  end

  defp configured_worlds do
    Application.get_env(:assets, :federated_worlds, [])
    |> List.wrap()
    |> Enum.reduce([], fn raw, acc ->
      case normalize_entry(raw) do
        {:ok, entry} ->
          [entry | acc]

        :error ->
          Logger.warning("ignoring invalid federated_worlds ledger entry: #{inspect(raw)}")
          acc
      end
    end)
    |> Enum.reverse()
  end

  defp normalize_entry(raw) when is_map(raw) do
    issuer = Map.get(raw, :issuer) || Map.get(raw, "issuer")
    jwks_url = Map.get(raw, :jwks_url) || Map.get(raw, "jwks_url")

    place_hashes_base_url =
      Map.get(raw, :place_hashes_base_url) || Map.get(raw, "place_hashes_base_url")

    with true <- is_binary(issuer) and String.trim(issuer) != "",
         {:ok, clean_jwks} <- validate_url(jwks_url),
         {:ok, clean_base} <- validate_url(place_hashes_base_url) do
      {:ok,
       %{
         issuer: String.trim(issuer),
         jwks_url: clean_jwks,
         place_hashes_base_url: String.trim_trailing(clean_base, "/")
       }}
    else
      _ -> :error
    end
  end

  defp normalize_entry(_), do: :error

  defp do_fetch(url) do
    with {:ok, validated} <- validate_url(url) do
      case Req.get(validated,
             connect_options: [timeout: 2_000],
             receive_timeout: 2_000,
             retry: false,
             redirect: false,
             compressed: false,
             decode_body: false
           ) do
        {:ok, %{status: 200, body: body}} when is_binary(body) ->
          decode_jwks_body(body)

        {:ok, %{status: status}} ->
          {:error, {:http_status, status}}

        {:error, reason} ->
          {:error, reason}
      end
    end
  end

  defp decode_jwks_body(body) when byte_size(body) > @max_jwks_body_bytes,
    do: {:error, :jwks_body_too_large}

  defp decode_jwks_body(body) do
    case Jason.decode(body) do
      {:ok, decoded} when is_map(decoded) -> {:ok, build_signers(decoded)}
      _ -> {:error, :invalid_jwks_json}
    end
  end

  defp build_signers(%{"keys" => keys}) when is_list(keys) do
    keys
    |> Enum.take(@max_jwk_count)
    |> Enum.reduce(%{}, fn key, acc ->
      with "RSA" <- Map.get(key, "kty"),
           kid when is_binary(kid) and kid != "" <- Map.get(key, "kid"),
           n when is_binary(n) <- Map.get(key, "n"),
           e when is_binary(e) <- Map.get(key, "e"),
           {:ok, signer} <- safe_create_rs256_signer(kid, n, e) do
        Map.put(acc, kid, signer)
      else
        _ -> acc
      end
    end)
  end

  defp build_signers(_), do: %{}

  defp safe_create_rs256_signer(kid, n, e) do
    jwk = %{"kty" => "RSA", "n" => n, "e" => e, "kid" => kid}

    try do
      {:ok, Joken.Signer.create("RS256", jwk)}
    rescue
      error ->
        Logger.warning("ignoring malformed federated RS256 JWK kid=#{kid}: #{inspect(error)}")
        :error
    end
  end

  defp check_raw_url(""), do: {:error, :empty}

  defp check_raw_url(s) do
    cond do
      byte_size(s) > @max_url_bytes -> {:error, :too_long}
      not String.valid?(s) -> {:error, :invalid_utf8}
      String.contains?(s, [" ", "\\"]) -> {:error, :bad_chars}
      Regex.match?(~r/[\x00-\x1F\x7F]/, s) -> {:error, :control_chars}
      true -> :ok
    end
  end

  defp valid_public_dns_host?(host) do
    byte_size(host) in 1..253 and
      not String.starts_with?(host, ".") and
      not String.ends_with?(host, ".") and
      not ip_literal?(host) and
      valid_dns_labels?(String.split(host, "."))
  end

  defp ip_literal?(host) do
    case :inet.parse_address(String.to_charlist(host)) do
      {:ok, _} -> true
      {:error, _} -> false
    end
  end

  defp valid_dns_labels?(labels) when length(labels) >= 2 do
    tld = List.last(labels)

    Enum.all?(labels, &valid_dns_label?/1) and
      byte_size(tld) >= 2 and
      Regex.match?(~r/\A[a-z]+\z/, tld) and
      not MapSet.member?(@forbidden_tlds, tld)
  end

  defp valid_dns_labels?(_), do: false

  defp valid_dns_label?(label) do
    len = byte_size(label)

    len in 1..63 and
      not String.starts_with?(label, "-") and
      not String.ends_with?(label, "-") and
      Regex.match?(~r/\A[a-z0-9-]+\z/, label)
  end

  defp valid_port?(nil), do: true
  defp valid_port?(port) when is_integer(port) and port in 1..65_535, do: true
  defp valid_port?(_), do: false

  defp validate_path(nil), do: :ok
  defp validate_path(""), do: :ok

  defp validate_path("/" <> _ = path) do
    segments = String.split(path, "/", trim: true)

    cond do
      String.contains?(path, "%") -> {:error, :percent_encoded_path}
      Enum.any?(segments, &(&1 in [".", ".."])) -> {:error, :path_traversal}
      true -> :ok
    end
  end

  defp validate_path(_), do: {:error, :invalid_path}

  defp format_url(host, port, path) do
    port_suffix = if is_nil(port) or port == 443, do: "", else: ":#{port}"
    clean_path = if is_binary(path), do: path, else: ""
    "https://#{host}#{port_suffix}#{clean_path}"
  end

  defp now_ms, do: System.monotonic_time(:millisecond)
end
