defmodule Assets.Blobs.Quota do
  @moduledoc """
  Per-owner quota ledger and in-flight upload reservation persistence (x003f / x0074).

  Guarantees:
  - `reserve_quota!/2` atomically increments `reserved_bytes` only when
    `used_bytes + reserved_bytes + add_bytes <= limit_bytes` (rolls back `:quota_exceeded`).
  - `commit_reserved!/2` and `release_quota_in_tx!/2` guard against underflow
    (`reserved_bytes >= size`).
  - `quota/1` returns the configured default limit when no ledger row exists yet.

  Non-guarantees: CAS byte storage, orphan GC, or BlobGrant authorization.

  Internal implementation unit for `Assets.Blobs`; external callers should use `Assets.Blobs`.
  """

  import Ecto.Query

  alias Assets.Quota.QuotaLedger
  alias Assets.Quota.QuotaReservation
  alias Assets.Repo

  @doc "Return current quota usage (`used_bytes`, `reserved_bytes`, `limit_bytes`) for `owner_sub`."
  @spec quota(String.t()) :: %{
          used_bytes: non_neg_integer(),
          reserved_bytes: non_neg_integer(),
          limit_bytes: pos_integer()
        }
  def quota(owner_sub) when is_binary(owner_sub) do
    limit = Application.fetch_env!(:assets, :quota_limit_bytes)

    case Repo.get(QuotaLedger, owner_sub) do
      %QuotaLedger{used_bytes: used, reserved_bytes: reserved, limit_bytes: lim} ->
        %{used_bytes: used, reserved_bytes: reserved, limit_bytes: lim}

      nil ->
        %{used_bytes: 0, reserved_bytes: 0, limit_bytes: limit}
    end
  end

  @doc false
  @spec ensure_quota_ledger!(String.t()) :: :ok
  def ensure_quota_ledger!(owner_sub) do
    limit = Application.fetch_env!(:assets, :quota_limit_bytes)

    changeset =
      QuotaLedger.changeset(%QuotaLedger{}, %{
        owner_sub: owner_sub,
        used_bytes: 0,
        reserved_bytes: 0,
        limit_bytes: limit
      })

    case Repo.insert(changeset, on_conflict: :nothing, conflict_target: :owner_sub) do
      {:ok, _} ->
        :ok

      {:error, reason} ->
        Repo.rollback({:quota_ledger_error, reason})
    end
  end

  @doc false
  @spec reserve_quota!(String.t(), non_neg_integer()) :: :ok
  # Atomic: only increments when used + reserved + add <= limit.
  def reserve_quota!(owner_sub, add_bytes) when add_bytes >= 0 do
    {n, _} =
      from(q in QuotaLedger,
        where:
          q.owner_sub == ^owner_sub and
            q.used_bytes + q.reserved_bytes + ^add_bytes <= q.limit_bytes
      )
      |> Repo.update_all(inc: [reserved_bytes: add_bytes])

    if n == 1 do
      :ok
    else
      Repo.rollback(:quota_exceeded)
    end
  end

  @doc false
  @spec commit_reserved!(String.t(), non_neg_integer()) :: :ok
  def commit_reserved!(owner_sub, size) when size >= 0 do
    {n, _} =
      from(q in QuotaLedger,
        where: q.owner_sub == ^owner_sub and q.reserved_bytes >= ^size
      )
      |> Repo.update_all(inc: [reserved_bytes: -size, used_bytes: size])

    if n == 1 do
      :ok
    else
      Repo.rollback({:quota_commit_failed, owner_sub})
    end
  end

  @doc false
  @spec release_quota_in_tx!(String.t(), non_neg_integer()) :: :ok
  def release_quota_in_tx!(owner_sub, size) when size >= 0 do
    {n, _} =
      from(q in QuotaLedger,
        where: q.owner_sub == ^owner_sub and q.reserved_bytes >= ^size
      )
      |> Repo.update_all(inc: [reserved_bytes: -size])

    if n == 1 do
      :ok
    else
      Repo.rollback({:quota_release_failed, owner_sub})
    end
  end

  @doc false
  @spec release_reserved_owned!(String.t(), non_neg_integer()) :: :ok
  # Inside TX after reservation-row delete counted n==1 (or reaper equivalent).
  def release_reserved_owned!(owner_sub, size) when size >= 0 do
    {n, _} =
      from(q in QuotaLedger,
        where: q.owner_sub == ^owner_sub and q.reserved_bytes >= ^size
      )
      |> Repo.update_all(inc: [reserved_bytes: -size])

    if n == 1 do
      :ok
    else
      # Ledger already lower (rare race) — reservation row is gone; do not fail TX.
      :ok
    end
  end

  @doc false
  @spec get_reservation(String.t(), String.t()) :: QuotaReservation.t() | nil
  def get_reservation(owner_sub, blake3) do
    Repo.get_by(QuotaReservation, owner_sub: owner_sub, blake3: blake3)
  end

  @doc false
  @spec insert_reservation!(String.t(), String.t(), non_neg_integer()) :: :ok
  def insert_reservation!(owner_sub, blake3, bytes) do
    now = DateTime.utc_now() |> DateTime.truncate(:microsecond)

    changeset =
      QuotaReservation.changeset(%QuotaReservation{}, %{
        owner_sub: owner_sub,
        blake3: blake3,
        bytes: bytes,
        reserved_at: now
      })

    case Repo.insert(changeset) do
      {:ok, _} -> :ok
      {:error, changeset} -> Repo.rollback({:reservation_insert_failed, changeset})
    end
  end

  @doc false
  @spec touch_reservation!(String.t(), String.t()) :: :ok
  def touch_reservation!(owner_sub, blake3) do
    now = DateTime.utc_now() |> DateTime.truncate(:microsecond)

    {n, _} =
      from(r in QuotaReservation,
        where: r.owner_sub == ^owner_sub and r.blake3 == ^blake3
      )
      |> Repo.update_all(set: [reserved_at: now])

    if n == 1 do
      :ok
    else
      Repo.rollback({:reservation_touch_failed, owner_sub, blake3})
    end
  end

  @doc false
  @spec clear_reservation!(String.t(), String.t()) :: :ok
  def clear_reservation!(owner_sub, blake3) do
    clear_reservation_rows(owner_sub, blake3)
    :ok
  end

  @doc false
  @spec clear_reservation_rows(String.t(), String.t()) :: {non_neg_integer(), nil | [term()]}
  def clear_reservation_rows(owner_sub, blake3) do
    from(r in QuotaReservation,
      where: r.owner_sub == ^owner_sub and r.blake3 == ^blake3
    )
    |> Repo.delete_all()
  end
end
