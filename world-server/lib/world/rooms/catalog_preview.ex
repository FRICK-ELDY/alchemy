defmodule World.Rooms.CatalogPreview do
  @moduledoc """
  Validation and defense-in-depth sanitization for optional Room catalog preview fields
  (`display_name` and `description` · s-991).

  Guarantees:
  - `parse_display_name/1` and `parse_description/1` accept `nil` (absent / JSON null) or a
    UTF-8 binary, strip C0/C1/DEL and BiDi format control characters, normalize whitespace
    control characters (`\\r`, `\\n`, `\\t`) into single spaces, trim, map blank strings to `nil`,
    and reject non-string values or inputs exceeding the configured character / byte limits.
  - `sanitize_for_catalog/2` applies the same control-character stripping and length truncation
    on read so even directly written DB values never emit control characters or unbounded strings
    into catalog or session-summary JSON.

  Non-guarantees:
  - Content moderation, profanity filtering, HTML/Markdown rendering (plain-text contract), or
    multi-language translation.
  """

  @max_display_name_chars 64
  @max_description_chars 160
  # Early byte-size guard before grapheme/codepoint processing (DoS protection).
  @max_raw_bytes 4_096

  alias World.AssetUri

  @doc "Maximum character length allowed for `display_name`."
  @spec max_display_name_chars() :: pos_integer()
  def max_display_name_chars, do: @max_display_name_chars

  @doc "Maximum character length allowed for `description`."
  @spec max_description_chars() :: pos_integer()
  def max_description_chars, do: @max_description_chars

  @doc """
  Validate and normalize an optional `thumbnail_uri` from `POST /api/v1/rooms` (s-992).

  Delegates to `World.AssetUri.normalize/1` (matching `protocol/src/asset_uri.rs` shared vectors).
  Accepts only `nil` (or blank string → `nil`) or a valid `alch://[public-dns-host]/blob/<64-hex>`
  URI. Rejects arbitrary external URLs (`http://`, `https://`, `data:`, etc.), IPv4/IPv6 literals,
  single-label hosts, reserved/private TLDs, credentials, ports, queries, fragments, and bad hashes.
  """
  @spec parse_thumbnail_uri(term()) :: {:ok, String.t() | nil} | {:error, :invalid_thumbnail_uri}
  def parse_thumbnail_uri(nil), do: {:ok, nil}

  def parse_thumbnail_uri(value) when is_binary(value) do
    if String.valid?(value) do
      value |> String.trim() |> normalize_trimmed_thumbnail_uri()
    else
      {:error, :invalid_thumbnail_uri}
    end
  end

  def parse_thumbnail_uri(_other), do: {:error, :invalid_thumbnail_uri}

  defp normalize_trimmed_thumbnail_uri(""), do: {:ok, nil}

  defp normalize_trimmed_thumbnail_uri(trimmed) do
    case AssetUri.normalize(trimmed) do
      {:ok, ""} -> {:ok, nil}
      {:ok, normalized} -> {:ok, normalized}
      {:error, _} -> {:error, :invalid_thumbnail_uri}
    end
  end

  @doc """
  Defense-in-depth sanitizer for catalog / session-summary `thumbnail_uri` output (s-992).
  Returns a normalized `alch://` blob URI or `nil`.
  """
  @spec sanitize_thumbnail_uri_for_catalog(term()) :: String.t() | nil
  def sanitize_thumbnail_uri_for_catalog(value) when is_binary(value) do
    case parse_thumbnail_uri(value) do
      {:ok, normalized} -> normalized
      {:error, _} -> nil
    end
  end

  def sanitize_thumbnail_uri_for_catalog(_), do: nil

  @doc """
  Validate and normalize an optional `display_name` from `POST /api/v1/rooms`.
  """
  @spec parse_display_name(term()) :: {:ok, String.t() | nil} | {:error, :invalid_display_name}
  def parse_display_name(value) do
    parse_field(value, @max_display_name_chars, :invalid_display_name)
  end

  @doc """
  Validate and normalize an optional `description` from `POST /api/v1/rooms`.
  """
  @spec parse_description(term()) :: {:ok, String.t() | nil} | {:error, :invalid_description}
  def parse_description(value) do
    parse_field(value, @max_description_chars, :invalid_description)
  end

  @doc """
  Defense-in-depth sanitizer for catalog / session-summary output.
  Strips control/BiDi characters, collapses whitespace, maps blank or non-binary values to `nil`,
  and truncates to `max_chars` characters.
  """
  @spec sanitize_for_catalog(term(), pos_integer()) :: String.t() | nil
  def sanitize_for_catalog(nil, _max_chars), do: nil

  def sanitize_for_catalog(value, max_chars)
      when is_binary(value) and is_integer(max_chars) and max_chars > 0 do
    if String.valid?(value) do
      case normalize_text(value) do
        "" -> nil
        clean -> truncate_chars(clean, max_chars)
      end
    else
      nil
    end
  end

  def sanitize_for_catalog(_, _), do: nil

  defp parse_field(nil, _max_chars, _err), do: {:ok, nil}

  defp parse_field(value, max_chars, err) when is_binary(value) do
    cond do
      byte_size(value) > @max_raw_bytes ->
        {:error, err}

      not String.valid?(value) ->
        {:error, err}

      true ->
        clean = normalize_text(value)

        cond do
          clean == "" -> {:ok, nil}
          String.length(clean) > max_chars -> {:error, err}
          true -> {:ok, clean}
        end
    end
  end

  defp parse_field(_other, _max_chars, err), do: {:error, err}

  defp normalize_text(text) do
    text
    |> String.to_charlist()
    |> Enum.flat_map(&clean_codepoint/1)
    |> List.to_string()
    |> String.replace(~r/\s+/u, " ")
    |> String.trim()
  end

  # Whitespace control characters become spaces; other C0/C1/DEL and BiDi controls are dropped.
  defp clean_codepoint(cp) when cp in [?\n, ?\r, ?\t], do: [?\s]
  defp clean_codepoint(cp) when cp <= 0x1F or cp == 0x7F, do: []
  defp clean_codepoint(cp) when cp >= 0x80 and cp <= 0x9F, do: []

  defp clean_codepoint(cp)
       when cp in [0x061C, 0x200E, 0x200F, 0x2028, 0x2029] or
              (cp >= 0x202A and cp <= 0x202E) or
              (cp >= 0x2066 and cp <= 0x2069),
       do: []

  defp clean_codepoint(cp), do: [cp]

  defp truncate_chars(clean, max_chars) do
    if String.length(clean) <= max_chars do
      clean
    else
      String.slice(clean, 0, max_chars) |> String.trim_trailing()
    end
  end
end
