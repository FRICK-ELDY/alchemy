defmodule World.Federation.Endpoint do
  @moduledoc """
  Strict URL and origin validation for federation peer endpoints (s-1115).

  Guarantees:
  - Accepts only `https://` URLs by default; `http://` is rejected unless
    `:world, :federation_allow_insecure_local_endpoints` is explicitly `true`
    **and** the host is a local/lab loopback or single-label Docker service host
    (`localhost`, `127.0.0.1`, `::1`, or a Docker-internal service name like `world` / `lab-b-world`).
  - Always rejects userinfo (`user:pass@`), query strings, fragments, empty hosts,
    invalid ports, control characters, and (in public mode) IP literals, private/link-local
    addresses, single-label hosts, and reserved TLDs (`.local`, `.localhost`, `.internal`, `.arpa`).
  - `origin_key/1` produces a canonical `{scheme, lowercase_host, effective_port}` tuple
    for strict origin matching between a peer's registered `entry_endpoint` and exported
    exhibit `entry_endpoint` values.

  Non-guarantees:
  - DNS resolution checks (DNS rebinding / dynamic private IP resolution are transport/egress
    concerns; public mode blocks IP literals and reserved/local TLDs syntactically).
  """

  @reserved_tlds MapSet.new(["local", "localhost", "internal", "arpa", "home", "lan"])
  @label_regex ~r/\A[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\z/
  @all_digits_regex ~r/\A[0-9]+\z/
  @max_url_bytes 512

  @type origin_key :: {String.t(), String.t(), pos_integer()}

  @doc """
  Validates and normalizes a federation endpoint URL (`exhibit_endpoint` or `entry_endpoint`).

  Options:
  - `:allow_path` (default `false`): when `false` (`entry_endpoint`), path must be empty or `"/"`.
    When `true` (`exhibit_endpoint`), a clean absolute path without `..` segments is permitted.
  - `:allow_insecure_local` (default from `:world, :federation_allow_insecure_local_endpoints`,
    which defaults to `false`).
  """
  @spec validate_url(term(), keyword()) :: {:ok, String.t()} | {:error, :invalid_endpoint}
  def validate_url(url, opts \\ [])

  def validate_url(url, opts) when is_binary(url) and is_list(opts) do
    trimmed = String.trim(url)

    allow_path? = Keyword.get(opts, :allow_path, false)

    allow_insecure_local? =
      Keyword.get(
        opts,
        :allow_insecure_local,
        Application.get_env(:world, :federation_allow_insecure_local_endpoints, false) == true
      )

    with :ok <- check_raw_url(trimmed),
         %URI{} = uri <- URI.parse(trimmed),
         {:ok, scheme} <- validate_scheme(uri.scheme, allow_insecure_local?),
         :ok <- reject_userinfo_query_fragment(uri),
         {:ok, host} <- validate_host(uri.host, scheme, allow_insecure_local?),
         {:ok, port} <- validate_port(uri.port, scheme),
         {:ok, path} <- validate_path(uri.path, allow_path?) do
      {:ok, format_url(scheme, host, port, path)}
    else
      _ -> {:error, :invalid_endpoint}
    end
  end

  def validate_url(_, _), do: {:error, :invalid_endpoint}

  @doc """
  Extracts a canonical `{scheme, host, port}` origin tuple from a validated endpoint URL.
  """
  @spec origin_key(term(), keyword()) :: {:ok, origin_key()} | {:error, :invalid_endpoint}
  def origin_key(url, opts \\ [])

  def origin_key(url, opts) when is_binary(url) and is_list(opts) do
    with {:ok, normalized} <- validate_url(url, Keyword.put(opts, :allow_path, true)) do
      %URI{scheme: scheme, host: host, port: port} = URI.parse(normalized)
      effective_port = port || default_port(scheme)
      {:ok, {scheme, String.downcase(host), effective_port}}
    end
  end

  def origin_key(_, _), do: {:error, :invalid_endpoint}

  @doc """
  Returns `true` iff both URLs are valid endpoints sharing the exact same `{scheme, host, port}` origin.
  """
  @spec same_origin?(term(), term(), keyword()) :: boolean()
  def same_origin?(a, b, opts \\ []) do
    with {:ok, oa} <- origin_key(a, opts),
         {:ok, ob} <- origin_key(b, opts) do
      oa == ob
    else
      _ -> false
    end
  end

  defp check_raw_url(""), do: {:error, :empty}

  defp check_raw_url(s) do
    cond do
      byte_size(s) > @max_url_bytes -> {:error, :too_long}
      not String.valid?(s) -> {:error, :invalid_utf8}
      String.contains?(s, ["\r", "\n", "\t", " ", "\\"]) -> {:error, :bad_chars}
      true -> :ok
    end
  end

  defp validate_scheme("https", _allow_local?), do: {:ok, "https"}
  defp validate_scheme("http", true), do: {:ok, "http"}
  defp validate_scheme(_, _), do: {:error, :invalid_scheme}

  defp reject_userinfo_query_fragment(%URI{userinfo: nil, query: nil, fragment: nil}), do: :ok
  defp reject_userinfo_query_fragment(_), do: {:error, :forbidden_uri_part}

  defp validate_host(nil, _scheme, _allow_local?), do: {:error, :missing_host}
  defp validate_host("", _scheme, _allow_local?), do: {:error, :missing_host}

  defp validate_host(raw_host, scheme, allow_local?) when is_binary(raw_host) do
    host = String.downcase(raw_host)

    cond do
      byte_size(host) > 253 ->
        {:error, :host_too_long}

      scheme == "http" ->
        if allow_local? and local_lab_host?(host) do
          {:ok, host}
        else
          {:error, :insecure_non_local_host}
        end

      # https://
      allow_local? and local_lab_host?(host) ->
        {:ok, host}

      public_dns_host?(host) ->
        {:ok, host}

      true ->
        {:error, :invalid_host}
    end
  end

  defp local_lab_host?("localhost"), do: true
  defp local_lab_host?("127.0.0.1"), do: true
  defp local_lab_host?("::1"), do: true
  defp local_lab_host?("host.docker.internal"), do: true

  defp local_lab_host?(host) do
    # Single-label Docker Compose service host (e.g. "world", "lab-b-world")
    not String.contains?(host, ".") and Regex.match?(@label_regex, host)
  end

  defp public_dns_host?(host) do
    labels = String.split(host, ".")

    case labels do
      [_single] ->
        false

      [_ | _] ->
        tld = List.last(labels)

        Enum.all?(labels, &valid_label?/1) and
          not ip_literal?(host) and
          not Regex.match?(@all_digits_regex, tld) and
          not MapSet.member?(@reserved_tlds, tld)
    end
  end

  defp valid_label?(label) do
    byte_size(label) in 1..63 and Regex.match?(@label_regex, label)
  end

  defp ip_literal?(host) do
    case :inet.parse_address(String.to_charlist(host)) do
      {:ok, _} -> true
      {:error, _} -> false
    end
  end

  defp validate_port(nil, scheme), do: {:ok, default_port(scheme)}
  defp validate_port(port, _scheme) when is_integer(port) and port in 1..65_535, do: {:ok, port}
  defp validate_port(_, _), do: {:error, :invalid_port}

  defp validate_path(nil, _allow_path?), do: {:ok, ""}
  defp validate_path("", _allow_path?), do: {:ok, ""}
  defp validate_path("/", false), do: {:ok, ""}
  defp validate_path(_other, false), do: {:error, :path_not_allowed}

  defp validate_path("/" <> _ = path, true) do
    segments = String.split(path, "/", trim: true)

    if Enum.any?(segments, &(&1 in [".", ".."])) do
      {:error, :path_traversal}
    else
      {:ok, String.trim_trailing(path, "/")}
    end
  end

  defp validate_path(_, true), do: {:error, :invalid_path}

  defp default_port("https"), do: 443
  defp default_port("http"), do: 80

  defp format_url(scheme, host, port, path) do
    formatted_host = if String.contains?(host, ":"), do: "[#{host}]", else: host

    port_suffix =
      if port == default_port(scheme) do
        ""
      else
        ":#{port}"
      end

    "#{scheme}://#{formatted_host}#{port_suffix}#{path}"
  end
end
