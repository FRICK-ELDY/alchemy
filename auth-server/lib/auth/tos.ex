defmodule Auth.Tos do
  @moduledoc """
  Currently published Terms of Service version (x014a).

  Guarantees: `current_version/0` and `current_url/0` read the **same** config pair
  (`:tos_version` / `:tos_url`), so a published version always travels with its
  version-fixed URL. Re-consent (`Auth.Accounts.accept_tos/2`) binds to the version the
  client presented: it never records a different (newer) version on the user's behalf.

  Non-guarantees: the URL is not fetched or validated here; this module does not decide
  whether a given user must re-consent (world compares JWT `tos_version` against its own
  `required_tos_version`).
  """

  @type info :: %{tos_version: String.t(), tos_url: String.t()}

  @spec current_version() :: String.t()
  def current_version, do: Application.fetch_env!(:auth, :tos_version)

  @spec current_url() :: String.t()
  def current_url, do: Application.fetch_env!(:auth, :tos_url)

  @spec info() :: info()
  def info, do: %{tos_version: current_version(), tos_url: current_url()}

  @doc """
  Whether `claim` is an acceptable `tos_version` JWT claim / presented version:
  a non-empty, trimmed-equal string within 64 bytes.
  """
  @spec valid_version?(term()) :: boolean()
  def valid_version?(value) when is_binary(value) do
    value != "" and value == String.trim(value) and byte_size(value) <= 64
  end

  def valid_version?(_), do: false
end
