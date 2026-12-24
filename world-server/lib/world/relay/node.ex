defmodule World.Relay.Node do
  @moduledoc """
  Relay node configuration model and loader (s-1118).

  Guarantees:
  - Validates each configured relay node (`relay_id`, `allocate_url`, `connect_url`,
    `health_url`, `enabled`, `weight`) fail-closed and rejects duplicate `relay_id` entries.
  - Preserves backward compatibility when `:world, :relays` is unset (`nil`) by synthesizing
    a single enabled node from `:default_relay_id` (plus optional `:default_relay_allocate_url`
    and `:default_relay_connect_url`).
  - Derives `health_url` from `allocate_url`'s origin (`<scheme>://<host>[:port]/health`)
    when `health_url` is omitted.

  Non-guarantees:
  - Automatic discovery of third-party relays (`.well-known/alchemy-relay-info.json`).
  - Runtime reachability or TLS certificate verification (handled by `World.Relay.HealthMonitor`).
  """

  @max_relay_id_bytes 64
  @max_weight 10_000
  @default_weight 100

  @enforce_keys [:relay_id, :enabled, :weight]
  defstruct [
    :relay_id,
    :allocate_url,
    :connect_url,
    :health_url,
    enabled: true,
    weight: @default_weight
  ]

  @type t :: %__MODULE__{
          relay_id: String.t(),
          allocate_url: String.t() | nil,
          connect_url: String.t() | nil,
          health_url: String.t() | nil,
          enabled: boolean(),
          weight: pos_integer()
        }

  @doc """
  Loads configured relay nodes from Application env.

  - When `:world, :relays` is `nil`, synthesizes a single backward-compatible node from
    `:default_relay_id` (and optional `:default_relay_allocate_url` / `:default_relay_connect_url`).
  - When `:world, :relays` is a list (including `[]`), parses and validates every entry fail-closed.
  """
  @spec load_from_env() :: {:ok, [t()]} | {:error, term()}
  def load_from_env do
    case Application.get_env(:world, :relays, nil) do
      nil ->
        load_legacy_single_node()

      list when is_list(list) ->
        parse_list(list)

      other ->
        {:error, {:invalid_relays_config, other}}
    end
  end

  @doc """
  Loads relay nodes from Application env, raising `ArgumentError` on invalid configuration.
  """
  @spec load_from_env!() :: [t()]
  def load_from_env! do
    case load_from_env() do
      {:ok, nodes} ->
        nodes

      {:error, reason} ->
        raise ArgumentError, "invalid :world :relays configuration: #{inspect(reason)}"
    end
  end

  @doc """
  Parses and validates a list of raw relay node maps / keyword lists, rejecting duplicate `relay_id`s.
  """
  @spec parse_list([map() | keyword() | t()]) :: {:ok, [t()]} | {:error, term()}
  def parse_list(raw_list) when is_list(raw_list) do
    raw_list
    |> Enum.reduce_while({:ok, [], MapSet.new()}, &accumulate_parsed_node/2)
    |> case do
      {:ok, rev, _seen} -> {:ok, Enum.reverse(rev)}
      {:error, _} = err -> err
    end
  end

  def parse_list(other), do: {:error, {:invalid_relays_list, other}}

  defp accumulate_parsed_node(item, {:ok, acc, seen}) do
    case parse(item) do
      {:ok, %__MODULE__{relay_id: id} = node} ->
        if MapSet.member?(seen, id) do
          {:halt, {:error, {:duplicate_relay_id, id}}}
        else
          {:cont, {:ok, [node | acc], MapSet.put(seen, id)}}
        end

      {:error, _} = err ->
        {:halt, err}
    end
  end

  @doc """
  Parses and validates a single relay node specification.
  """
  @spec parse(t() | map() | keyword()) :: {:ok, t()} | {:error, term()}
  def parse(%__MODULE__{} = node) do
    parse(%{
      relay_id: node.relay_id,
      allocate_url: node.allocate_url,
      connect_url: node.connect_url,
      health_url: node.health_url,
      enabled: node.enabled,
      weight: node.weight
    })
  end

  def parse(raw) when is_list(raw) do
    if Keyword.keyword?(raw), do: parse(Map.new(raw)), else: {:error, :invalid_relay_node}
  end

  def parse(raw) when is_map(raw) do
    with {:ok, relay_id} <- validate_relay_id(fetch_field(raw, :relay_id)),
         {:ok, allocate_url} <- validate_http_url(fetch_field(raw, :allocate_url), true),
         {:ok, connect_url} <- validate_connect_url(fetch_field(raw, :connect_url), true),
         {:ok, health_url} <- resolve_health_url(fetch_field(raw, :health_url), allocate_url),
         {:ok, enabled} <- validate_enabled(fetch_field(raw, :enabled)),
         {:ok, weight} <- validate_weight(fetch_field(raw, :weight)) do
      {:ok,
       %__MODULE__{
         relay_id: relay_id,
         allocate_url: allocate_url,
         connect_url: connect_url,
         health_url: health_url,
         enabled: enabled,
         weight: weight
       }}
    end
  end

  def parse(_), do: {:error, :invalid_relay_node}

  defp load_legacy_single_node do
    relay_id = Application.fetch_env!(:world, :default_relay_id)
    allocate_url = Application.get_env(:world, :default_relay_allocate_url)
    connect_url = Application.get_env(:world, :default_relay_connect_url)
    health_url = Application.get_env(:world, :default_relay_health_url)

    with {:ok, id} <- validate_relay_id(relay_id),
         {:ok, alloc} <- validate_http_url(allocate_url, false),
         {:ok, conn} <- validate_connect_url(connect_url, false),
         {:ok, health} <- resolve_health_url(health_url, alloc) do
      {:ok,
       [
         %__MODULE__{
           relay_id: id,
           allocate_url: alloc,
           connect_url: conn,
           health_url: health,
           enabled: true,
           weight: @default_weight
         }
       ]}
    end
  end

  defp fetch_field(map, key) do
    cond do
      Map.has_key?(map, key) -> Map.get(map, key)
      Map.has_key?(map, Atom.to_string(key)) -> Map.get(map, Atom.to_string(key))
      true -> :missing
    end
  end

  defp validate_relay_id(id) when is_binary(id) do
    trimmed = String.trim(id)

    if trimmed != "" and byte_size(trimmed) <= @max_relay_id_bytes and
         Regex.match?(~r/\A[A-Za-z0-9._-]+\z/, trimmed) do
      {:ok, trimmed}
    else
      {:error, {:invalid_relay_id, id}}
    end
  end

  defp validate_relay_id(other), do: {:error, {:invalid_relay_id, other}}

  defp validate_http_url(val, false) when val in [:missing, nil, ""], do: {:ok, nil}

  defp validate_http_url(val, true) when val in [:missing, nil, ""],
    do: {:error, :missing_allocate_url}

  defp validate_http_url(url, _required) when is_binary(url) do
    trimmed = String.trim(url)

    with false <- Regex.match?(~r/[\s\x00-\x1F\x7F]/, trimmed),
         {:ok,
          %URI{scheme: scheme, host: host, port: port, userinfo: nil, query: nil, fragment: nil}}
         when scheme in ["http", "https"] and is_binary(host) and host != "" and
                is_integer(port) and port in 1..65_535 <-
           URI.new(trimmed) do
      {:ok, trimmed}
    else
      _ -> {:error, {:invalid_http_url, url}}
    end
  end

  defp validate_http_url(other, _required), do: {:error, {:invalid_http_url, other}}

  defp validate_connect_url(val, false) when val in [:missing, nil, ""], do: {:ok, nil}

  defp validate_connect_url(val, true) when val in [:missing, nil, ""],
    do: {:error, :missing_connect_url}

  defp validate_connect_url(url, _required) when is_binary(url) do
    trimmed = String.trim(url)

    if trimmed != "" and not Regex.match?(~r/[\s\x00-\x1F\x7F]/, trimmed) do
      {:ok, trimmed}
    else
      {:error, {:invalid_connect_url, url}}
    end
  end

  defp validate_connect_url(other, _required), do: {:error, {:invalid_connect_url, other}}

  defp resolve_health_url(val, nil) when val in [:missing, nil, ""], do: {:ok, nil}

  defp resolve_health_url(val, allocate_url) when val in [:missing, nil, ""] do
    case URI.new(allocate_url) do
      {:ok, %URI{scheme: scheme, host: host, port: port}}
      when scheme in ["http", "https"] and is_binary(host) and host != "" and
             is_integer(port) and port in 1..65_535 ->
        {:ok, URI.to_string(%URI{scheme: scheme, host: host, port: port, path: "/health"})}

      _ ->
        {:error, {:invalid_http_url, allocate_url}}
    end
  end

  defp resolve_health_url(raw_health_url, _allocate_url) do
    validate_http_url(raw_health_url, true)
  end

  defp validate_enabled(:missing), do: {:ok, true}
  defp validate_enabled(nil), do: {:ok, true}
  defp validate_enabled(v) when is_boolean(v), do: {:ok, v}
  defp validate_enabled(other), do: {:error, {:invalid_enabled, other}}

  defp validate_weight(:missing), do: {:ok, @default_weight}
  defp validate_weight(nil), do: {:ok, @default_weight}

  defp validate_weight(w) when is_integer(w) and w >= 1 and w <= @max_weight do
    {:ok, w}
  end

  defp validate_weight(other), do: {:error, {:invalid_weight, other}}
end
