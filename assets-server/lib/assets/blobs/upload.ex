defmodule Assets.Blobs.Upload do
  @moduledoc """
  Blob upload lifecycle: quarantine inspection, quota reservation, CAS write outside TX,
  finalization (`CasObject` / `BlobRef` / `BlobGrant`), compensation, and orphan candidate
  recording (x003f / x004f / x0074).

  Guarantees:
  - Upload size limit (`:max_upload_bytes`) and `Assets.Quarantine.inspect_blob/3` run
    before quota reservation or CAS writes.
  - `CAS.put_if_absent/2` runs outside DB transactions; compensation releases only the
    reservation row and `reserved_bytes` (never `CAS.delete`, avoiding races with concurrent
    same-blake3 uploaders).
  - First `CasObject` writer wins for `mime` / `size`; subsequent uploads add `BlobRef` and
    owned `BlobGrant` idempotently.

  Non-guarantees: orphan byte reaping (`Assets.CAS.OrphanGc`), read authorization
  (`Assets.Blobs.Fetch`), or quota ledger SQL internals (`Assets.Blobs.Quota`).

  Internal implementation unit for `Assets.Blobs`; external callers should use `Assets.Blobs`.
  """

  require Logger

  import Ecto.Query

  alias Assets.Blobs.BlobGrant
  alias Assets.Blobs.BlobRef
  alias Assets.Blobs.CasObject
  alias Assets.Blobs.Quota
  alias Assets.CAS
  alias Assets.CAS.OrphanCandidate
  alias Assets.Metrics
  alias Assets.Quota.QuotaReservation
  alias Assets.Repo

  @grant_owned "owned"

  @doc """
  Upload bytes. Always issues an `:owned` BlobGrant for `owner_sub`.

  First CasObject writer wins for mime / size. Later PUT with the same blake3
  adds the caller's BlobRef + Grant without access conflict (x006f).
  There is no access option — capability lives on BlobGrant / PlaceRead only.
  """
  @spec upload(String.t(), binary(), String.t()) ::
          {:ok, CasObject.t(), :created | :existing} | {:error, term()}
  def upload(owner_sub, data, mime)
      when is_binary(owner_sub) and is_binary(data) and is_binary(mime) do
    max = Application.fetch_env!(:assets, :max_upload_bytes)

    if byte_size(data) > max do
      Metrics.inc(:cas_put_errors_total)
      {:error, :too_large}
    else
      t0 = System.monotonic_time(:millisecond)
      result = do_upload(owner_sub, data, mime)
      Metrics.observe_ms(:cas_put_last_ms, System.monotonic_time(:millisecond) - t0)
      record_upload_metrics(result)
      result
    end
  end

  @doc false
  @spec release_reservation(String.t(), String.t(), non_neg_integer()) :: :ok
  def release_reservation(owner_sub, blake3, size)
      when is_binary(owner_sub) and is_binary(blake3) and size >= 0 do
    # Same TX as ReservedReaper.reap_one: only the deleter of the row may dec reserved.
    case Repo.transaction(fn -> release_reservation_tx!(owner_sub, blake3, size) end) do
      {:ok, _} ->
        note_orphan_candidate(blake3)

      {:error, reason} ->
        log_release_reservation_failed(owner_sub, blake3, reason)
    end

    :ok
  end

  @doc false
  @spec note_orphan_candidate(String.t()) :: :ok
  def note_orphan_candidate(blake3) when is_binary(blake3) do
    if is_nil(Repo.get(CasObject, blake3)) and cas_bytes_present?(blake3) do
      now = DateTime.utc_now() |> DateTime.truncate(:microsecond)

      Repo.insert(
        OrphanCandidate.changeset(%OrphanCandidate{}, %{blake3: blake3, noticed_at: now}),
        on_conflict: :nothing,
        conflict_target: :blake3
      )
    end

    :ok
  end

  defp record_upload_metrics({:ok, _, _}), do: Metrics.inc(:cas_put_total)

  defp record_upload_metrics({:error, :quota_exceeded}) do
    Metrics.inc(:cas_quota_exceeded_total)
    Metrics.inc(:cas_put_errors_total)
  end

  defp record_upload_metrics({:error, {:quarantine, _}}), do: :ok
  defp record_upload_metrics({:error, _}), do: Metrics.inc(:cas_put_errors_total)

  defp do_upload(owner_sub, data, mime) do
    blake3 = Assets.Blake3.hash_hex(data)
    size = byte_size(data)
    mime = mime_or_default(mime)

    case Assets.Quarantine.inspect_blob(blake3, data, mime) do
      :ok ->
        continue_upload_after_quarantine(owner_sub, blake3, data, size, mime)

      {:quarantine, reason} ->
        {:error, {:quarantine, reason}}

      {:error, reason} ->
        {:error, {:quarantine_error, reason}}
    end
  end

  defp continue_upload_after_quarantine(owner_sub, blake3, data, size, mime) do
    case reserve_or_existing(owner_sub, blake3, size) do
      {:ok, :existing, object} ->
        # Ref already held — still ensure CAS bytes + owned grant (repair, no quota).
        ensure_cas_bytes(owner_sub, blake3, data, object)

      {:ok, :reserved} ->
        put_and_finalize(owner_sub, blake3, data, size, mime)

      {:error, reason} ->
        {:error, reason}
    end
  end

  defp ensure_cas_bytes(owner_sub, blake3, data, object) do
    _ = insert_blob_grant(owner_sub, blake3)

    case CAS.put_if_absent(blake3, data) do
      :created -> {:ok, object, :existing}
      :existing -> {:ok, object, :existing}
      {:error, reason} -> {:error, {:cas_error, reason}}
    end
  end

  defp reserve_or_existing(owner_sub, blake3, size) do
    case Repo.transaction(fn -> reserve_tx!(owner_sub, blake3, size) end) do
      {:ok, {:existing, object}} -> {:ok, :existing, object}
      {:ok, :reserved} -> {:ok, :reserved}
      {:error, :quota_exceeded} -> recover_existing_after_quota(owner_sub, blake3)
      {:error, reason} -> {:error, reason}
    end
  end

  defp reserve_tx!(owner_sub, blake3, size) do
    case get_blob_ref(owner_sub, blake3) do
      %BlobRef{} -> existing_object_or_rollback!(blake3)
      nil -> reserve_new_ref!(owner_sub, blake3, size)
    end
  end

  defp existing_object_or_rollback!(blake3) do
    case Repo.get(CasObject, blake3) do
      %CasObject{} = object -> {:existing, object}
      nil -> Repo.rollback({:missing_cas_object, blake3})
    end
  end

  defp reserve_new_ref!(owner_sub, blake3, size) do
    Quota.ensure_quota_ledger!(owner_sub)

    case Quota.get_reservation(owner_sub, blake3) do
      %QuotaReservation{} ->
        # Retry after mid-flight crash: keep the same reserved_bytes, refresh TTL.
        Quota.touch_reservation!(owner_sub, blake3)
        :reserved

      nil ->
        Quota.reserve_quota!(owner_sub, size)
        Quota.insert_reservation!(owner_sub, blake3, size)
        :reserved
    end
  end

  # Same-owner concurrent PUT: peer may already own the ref. Mid-flight (ref not
  # visible yet) still returns quota_exceeded — client retry yields :existing.
  defp recover_existing_after_quota(owner_sub, blake3) do
    case existing_ref_object(owner_sub, blake3) do
      %CasObject{} = object -> {:ok, :existing, object}
      nil -> {:error, :quota_exceeded}
    end
  end

  defp existing_ref_object(owner_sub, blake3) do
    with %BlobRef{} <- get_blob_ref(owner_sub, blake3),
         %CasObject{} = object <- Repo.get(CasObject, blake3) do
      object
    else
      _ -> nil
    end
  end

  defp put_and_finalize(owner_sub, blake3, data, size, mime) do
    # Always put_if_absent — even if CasObject row exists — so a missing CAS body
    # (orphan meta / prior crash) is repaired instead of skipping forever.
    case CAS.put_if_absent(blake3, data) do
      :created ->
        finalize_or_compensate(owner_sub, blake3, size, mime)

      :existing ->
        finalize_or_compensate(owner_sub, blake3, size, mime)

      {:error, reason} ->
        _ = release_reservation(owner_sub, blake3, size)
        {:error, {:cas_error, reason}}
    end
  end

  defp finalize_or_compensate(owner_sub, blake3, size, mime) do
    case maybe_fail_finalize_for_test(blake3) do
      :ok ->
        case finalize(owner_sub, blake3, size, mime) do
          {:ok, object, status} ->
            {:ok, object, status}

          {:error, reason} ->
            compensate(owner_sub, blake3, size)
            {:error, reason}
        end

      {:error, reason} ->
        compensate(owner_sub, blake3, size)
        {:error, reason}
    end
  end

  # Test-only hook. Mix is absent in releases; never trip compensate via env alone.
  defp maybe_fail_finalize_for_test(blake3) do
    if function_exported?(Mix, :env, 0) and Mix.env() == :test and
         Application.get_env(:assets, :fail_finalize_blake3) == blake3 do
      {:error, :forced_finalize_failure}
    else
      :ok
    end
  end

  defp finalize(owner_sub, blake3, size, mime) do
    Repo.transaction(fn ->
      object = upsert_cas_object!(blake3, size, mime)
      _ = insert_blob_grant(owner_sub, blake3)

      case insert_blob_ref(owner_sub, blake3) do
        {:ok, :created} ->
          Quota.clear_reservation!(owner_sub, blake3)
          Quota.commit_reserved!(owner_sub, size)
          {:created, object}

        {:ok, :existing} ->
          Quota.clear_reservation!(owner_sub, blake3)
          Quota.release_quota_in_tx!(owner_sub, size)
          {:existing, object}
      end
    end)
    |> case do
      {:ok, {:created, object}} -> {:ok, object, :created}
      {:ok, {:existing, object}} -> {:ok, object, :existing}
      {:error, reason} -> {:error, reason}
    end
  end

  # Quota + reservation row only. Never CAS.delete — concurrent putters share bytes.
  defp compensate(owner_sub, blake3, size) do
    release_reservation(owner_sub, blake3, size)
  end

  defp release_reservation_tx!(owner_sub, blake3, size) do
    {n, _} = Quota.clear_reservation_rows(owner_sub, blake3)

    if n == 1 do
      Quota.release_reserved_owned!(owner_sub, size)
      :released
    else
      :skipped
    end
  end

  defp log_release_reservation_failed(owner_sub, blake3, reason) do
    Logger.warning(
      inspect(%{
        event: "assets.blobs.release_reservation_failed",
        owner_sub: owner_sub,
        blake3: blake3,
        reason: inspect(reason)
      })
    )
  end

  defp cas_bytes_present?(blake3) do
    case CAS.exists?(blake3) do
      true -> true
      false -> false
      {:error, _} -> false
    end
  end

  defp upsert_cas_object!(blake3, size, mime) do
    object =
      case Repo.get(CasObject, blake3) do
        # First writer wins for mime/size.
        %CasObject{} = object ->
          object

        nil ->
          insert_cas_object!(blake3, size, mime)
      end

    clear_orphan_candidate(blake3)
    object
  end

  defp clear_orphan_candidate(blake3) do
    from(c in OrphanCandidate, where: c.blake3 == ^blake3)
    |> Repo.delete_all()

    :ok
  end

  defp insert_cas_object!(blake3, size, mime) do
    changeset =
      CasObject.changeset(%CasObject{}, %{
        blake3: blake3,
        size: size,
        mime: mime
      })

    case Repo.insert(changeset) do
      {:ok, object} -> object
      {:error, changeset} -> cas_object_insert_conflict!(blake3, changeset)
    end
  end

  defp cas_object_insert_conflict!(blake3, changeset) do
    if unique_constraint_conflict?(changeset) do
      fetch_cas_object!(blake3)
    else
      Repo.rollback({:invalid_cas_object, changeset})
    end
  end

  defp fetch_cas_object!(blake3) do
    case Repo.get(CasObject, blake3) do
      %CasObject{} = object -> object
      nil -> Repo.rollback({:missing_cas_object, blake3})
    end
  end

  defp insert_blob_ref(owner_sub, blake3) do
    now = DateTime.utc_now() |> DateTime.truncate(:microsecond)

    # insert_all + on_conflict avoids depending on which field SQLite maps the PK error to.
    # conflict_target is required for PostgreSQL (Stage 2); SQLite accepts it too.
    {n, _} =
      Repo.insert_all(
        BlobRef,
        [%{owner_sub: owner_sub, blake3: blake3, inserted_at: now}],
        on_conflict: :nothing,
        conflict_target: [:owner_sub, :blake3]
      )

    if n == 1 do
      {:ok, :created}
    else
      {:ok, :existing}
    end
  end

  defp insert_blob_grant(grantee_sub, blake3) do
    now = DateTime.utc_now() |> DateTime.truncate(:microsecond)

    {n, _} =
      Repo.insert_all(
        BlobGrant,
        [
          %{
            grantee_sub: grantee_sub,
            blake3: blake3,
            grant_type: @grant_owned,
            inserted_at: now
          }
        ],
        on_conflict: :nothing,
        conflict_target: [:grantee_sub, :blake3]
      )

    if n == 1, do: :created, else: :existing
  end

  defp unique_constraint_conflict?(%Ecto.Changeset{errors: errors}) do
    Enum.any?(errors, fn
      {_field, {_, opts}} ->
        opts[:constraint] == :unique or
          opts[:constraint_name] in [:cas_objects_pkey, "cas_objects_pkey"]

      _ ->
        false
    end)
  end

  defp get_blob_ref(owner_sub, blake3) do
    Repo.get_by(BlobRef, owner_sub: owner_sub, blake3: blake3)
  end

  defp mime_or_default(""), do: "application/octet-stream"
  defp mime_or_default(nil), do: "application/octet-stream"
  defp mime_or_default(mime), do: mime
end
