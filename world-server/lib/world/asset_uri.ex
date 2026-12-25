defmodule World.AssetUri do
  @moduledoc """
  Federated Asset URI (`alch://`) parser, canonicalizer, and fail-closed validator (s-814).

  Guarantees:
  - Matches `alchemy-protocol/src/asset_uri.rs` via shared vectors in
    `protocol/testdata/asset_uri_vectors.json`.
  - Accepts only `""` (unset), `alch:///blob/<64-hex>`, or
    `alch://<public-dns-authority>/blob/<64-hex>` within `max_bytes/0` (256 bytes).
  - Rejects non-ASCII, control chars, whitespace, `%`, `?`, `#`, `@`, `\\`, ports, IPv4/IPv6
    literals, single-label hosts, trailing dots, and reserved/private TLDs.
  - Extracts `StaticMesh` (`kind = 19`, `prop_key = 1900`), `Texture2D`
    (`kind = 38`, `prop_key = 3800`), `AvatarRoot` (`kind = 46`, `prop_key = 4600`), and
    `AvatarWearer` (`kind = 47`, `prop_key = 4700`) blob BLAKE3 digests from scene component
    records for `World.PlaceHashes` and Save ownership-laundering quarantine.

  Non-guarantees:
  - DNS resolution or cross-domain HTTP asset fetching.
  - Runtime resolution of reserved `alch://.../vcs/...` URIs.
  """

  @max_bytes 256
  @scheme_prefix "alch://"
  @blob_path_prefix "/blob/"
  @kind_static_mesh 19
  @prop_static_mesh_asset_uri 1900
  @kind_texture_2d 38
  @prop_texture_2d_asset_uri 3800
  @kind_avatar_root 46
  @prop_avatar_asset_uri 4600
  @kind_avatar_wearer 47
  @prop_avatar_wearer_asset_uri 4700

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

  @type parsed :: :empty | {:blob, String.t() | nil, String.t()}

  @doc "Maximum UTF-8 byte length for an `alch://` Asset URI wire field."
  @spec max_bytes() :: pos_integer()
  def max_bytes, do: @max_bytes

  @doc "ComponentKind discriminant for `StaticMesh` (`19`)."
  @spec kind_static_mesh() :: pos_integer()
  def kind_static_mesh, do: @kind_static_mesh

  @doc "Component property key for `StaticMesh.asset_uri` (`1900`)."
  @spec prop_static_mesh_asset_uri() :: pos_integer()
  def prop_static_mesh_asset_uri, do: @prop_static_mesh_asset_uri

  @doc "ComponentKind discriminant for `Texture2D` (`38`)."
  @spec kind_texture_2d() :: pos_integer()
  def kind_texture_2d, do: @kind_texture_2d

  @doc "Component property key for `Texture2D.asset_uri` (`3800`)."
  @spec prop_texture_2d_asset_uri() :: pos_integer()
  def prop_texture_2d_asset_uri, do: @prop_texture_2d_asset_uri

  @doc "ComponentKind discriminant for `AvatarRoot` (`46`)."
  @spec kind_avatar_root() :: pos_integer()
  def kind_avatar_root, do: @kind_avatar_root

  @doc "Component property key for `AvatarRoot.asset_uri` (`4600`)."
  @spec prop_avatar_asset_uri() :: pos_integer()
  def prop_avatar_asset_uri, do: @prop_avatar_asset_uri

  @doc "ComponentKind discriminant for `AvatarWearer` (`47`)."
  @spec kind_avatar_wearer() :: pos_integer()
  def kind_avatar_wearer, do: @kind_avatar_wearer

  @doc "Component property key for `AvatarWearer.asset_uri` (`4700`)."
  @spec prop_avatar_wearer_asset_uri() :: pos_integer()
  def prop_avatar_wearer_asset_uri, do: @prop_avatar_wearer_asset_uri

  @doc "True iff `(kind, prop_key)` is a validated `alch://` Asset URI component property (`StaticMesh`, `Texture2D`, `AvatarRoot`, or `AvatarWearer`)."
  @spec asset_uri_prop?(term(), term()) :: boolean()
  def asset_uri_prop?(@kind_static_mesh, @prop_static_mesh_asset_uri), do: true
  def asset_uri_prop?(@kind_texture_2d, @prop_texture_2d_asset_uri), do: true
  def asset_uri_prop?(@kind_avatar_root, @prop_avatar_asset_uri), do: true
  def asset_uri_prop?(@kind_avatar_wearer, @prop_avatar_wearer_asset_uri), do: true
  def asset_uri_prop?(_, _), do: false

  @doc "Parse and validate an `alch://` Asset URI, returning canonical lowercase components."
  @spec parse(String.t()) :: {:ok, parsed()} | {:error, atom()}
  def parse(""), do: {:ok, :empty}

  def parse(input) when is_binary(input) do
    with :ok <- check_length(input),
         :ok <- check_allowed_chars(input),
         {:ok, rest} <- strip_scheme(input),
         {:ok, authority_raw, path} <- split_authority_and_path(rest),
         {:ok, authority} <- parse_authority(authority_raw),
         {:ok, digest} <- parse_blob_path(path) do
      {:ok, {:blob, authority, digest}}
    end
  end

  def parse(_), do: {:error, :invalid_asset_uri}

  @doc "Validate and canonicalize an `alch://` Asset URI (lowercases authority and 64-hex digest)."
  @spec normalize(String.t()) :: {:ok, String.t()} | {:error, atom()}
  def normalize(input) when is_binary(input) do
    case parse(input) do
      {:ok, :empty} ->
        {:ok, ""}

      {:ok, {:blob, nil, blake3}} ->
        {:ok, "#{@scheme_prefix}#{@blob_path_prefix}#{blake3}"}

      {:ok, {:blob, authority, blake3}} ->
        {:ok, "#{@scheme_prefix}#{authority}#{@blob_path_prefix}#{blake3}"}

      {:error, _} = err ->
        err
    end
  end

  def normalize(_), do: {:error, :invalid_asset_uri}

  @doc "True iff `input` is a valid `alch://` Asset URI."
  @spec valid?(term()) :: boolean()
  def valid?(input) when is_binary(input), do: match?({:ok, _}, parse(input))
  def valid?(_), do: false

  @doc "Extract canonical lowercase 64-hex BLAKE3 digest from a valid blob URI, or `:none`."
  @spec blob_blake3(String.t()) :: {:ok, String.t()} | :none | {:error, atom()}
  def blob_blake3(input) when is_binary(input) do
    case parse(input) do
      {:ok, :empty} -> :none
      {:ok, {:blob, _authority, blake3}} -> {:ok, blake3}
      {:error, _} = err -> err
    end
  end

  def blob_blake3(_), do: {:error, :invalid_asset_uri}

  @doc """
  Normalize a single `alch://` component prop hex payload (`StaticMesh.asset_uri`,
  `Texture2D.asset_uri`, `AvatarRoot.asset_uri`, or `AvatarWearer.asset_uri`:
  `value_hex` -> canonical UTF-8 hex).

  Fail-closed on malformed hex, invalid UTF-8, or invalid `alch://` URI.
  """
  @spec normalize_asset_uri_prop_hex(String.t()) :: {:ok, String.t()} | {:error, atom()}
  def normalize_asset_uri_prop_hex(hex) when is_binary(hex) and byte_size(hex) > @max_bytes * 2,
    do: {:error, :too_long}

  def normalize_asset_uri_prop_hex(hex) when is_binary(hex) do
    with {:ok, raw} <- Base.decode16(hex, case: :mixed),
         true <- String.valid?(raw),
         {:ok, canonical} <- normalize(raw) do
      {:ok, Base.encode16(canonical, case: :lower)}
    else
      false -> {:error, :invalid_asset_uri}
      :error -> {:error, :invalid_hex}
      {:error, _} = err -> err
    end
  end

  def normalize_asset_uri_prop_hex(_), do: {:error, :invalid_asset_uri}

  @doc """
  Alias for `normalize_asset_uri_prop_hex/1` retained for `StaticMesh.asset_uri` callers.
  """
  @spec normalize_static_mesh_prop_hex(String.t()) :: {:ok, String.t()} | {:error, atom()}
  def normalize_static_mesh_prop_hex(hex), do: normalize_asset_uri_prop_hex(hex)

  @doc """
  Extract sorted unique lowercase 64-hex BLAKE3 digests referenced by `StaticMesh` (`19`/`1900`),
  `Texture2D` (`38`/`3800`), `AvatarRoot` (`46`/`4600`), and `AvatarWearer` (`47`/`4700`)
  components.

  Other components and invalid/empty props are skipped (for PlaceHashes collection).
  """
  @spec asset_uri_blake3s_from_components(term()) :: [String.t()]
  def asset_uri_blake3s_from_components(components) when is_list(components) do
    components
    |> Enum.flat_map(&component_asset_uri_blake3s/1)
    |> Enum.uniq()
    |> Enum.sort()
  end

  def asset_uri_blake3s_from_components(_), do: []

  @doc """
  Extract sorted unique lowercase 64-hex BLAKE3 digests referenced by `StaticMesh` components.

  Non-StaticMesh components and invalid/empty props are skipped.
  """
  @spec static_mesh_blake3s_from_components(term()) :: [String.t()]
  def static_mesh_blake3s_from_components(components) when is_list(components) do
    components
    |> Enum.flat_map(&component_static_mesh_blake3s/1)
    |> Enum.uniq()
    |> Enum.sort()
  end

  def static_mesh_blake3s_from_components(_), do: []

  defp component_asset_uri_blake3s(comp) when is_map(comp) do
    kind = Map.get(comp, "kind") || Map.get(comp, :kind)
    props = Map.get(comp, "props") || Map.get(comp, :props)

    case {kind, props} do
      {@kind_static_mesh, list} when is_list(list) ->
        Enum.flat_map(list, &prop_asset_uri_blake3(&1, @prop_static_mesh_asset_uri))

      {@kind_texture_2d, list} when is_list(list) ->
        Enum.flat_map(list, &prop_asset_uri_blake3(&1, @prop_texture_2d_asset_uri))

      {@kind_avatar_root, list} when is_list(list) ->
        Enum.flat_map(list, &prop_asset_uri_blake3(&1, @prop_avatar_asset_uri))

      {@kind_avatar_wearer, list} when is_list(list) ->
        Enum.flat_map(list, &prop_asset_uri_blake3(&1, @prop_avatar_wearer_asset_uri))

      _ ->
        []
    end
  end

  defp component_asset_uri_blake3s(_), do: []

  defp component_static_mesh_blake3s(comp) when is_map(comp) do
    kind = Map.get(comp, "kind") || Map.get(comp, :kind)
    props = Map.get(comp, "props") || Map.get(comp, :props)

    if kind == @kind_static_mesh and is_list(props) do
      Enum.flat_map(props, &prop_asset_uri_blake3(&1, @prop_static_mesh_asset_uri))
    else
      []
    end
  end

  defp component_static_mesh_blake3s(_), do: []

  defp prop_asset_uri_blake3(prop, expected_key) when is_map(prop) do
    key = Map.get(prop, "prop_key") || Map.get(prop, :prop_key)
    hex = Map.get(prop, "value_hex") || Map.get(prop, :value_hex)

    with true <-
           key == expected_key and is_binary(hex) and
             byte_size(hex) <= @max_bytes * 2,
         {:ok, raw} <- Base.decode16(hex, case: :mixed),
         true <- String.valid?(raw),
         {:ok, blake3} <- blob_blake3(raw) do
      [blake3]
    else
      _ -> []
    end
  end

  defp prop_asset_uri_blake3(_, _), do: []

  defp check_length(input) when byte_size(input) <= @max_bytes, do: :ok
  defp check_length(_), do: {:error, :too_long}

  defp check_allowed_chars(input) do
    if allowed_ascii_bytes?(input), do: :ok, else: {:error, :invalid_chars}
  end

  defp allowed_ascii_bytes?(<<>>), do: true

  defp allowed_ascii_bytes?(<<b, rest::binary>>)
       when b >= 0x21 and b <= 0x7E and b not in [??, ?#, ?@, ?%, ?\\] do
    allowed_ascii_bytes?(rest)
  end

  defp allowed_ascii_bytes?(_), do: false

  defp strip_scheme(<<@scheme_prefix, rest::binary>>), do: {:ok, rest}
  defp strip_scheme(_), do: {:error, :invalid_scheme}

  defp split_authority_and_path(rest) do
    case :binary.match(rest, "/") do
      {idx, 1} ->
        authority = binary_part(rest, 0, idx)
        path = binary_part(rest, idx, byte_size(rest) - idx)
        {:ok, authority, path}

      :nomatch ->
        {:error, :unsupported_resource}
    end
  end

  defp parse_authority(""), do: {:ok, nil}

  defp parse_authority(authority) do
    lower = String.downcase(authority)

    if valid_public_dns_authority?(lower) do
      {:ok, lower}
    else
      {:error, :invalid_authority}
    end
  end

  defp valid_public_dns_authority?(authority) do
    byte_size(authority) in 1..253 and
      not String.starts_with?(authority, ".") and
      not String.ends_with?(authority, ".") and
      valid_dns_labels?(String.split(authority, "."))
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

  defp parse_blob_path(<<@blob_path_prefix, digest::binary>>) do
    if byte_size(digest) == 64 and Regex.match?(~r/\A[0-9a-fA-F]{64}\z/, digest) do
      {:ok, String.downcase(digest)}
    else
      {:error, :invalid_blake3_hex}
    end
  end

  defp parse_blob_path(_), do: {:error, :unsupported_resource}
end
