defmodule Assets.Vcs.Push do
  @moduledoc """
  Negotiate + push accept path (x00cc / draft §7.1·§18.5).

  Guarantees: owner-only; Port verify; author_sub match; child owned Grant + CAS
  (prepare + TX 内再検証); ref CAS + FF (generation-bounded); protected →
  `:ref_protected`; single TX write of tip-reachable objects / commits /
  repo_commits / repo_blobs / origins / Authorship / ref. joining ≤256;
  tree child resolution is fail-closed; orphan trees are not stored.

  Non-guarantees: fork push; `:purchased` / `:imported`; clone/fetch; Save UI.
  HTTP wiring: `AssetsWeb.VcsController` (x00cd).

  Submodules:
  - `Assets.Vcs.Push.Validation` — pre-TX object/DAG/FF validation and Authorship prep
  - `Assets.Vcs.Push.Writer` — single-TX DB persistence and ref CAS advancement
  """

  import Ecto.Query, only: [from: 2]

  alias Assets.Blobs.CasObject
  alias Assets.Repo
  alias Assets.Vcs.Object
  alias Assets.Vcs.Push.Validation
  alias Assets.Vcs.Push.Writer
  alias Assets.Vcs.Ref, as: VcsRef
  alias Assets.Vcs.Repo, as: VcsRepo

  @max_object_hashes 512

  @spec negotiate(String.t(), String.t(), map()) ::
          {:ok, %{missing_object_hashes: [String.t()], missing_blob_blake3s: [String.t()]}}
          | {:error, term()}
  def negotiate(repo_id, owner_sub, attrs)
      when is_binary(repo_id) and is_binary(owner_sub) and is_map(attrs) do
    with {:ok, _repo} <- fetch_owned_repo(repo_id, owner_sub),
         {:ok, object_hashes} <- fetch_hash_list(attrs, :object_hashes, @max_object_hashes),
         {:ok, blob_blake3s} <- fetch_hash_list(attrs, :blob_blake3s, @max_object_hashes),
         :ok <- require_keys(attrs, [:ref_name, :new_commit_hash]) do
      {:ok,
       %{
         missing_object_hashes: missing_hashes(object_hashes, &object_exists?/1),
         missing_blob_blake3s: missing_hashes(blob_blake3s, &cas_exists?/1)
       }}
    end
  end

  @spec push(String.t(), String.t(), map()) ::
          {:ok, VcsRef.t()} | {:error, term()}
  def push(repo_id, owner_sub, attrs)
      when is_binary(repo_id) and is_binary(owner_sub) and is_map(attrs) do
    with {:ok, repo} <- fetch_owned_repo(repo_id, owner_sub),
         {:ok, prep} <- Validation.prepare_push(repo, owner_sub, attrs) do
      run_push_tx(repo, owner_sub, prep)
    end
  end

  defp run_push_tx(repo, owner_sub, prep) do
    case Repo.transaction(fn -> Writer.write_push!(repo, owner_sub, prep) end) do
      {:ok, vref} -> {:ok, vref}
      {:error, reason} -> {:error, reason}
    end
  end

  defp missing_hashes(hashes, exists_fun) do
    hashes
    |> Enum.map(&String.downcase/1)
    |> Enum.uniq()
    |> Enum.reject(exists_fun)
  end

  @doc false
  def fetch_owned_repo(repo_id, owner_sub) do
    case Repo.get(VcsRepo, repo_id) do
      nil -> {:error, :not_found}
      %VcsRepo{owner_sub: ^owner_sub} = repo -> {:ok, repo}
      %VcsRepo{} -> {:error, :forbidden}
    end
  end

  defp object_exists?(hash), do: Repo.exists?(from(o in Object, where: o.hash == ^hash))
  defp cas_exists?(blake3), do: Repo.exists?(from(c in CasObject, where: c.blake3 == ^blake3))

  defp require_keys(attrs, keys) do
    if Enum.all?(keys, &Map.has_key?(attrs, &1)), do: :ok, else: {:error, :invalid_attrs}
  end

  defp fetch_hash_list(attrs, key, max) do
    case Map.get(attrs, key) do
      list when is_list(list) and length(list) <= max ->
        validate_hash_list(list, key)

      list when is_list(list) ->
        {:error, :too_many_hashes}

      _ ->
        {:error, {:invalid_attr, key}}
    end
  end

  defp validate_hash_list(list, key) do
    if Enum.all?(list, &(is_binary(&1) and byte_size(&1) == 64)) do
      {:ok, list}
    else
      {:error, {:invalid_attr, key}}
    end
  end
end
