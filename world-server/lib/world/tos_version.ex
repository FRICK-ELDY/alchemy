defmodule World.TosVersion do
  @moduledoc """
  Terms-of-Service version gate on Room Token / Allocation issue (x014a).

  Compares the auth-server access JWT `tos_version` claim (the version the user last agreed
  to) with this world's configured `:required_tos_version`.

  Guarantees (`authorize/1`):
  - JWT present, claim equals the required version → `:ok`.
  - JWT present, claim missing / non-string / different → `{:error, :tos_reconsent_required}`.
  - `:required_tos_version` unset or not a non-empty string → `{:error, :tos_reconsent_required}`
    for every JWT (a misconfigured gate refuses, it never silently opens).
  - No JWT (`nil` claims) is `:ok` **only** while `:allow_anon_tokens` is true; otherwise it is
    refused (the auth plug already rejects such requests, this is the second lock).

  Non-guarantees:
  - Room Tokens already issued are not revoked here (they expire by TTL / next re-issue).
  - Only token issue is gated; this module does not authenticate the JWT (the plug does).
  - Anonymous callers (dev/test escape hatch, no identity → no consent to check) are not gated;
    production keeps anon tokens off.
  - The comparison is exact string equality, not an ordering: a *newer* claim than the required
    version is refused too (publish order: auth first, then world — see trust-boundary.md).
  """

  @type claims :: map() | nil

  @spec authorize(claims() | term()) :: :ok | {:error, :tos_reconsent_required}
  def authorize(nil) do
    if Application.get_env(:world, :allow_anon_tokens, false) do
      :ok
    else
      {:error, :tos_reconsent_required}
    end
  end

  def authorize(%{} = claims) do
    case {required(), Map.get(claims, "tos_version")} do
      {required, agreed} when is_binary(required) and required != "" and agreed == required ->
        :ok

      _ ->
        {:error, :tos_reconsent_required}
    end
  end

  def authorize(_other), do: {:error, :tos_reconsent_required}

  @doc "Configured required version, or `nil` when unset / malformed."
  @spec required() :: String.t() | nil
  def required do
    case Application.get_env(:world, :required_tos_version) do
      version when is_binary(version) and version != "" -> version
      _ -> nil
    end
  end
end
