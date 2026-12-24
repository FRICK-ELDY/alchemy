defmodule Assets.Blobs.Fetch do
  @moduledoc """
  Blob read authorization (`BlobGrant`, `PlaceRead`, `RepoRead`) and CAS retrieval
  (local byte proxy or S3 presigned redirect).

  Guarantees:
  - Read requires an existing `CasObject` row and one of: `BlobGrant` for `auth_sub`,
    covering `PlaceRead` JWT (`opts[:place_read]`), or `RepoRead` membership.
  - Local I/O faults (distinct from `:not_found`) are logged and returned as
    `:storage_unavailable` (retryable 503) and counted in `cas_get_storage_errors_total`.

  Non-guarantees: upload / quota reservation (`Assets.Blobs.Upload`) or HTTP headers
  (`Content-Type: application/octet-stream` + `nosniff`, handled by the controller).

  Internal implementation unit for `Assets.Blobs`; external callers should use `Assets.Blobs`.
  """

  require Logger

  alias Assets.Blobs.BlobGrant
  alias Assets.Blobs.CasObject
  alias Assets.Blobs.PublicRead
  alias Assets.CAS
  alias Assets.CAS.S3, as: CasS3
  alias Assets.Metrics
  alias Assets.PlaceRead
  alias Assets.Repo

  @doc """
  Resolve blob for HTTP GET: local proxies bytes; s3 returns a signed redirect URL (x001d).

  `auth_sub` is required (x004f / x006c / x006f / x00cb). Read requires BlobGrant
  for `auth_sub`, covering PlaceRead via `opts[:place_read]` (x006b), **or**
  RepoRead membership in a readable repo's `vcs_repo_blobs` (x00cb).
  """
  @spec fetch(String.t(), String.t(), keyword()) ::
          {:ok, binary(), CasObject.t()}
          | {:redirect, String.t(), CasObject.t()}
          | {:error, :not_found | :forbidden | :presign_failed | :storage_unavailable}
  def fetch(blake3, auth_sub, opts \\ [])

  def fetch(blake3, auth_sub, opts)
      when is_binary(blake3) and is_binary(auth_sub) and is_list(opts) do
    t0 = System.monotonic_time(:millisecond)
    place_read = Keyword.get(opts, :place_read)

    result =
      case Repo.get(CasObject, blake3) do
        nil ->
          {:error, :not_found}

        %CasObject{} = object ->
          authorize_and_fetch(object, blake3, auth_sub, place_read)
      end

    Metrics.observe_ms(:cas_get_last_ms, System.monotonic_time(:millisecond) - t0)
    record_fetch_metrics(result)
    result
  end

  @doc """
  Resolve blob for an external federated HTTP GET without local User Bearer (s-1116).

  Guarantees:
  - Evaluates authorization **before** inspecting `CasObject` so unauthorized callers
    never learn blob existence.
  - Accepts only (1) an explicitly configured `PublicRead` blob (evaluated first so
    in-room clients carrying their home World's `X-Alchemy-Place-Read` can still fetch
    opted-in public blobs from peers without registering that World), or (2) an approved
    federated World `PlaceRead` JWT covering `blake3`.
  - Never returns a 302 redirect (clients fetching external authorities enforce `redirects(0)`).
  """
  @spec fetch_federated(String.t(), keyword()) ::
          {:ok, binary(), CasObject.t()}
          | {:error, :unauthorized | :forbidden | :not_found | :storage_unavailable}
  def fetch_federated(blake3, opts \\ [])

  def fetch_federated(blake3, opts) when is_binary(blake3) and is_list(opts) do
    t0 = System.monotonic_time(:millisecond)
    place_read = Keyword.get(opts, :place_read)

    result =
      with :ok <- authorize_federated_read(blake3, place_read) do
        case Repo.get(CasObject, String.downcase(blake3)) do
          nil -> {:error, :not_found}
          %CasObject{} = object -> fetch_federated_object(object, object.blake3)
        end
      end

    Metrics.observe_ms(:cas_get_last_ms, System.monotonic_time(:millisecond) - t0)
    record_fetch_metrics(result)
    result
  end

  defp authorize_federated_read(blake3, place_read) do
    cond do
      # Explicit public-read opt-in (ASSETS_PUBLIC_READ_BLAKE3S) takes precedence on the
      # credential-free federated path so in-room clients carrying their home World's
      # X-Alchemy-Place-Read can still fetch opted-in public blobs from peers that have
      # not registered that World in federated_worlds. (Invalid Authorization Bearer is
      # already rejected with 401 by AuthenticateBlobRead before reaching here.)
      PublicRead.public?(blake3) ->
        :ok

      is_binary(place_read) and byte_size(place_read) > 0 ->
        PlaceRead.authorize_federated_blake3(place_read, blake3)

      true ->
        {:error, :unauthorized}
    end
  end

  defp fetch_federated_object(object, blake3) do
    case Application.fetch_env!(:assets, :cas_backend) do
      :local -> fetch_local(object, blake3)
      # External clients enforce redirects(0); do not emit S3 presigned redirects on federated GET.
      :s3 -> {:error, :forbidden}
    end
  end

  defp authorize_and_fetch(%CasObject{} = object, blake3, auth_sub, place_read) do
    cond do
      has_blob_grant?(auth_sub, blake3) ->
        fetch_object(object, blake3)

      is_binary(place_read) and PlaceRead.allows_blake3?(place_read, auth_sub, blake3) ->
        fetch_object(object, blake3)

      # RepoRead: blake3 in a readable repo's vcs_repo_blobs (x00cb / §9.2).
      # `allows_blake3?` uses Repo.exists?/1; no per-request cache (revisit under load).
      Assets.RepoRead.allows_blake3?(auth_sub, blake3) ->
        fetch_object(object, blake3)

      true ->
        {:error, :forbidden}
    end
  end

  defp has_blob_grant?(grantee_sub, blake3) do
    match?(
      %BlobGrant{},
      Repo.get_by(BlobGrant, grantee_sub: grantee_sub, blake3: blake3)
    )
  end

  defp record_fetch_metrics({:ok, _, _}), do: Metrics.inc(:cas_get_total)
  defp record_fetch_metrics({:redirect, _, _}), do: Metrics.inc(:cas_get_total)
  # Expected authz denial is not an infra/get error.
  defp record_fetch_metrics({:error, :forbidden}), do: :ok
  defp record_fetch_metrics({:error, :unauthorized}), do: :ok

  # Storage faults are a subset of `cas_get_errors_total` (existing alerts keep firing);
  # `cas_get_storage_errors_total` separates retryable I/O faults from permanent misses.
  defp record_fetch_metrics({:error, :storage_unavailable}) do
    Metrics.inc(:cas_get_storage_errors_total)
    Metrics.inc(:cas_get_errors_total)
  end

  defp record_fetch_metrics({:error, _}), do: Metrics.inc(:cas_get_errors_total)

  defp fetch_object(object, blake3) do
    case Application.fetch_env!(:assets, :cas_backend) do
      :local -> fetch_local(object, blake3)
      :s3 -> fetch_s3_redirect(object, blake3)
    end
  end

  # Runs only after DB meta + read authorization (BlobGrant / PlaceRead / RepoRead) passed,
  # so neither outcome below widens who may learn the object exists.
  #
  # - `:not_found` — CasObject row exists but bytes are absent: permanent 404 (repairable
  #   by re-upload of the same bytes).
  # - anything else — I/O fault (eio / eacces / eisdir / ...): `:storage_unavailable`,
  #   surfaced as a retryable 503 and counted separately. Reason is logged, never returned.
  defp fetch_local(object, blake3) do
    case CAS.read(blake3) do
      {:ok, data} ->
        {:ok, data, object}

      {:error, :not_found} ->
        {:error, :not_found}

      {:error, reason} ->
        Logger.error(
          inspect(%{
            event: "assets.cas_local.read_failed",
            blake3: blake3,
            reason: inspect(reason)
          })
        )

        {:error, :storage_unavailable}
    end
  end

  defp fetch_s3_redirect(object, blake3) do
    case CasS3.presign_get(blake3) do
      {:ok, url} -> {:redirect, url, object}
      {:error, _} -> {:error, :presign_failed}
    end
  end
end
