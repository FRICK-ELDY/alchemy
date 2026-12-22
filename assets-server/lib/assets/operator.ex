defmodule Assets.Operator do
  @moduledoc """
  Self-declared operator identity configuration for `assets-server` (s-966).

  Shares the same validation contract as `Auth.Operator` (s-963).

  ## Guarantees

  - Reads operator settings (`OPERATOR_ID`, `OPERATOR_DISPLAY_NAME`,
    `OPERATOR_HANDLE_DOMAIN`) at startup and validates them via `validate_config!/0`
    during application startup.
  - Fails fast (`ArgumentError`) if any value violates the format rules below or if
    only a subset (1 or 2) of the 3 settings is configured.
  - Allows startup as unconfigured (`info/0` returns `nil`) when all 3 settings are
    unset so existing local development and tests continue to work without operator
    configuration.
  - Enforces the following rules when configured:
    - `operator_id`: valid UUID (normalized to lowercase canonical UUID).
    - `display_name`: non-empty string after trimming.
    - `handle_domain`: lowercase ASCII DNS name with at least 2 labels, each label
      1..63 bytes of `a-z` / `0-9` / `-` neither starting nor ending with `-`, total
      length at most 253 bytes. Rejects schemes (`://`), `/` (including trailing `/`),
      ports (`:`), uppercase letters, IP addresses, and reserved leading labels
      (`auth`, `world`, `assets`, `relay`, `www`).
  - Does not alter `spawn_ticket_issuer` (`alchemy-assets`) or any JWT/Origin Cert
    verification contract, and never attaches a `verified` or official endorsement flag.

  ## Non-guarantees

  - Mechanical DNS or domain ownership verification, or official endorsement flags.
  - Client-side pre-connect cross-check against `assets-server` (deferred to registry
    follow-up; s-966 Client checks Auth and World only).
  """

  @type t :: %{
          operator_id: String.t(),
          display_name: String.t(),
          handle_domain: String.t()
        }

  @type validation_error ::
          :invalid_operator_config
          | :incomplete_operator_config
          | :invalid_operator_id
          | :invalid_display_name
          | :invalid_handle_domain
          | {:reserved_leading_label, String.t()}

  @allowed_keys [:operator_id, :display_name, :handle_domain]
  @reserved_leading_labels ~w(auth world assets relay www)
  @label_regex ~r/\A[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\z/
  @all_digits_regex ~r/\A[0-9]+\z/
  @max_domain_bytes 253

  @doc """
  Returns the validated operator identity map, or `nil` when unconfigured.
  """
  @spec info() :: t() | nil
  def info do
    Application.get_env(:assets, :operator)
  end

  @doc """
  Returns `true` if operator identity settings are configured.
  """
  @spec configured?() :: boolean()
  def configured?, do: not is_nil(info())

  @doc """
  Validates `:assets, :operator` application config and stores the normalized map.

  Raises `ArgumentError` on partial or invalid configuration (fail-fast at startup).
  """
  @spec validate_config!() :: :ok
  def validate_config! do
    case parse(Application.get_env(:assets, :operator)) do
      {:ok, validated} ->
        Application.put_env(:assets, :operator, validated)
        :ok

      {:error, reason} ->
        raise ArgumentError, format_error(reason)
    end
  end

  @doc """
  Reads `OPERATOR_ID`, `OPERATOR_DISPLAY_NAME`, and `OPERATOR_HANDLE_DOMAIN` using
  `env_fun` (default: `System.get_env/1`) and validates them.
  """
  @spec from_env((String.t() -> String.t() | nil)) ::
          {:ok, t() | nil} | {:error, validation_error()}
  def from_env(env_fun \\ &System.get_env/1) when is_function(env_fun, 1) do
    parse(%{
      operator_id: env_fun.("OPERATOR_ID"),
      display_name: env_fun.("OPERATOR_DISPLAY_NAME"),
      handle_domain: env_fun.("OPERATOR_HANDLE_DOMAIN")
    })
  end

  @doc """
  Validates raw operator configuration (`nil` or map with `:operator_id`,
  `:display_name`, `:handle_domain`).
  """
  @spec parse(term()) :: {:ok, t() | nil} | {:error, validation_error()}
  def parse(nil), do: {:ok, nil}

  def parse(config) when is_map(config) do
    if Enum.all?(Map.keys(config), &(&1 in @allowed_keys)) do
      parse_allowed_map(config)
    else
      {:error, :invalid_operator_config}
    end
  end

  def parse(_other), do: {:error, :invalid_operator_config}

  defp parse_allowed_map(config) do
    id = Map.get(config, :operator_id)
    name = Map.get(config, :display_name)
    domain = Map.get(config, :handle_domain)

    values = [id, name, domain]

    cond do
      Enum.all?(values, &unset?/1) ->
        {:ok, nil}

      Enum.any?(values, &unset?/1) ->
        {:error, :incomplete_operator_config}

      true ->
        with {:ok, validated_id} <- validate_operator_id(id),
             {:ok, validated_name} <- validate_display_name(name),
             {:ok, validated_domain} <- validate_handle_domain(domain) do
          {:ok,
           %{
             operator_id: validated_id,
             display_name: validated_name,
             handle_domain: validated_domain
           }}
        end
    end
  end

  defp unset?(nil), do: true
  defp unset?(""), do: true
  defp unset?(_), do: false

  defp validate_operator_id(id) when is_binary(id) do
    case Ecto.UUID.cast(id) do
      {:ok, normalized} -> {:ok, normalized}
      :error -> {:error, :invalid_operator_id}
    end
  end

  defp validate_operator_id(_), do: {:error, :invalid_operator_id}

  defp validate_display_name(name) when is_binary(name) do
    trimmed = String.trim(name)

    if trimmed == "" do
      {:error, :invalid_display_name}
    else
      {:ok, trimmed}
    end
  end

  defp validate_display_name(_), do: {:error, :invalid_display_name}

  defp validate_handle_domain(domain) when is_binary(domain) do
    if domain == "" or byte_size(domain) > @max_domain_bytes do
      {:error, :invalid_handle_domain}
    else
      validate_domain_labels(domain, String.split(domain, "."))
    end
  end

  defp validate_handle_domain(_), do: {:error, :invalid_handle_domain}

  defp validate_domain_labels(domain, [first | rest] = labels) when rest != [] do
    tld = List.last(labels)

    cond do
      not Enum.all?(labels, &valid_label?/1) ->
        {:error, :invalid_handle_domain}

      first in @reserved_leading_labels ->
        {:error, {:reserved_leading_label, first}}

      ip_address?(domain) or Regex.match?(@all_digits_regex, tld) ->
        {:error, :invalid_handle_domain}

      true ->
        {:ok, domain}
    end
  end

  defp validate_domain_labels(_domain, _labels), do: {:error, :invalid_handle_domain}

  defp valid_label?(label) do
    byte_size(label) in 1..63 and Regex.match?(@label_regex, label)
  end

  defp ip_address?(domain) do
    case :inet.parse_address(String.to_charlist(domain)) do
      {:ok, _} -> true
      {:error, _} -> false
    end
  end

  defp format_error(:incomplete_operator_config) do
    "OPERATOR_ID, OPERATOR_DISPLAY_NAME, and OPERATOR_HANDLE_DOMAIN must all be set together or all unset."
  end

  defp format_error(:invalid_operator_id) do
    "OPERATOR_ID must be a valid UUID."
  end

  defp format_error(:invalid_display_name) do
    "OPERATOR_DISPLAY_NAME must be a non-empty string."
  end

  defp format_error({:reserved_leading_label, label}) do
    "OPERATOR_HANDLE_DOMAIN must not start with reserved label #{inspect(label)} " <>
      "(forbidden: #{Enum.join(@reserved_leading_labels, ", ")})."
  end

  defp format_error(:invalid_handle_domain) do
    "OPERATOR_HANDLE_DOMAIN must be a lowercase ASCII DNS domain (2+ labels, <= 253 chars, " <>
      "a-z/0-9/- without leading/trailing '-', no scheme/path/port/IP)."
  end

  defp format_error(:invalid_operator_config) do
    "Invalid :assets, :operator configuration."
  end
end
