defmodule Assets.Blobs do
  @moduledoc """
  Blob upload/download facade with quota reservation (x003f / x0074) and BlobGrant ledger (x004f).

  Flow: reserve (short TX + `quota_reservations` row) → CAS.put outside TX →
  finalize meta + owned grant + used. Failure after reserve releases the
  reservation row and `reserved_bytes` only. CAS bytes are never deleted on
  compensate — concurrent same-blake3 PUT (cross-owner PoP) must not race on
  delete. Orphan bytes without CasObject rows are reaped by `Assets.CAS.OrphanGc`
  after grace (x0074), not by compensate.

  GET (x006c / x006f / x00cb): gated by BlobGrant for auth_sub, a covering
  PlaceRead JWT (x006b), **or** RepoRead (`vcs_repo_blobs` of a readable repo).
  CasObject holds bytes meta only (no `access` column).
  HTTP local GET ignores CasObject.mime for Content-Type — always
  `application/octet-stream` + nosniff (x008b). Inventory path
  (`POST /api/v1/inventory/blobs`) is an HTTP-boundary alias that uses the same
  upload (x0054 / x006f).

  Prefab / Vcs **save** child Grant checks (x007f / x00b4) go through
  `assert_grant/2` and `assert_child_grants/2` — shared by Drive and Vcs.
  ItemRef `repo_rev` uses RepoRead membership instead (x00cb).

  Submodules:
  - `Assets.Blobs.Upload` — quarantine, reserve, CAS put, finalize/compensate, orphan notes
  - `Assets.Blobs.Fetch` — read authorization (`BlobGrant` / `PlaceRead` / `RepoRead`) and CAS retrieval
  - `Assets.Blobs.Quota` — per-owner `QuotaLedger` and `QuotaReservation` persistence
  """

  alias Assets.Blobs.BlobGrant
  alias Assets.Blobs.CasObject
  alias Assets.Blobs.Fetch
  alias Assets.Blobs.Quota
  alias Assets.Blobs.Upload
  alias Assets.Repo

  @doc "Compute lowercase hex BLAKE3 digest for `data`."
  @spec blake3_hex(binary()) :: String.t()
  def blake3_hex(data) when is_binary(data) do
    Assets.Blake3.hash_hex(data)
  end

  @doc """
  Assert that `grantee_sub` holds a BlobGrant for `blake3`.

  Used by Drive / Vcs / ItemRef for payload and Prefab child checks (x007f / x00b4).
  """
  @spec assert_grant(String.t(), String.t()) :: :ok | {:error, :no_grant}
  def assert_grant(grantee_sub, blake3)
      when is_binary(grantee_sub) and is_binary(blake3) do
    case Repo.get_by(BlobGrant, grantee_sub: grantee_sub, blake3: blake3) do
      %BlobGrant{} -> :ok
      nil -> {:error, :no_grant}
    end
  end

  @doc """
  Assert BlobGrant for every Prefab / Vcs child blake3 (x00b4 / x007f).

  `children` are maps with a `:blake3` / `"blake3"` key (e.g. `Payload` children).
  Empty list succeeds (no children → nothing to authorize). First missing Grant
  or malformed child short-circuits with `{:error, :no_grant}` (fail-closed).
  """
  @spec assert_child_grants(String.t(), [map()]) :: :ok | {:error, :no_grant}
  def assert_child_grants(_grantee_sub, []), do: :ok

  def assert_child_grants(grantee_sub, children) when is_list(children) do
    Enum.reduce_while(children, :ok, fn child, :ok ->
      case grant_for_child(grantee_sub, child) do
        :ok -> {:cont, :ok}
        {:error, _} = err -> {:halt, err}
      end
    end)
  end

  defp grant_for_child(grantee_sub, child) do
    case child_blake3(child) do
      {:ok, blake3} -> assert_grant(grantee_sub, blake3)
      :error -> {:error, :no_grant}
    end
  end

  defp child_blake3(%{blake3: blake3}) when is_binary(blake3), do: {:ok, blake3}
  defp child_blake3(%{"blake3" => blake3}) when is_binary(blake3), do: {:ok, blake3}
  defp child_blake3(_), do: :error

  @doc """
  Upload bytes. Always issues an `:owned` BlobGrant for `owner_sub`.

  See `Assets.Blobs.Upload.upload/3`.
  """
  @spec upload(String.t(), binary(), String.t()) ::
          {:ok, CasObject.t(), :created | :existing} | {:error, term()}
  defdelegate upload(owner_sub, data, mime), to: Upload

  @doc false
  @spec release_reservation(String.t(), String.t(), non_neg_integer()) :: :ok
  defdelegate release_reservation(owner_sub, blake3, size), to: Upload

  @doc false
  @spec note_orphan_candidate(String.t()) :: :ok
  defdelegate note_orphan_candidate(blake3), to: Upload

  @doc """
  Resolve blob for HTTP GET: local proxies bytes; s3 returns a signed redirect URL (x001d).

  See `Assets.Blobs.Fetch.fetch/3`.
  """
  @spec fetch(String.t(), String.t()) ::
          {:ok, binary(), CasObject.t()}
          | {:redirect, String.t(), CasObject.t()}
          | {:error, :not_found | :forbidden | :presign_failed | :storage_unavailable}
  @spec fetch(String.t(), String.t(), keyword()) ::
          {:ok, binary(), CasObject.t()}
          | {:redirect, String.t(), CasObject.t()}
          | {:error, :not_found | :forbidden | :presign_failed | :storage_unavailable}
  defdelegate fetch(blake3, auth_sub, opts \\ []), to: Fetch

  @doc """
  Resolve blob for an external federated HTTP GET without local User Bearer (s-1116).

  See `Assets.Blobs.Fetch.fetch_federated/2`.
  """
  @spec fetch_federated(String.t()) ::
          {:ok, binary(), CasObject.t()}
          | {:error, :unauthorized | :forbidden | :not_found | :storage_unavailable}
  @spec fetch_federated(String.t(), keyword()) ::
          {:ok, binary(), CasObject.t()}
          | {:error, :unauthorized | :forbidden | :not_found | :storage_unavailable}
  defdelegate fetch_federated(blake3, opts \\ []), to: Fetch

  @doc "Return current quota usage for `owner_sub`. See `Assets.Blobs.Quota.quota/1`."
  @spec quota(String.t()) :: %{
          used_bytes: non_neg_integer(),
          reserved_bytes: non_neg_integer(),
          limit_bytes: pos_integer()
        }
  defdelegate quota(owner_sub), to: Quota
end
