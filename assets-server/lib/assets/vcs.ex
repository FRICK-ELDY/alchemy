defmodule Assets.Vcs do
  @moduledoc """
  Vcs facade — content-addressed objects (x00c9) + Origin Cert v2 (x00ca) +
  visibility / RepoRead (x00cb) + push / branch protection (x00cc / §18.5).

  x0062 / x00c9: promote_prefab/2 — Prefab → VcsRepo + CBOR Tree/Commit + `main`.
  x0064: create_branch/3, create_tag/3, advance_branch/3 — Ref management.
  x00ca: Authorship on promote; Release on create_tag; `vcs_blob_origins` first-seen.
  x00cb: promote defaults `visibility=private` and indexes child meshes in
  `vcs_repo_blobs`; `set_visibility/3` for owner.
  x00cc: `negotiate/3` + `push/3` (owner); `set_branch_protection/4`;
  protected refs reject direct push / advance.

  See `Assets.Vcs.Promote` for prefab promotion details, `Assets.Vcs.Push` for
  push verification details, and `Assets.ItemRef` / `Assets.RepoRead` for
  `repo@rev` read auth (x0063 / x00cb).

  Guarantees:
  - promote: Port encode+verify **outside** DB TX; short TX for ownership/
    grant re-check + objects + commit + repo_commits + `main` + DriveNode +
    Authorship cert + blob origins + repo_blobs.
  - Tag frozen; FF via parent walk (generation-bounded, x00cc).
  - create_tag issues Release cert (subject = repo owner_sub).
  - Cert v2 signs `issued_at_ms` + `kid` (offline-verifiable); signing is TX-outside.
  - Authorship is one row per commit_hash (reuse skips); subject = Commit.author_sub.
  - visibility is private|public; private non-owner reads are :not_found via RepoRead.
  - push: owner-only; tip-reachable only (orphan trees not stored); Port verify;
    author match; Grant+CAS (prepare + TX recheck); joining ≤256; ref CAS+FF;
    Authorship + repo_blobs + origins (Commit.author_sub) in one TX;
    protected → `:ref_protected`. Details: `Assets.Vcs.Push`.
  - HTTP negotiate/push (x00cd): same domain under Bearer JWT; see
    `AssetsWeb.VcsController`.

  Non-guarantees: clone/fetch; fork; non-FF merge; sale-lock / :purchased;
  multi-key kid lookup / automated rotation; Save UI; SSH.
  """

  import Ecto.Query, only: [from: 2]

  alias Assets.Drive.Node
  alias Assets.Repo
  alias Assets.Vcs.Cert
  alias Assets.Vcs.Commit
  alias Assets.Vcs.CommitParent
  alias Assets.Vcs.Object
  alias Assets.Vcs.Promote
  alias Assets.Vcs.Push
  alias Assets.Vcs.Ref, as: VcsRef
  alias Assets.Vcs.Repo, as: VcsRepo
  alias Assets.Vcs.RepoCommit

  @max_ff_visits 10_000

  # ---------------------------------------------------------------------------
  # Promote Prefab → VcsRepo (x00c9)
  # ---------------------------------------------------------------------------

  @doc """
  Promote DriveNode(kind=prefab) to VcsRepo with content-addressed root Commit.

  See `Assets.Vcs.Promote.promote_prefab/2`.
  """
  @spec promote_prefab(String.t(), String.t()) ::
          {:ok, %{repo: VcsRepo.t(), commit: Commit.t(), node: Node.t()}}
          | {:error, :not_found | :not_prefab | :no_grant | :invalid_prefab | term()}
  defdelegate promote_prefab(owner_sub, node_id), to: Promote

  @doc """
  Idempotent Prefab → VcsRepo promotion for HTTP (`s-1105`).

  See `Assets.Vcs.Promote.promote_prefab_idempotent/2`.
  """
  @spec promote_prefab_idempotent(String.t(), String.t()) ::
          {:ok,
           %{
             repo_id: String.t(),
             default_branch: String.t(),
             head_commit_hash: String.t(),
             head_commit_bytes: binary() | nil,
             node: Node.t()
           }}
          | {:error, :not_found | :not_prefab | :no_grant | :invalid_prefab | term()}
  defdelegate promote_prefab_idempotent(owner_sub, node_id), to: Promote

  @doc """
  Owner-only visibility change (`private` | `public`).

  public→private hides the repo from others (ItemRef → :not_found).
  Does not detach forks or close PRs (those are later slices).
  private→public does not yet reject `:purchased` blobs (market unshipped).

  Error asymmetry (intentional until HTTP VCS): unknown `repo_id` → `:not_found`;
  known repo but non-owner → `:forbidden`. Read paths (`RepoRead.fetch_readable_repo`,
  ItemRef) collapse private-non-owner to `:not_found`. Align to 404 on HTTP later.
  """
  @spec set_visibility(String.t(), String.t(), String.t()) ::
          {:ok, VcsRepo.t()}
          | {:error, :not_found | :forbidden | :invalid_visibility | term()}
  def set_visibility(repo_id, owner_sub, visibility)
      when is_binary(repo_id) and is_binary(owner_sub) and is_binary(visibility) do
    with {:ok, repo} <- fetch_repo(repo_id),
         :ok <- assert_repo_owner(repo, owner_sub) do
      case VcsRepo.visibility_changeset(repo, %{visibility: visibility}) |> Repo.update() do
        {:ok, updated} -> {:ok, updated}
        {:error, %Ecto.Changeset{}} -> {:error, :invalid_visibility}
      end
    end
  end

  defp assert_repo_owner(%VcsRepo{owner_sub: owner_sub}, owner_sub), do: :ok
  defp assert_repo_owner(%VcsRepo{}, _), do: {:error, :forbidden}

  # ---------------------------------------------------------------------------
  # Push (x00cc)
  # ---------------------------------------------------------------------------

  @doc """
  Report which declared object / blob hashes are missing on the server.

  Owner-only. Blob bodies are uploaded via `Assets.Blobs.upload/3` before `push/3`.
  """
  @spec negotiate(String.t(), String.t(), map()) ::
          {:ok, %{missing_object_hashes: [String.t()], missing_blob_blake3s: [String.t()]}}
          | {:error, term()}
  defdelegate negotiate(repo_id, owner_sub, attrs), to: Push

  @doc """
  Accept Tree/Commit objects and advance (or create) a branch tip in one TX.

  See `Assets.Vcs.Push` for validation rules (draft §7.1).
  """
  @spec push(String.t(), String.t(), map()) :: {:ok, VcsRef.t()} | {:error, term()}
  defdelegate push(repo_id, owner_sub, attrs), to: Push

  @doc """
  Owner toggles `protected` on a branch. Tags return `:frozen`.
  """
  @spec set_branch_protection(String.t(), String.t(), String.t(), boolean()) ::
          {:ok, VcsRef.t()}
          | {:error, :not_found | :forbidden | :frozen | term()}
  def set_branch_protection(repo_id, owner_sub, name, protected?)
      when is_binary(repo_id) and is_binary(owner_sub) and is_binary(name) and
             is_boolean(protected?) do
    with {:ok, repo} <- fetch_repo(repo_id),
         :ok <- assert_repo_owner(repo, owner_sub),
         {:ok, vref} <- fetch_ref(repo_id, name),
         :ok <- assert_branch_not_tag(vref) do
      vref
      |> VcsRef.protection_changeset(%{protected: protected?})
      |> Repo.update()
    end
  end

  defp assert_branch_not_tag(%VcsRef{kind: "tag"}), do: {:error, :frozen}
  defp assert_branch_not_tag(%VcsRef{is_frozen: true}), do: {:error, :frozen}
  defp assert_branch_not_tag(%VcsRef{}), do: :ok

  # ---------------------------------------------------------------------------
  # Branch / Tag
  # ---------------------------------------------------------------------------

  @doc "Create a branch pointing at commit_hash."
  @spec create_branch(String.t(), String.t(), String.t()) ::
          {:ok, VcsRef.t()} | {:error, term()}
  def create_branch(repo_id, name, commit_hash) do
    create_ref(repo_id, name, "branch", commit_hash, false)
  end

  @doc """
  Create an immutable tag pointing at commit_hash and issue a Release cert
  (subject = `VcsRepo.owner_sub`). Signing runs outside the DB TX.
  """
  @spec create_tag(String.t(), String.t(), String.t()) ::
          {:ok, VcsRef.t()} | {:error, term()}
  def create_tag(repo_id, name, commit_hash) do
    with {:ok, %VcsRepo{owner_sub: owner_sub}} <- fetch_repo(repo_id),
         :ok <- assert_commit_in_repo(repo_id, commit_hash),
         {:ok, release} <-
           Cert.prepare_release_unless_present(owner_sub, repo_id, name, commit_hash) do
      Repo.transaction(fn -> write_tag_with_release!(repo_id, name, commit_hash, release) end)
    end
  end

  defp write_tag_with_release!(repo_id, name, commit_hash, release) do
    case create_ref(repo_id, name, "tag", commit_hash, true) do
      {:ok, vref} ->
        Cert.insert_prepared_release!(release)
        vref

      {:error, reason} ->
        Repo.rollback(reason)
    end
  end

  @doc """
  Advance a branch (fast-forward only via parent chain).
  Tags always return `{:error, :frozen}`. Protected branches → `:ref_protected` (x00cc).
  """
  @spec advance_branch(String.t(), String.t(), String.t()) ::
          {:ok, VcsRef.t()}
          | {:error, :frozen | :ref_protected | :not_fast_forward | :not_found | term()}
  def advance_branch(repo_id, name, new_commit_hash) do
    with {:ok, vref} <- fetch_ref(repo_id, name),
         :ok <- assert_not_frozen(vref),
         :ok <- assert_not_protected(vref),
         :ok <- assert_commit_in_repo(repo_id, new_commit_hash),
         :ok <- assert_fast_forward(vref.commit_hash, new_commit_hash) do
      changeset = VcsRef.advance_changeset(vref, %{commit_hash: new_commit_hash})
      Repo.update(changeset)
    end
  end

  @doc "Resolve a ref name to a VcsRef (branch or tag)."
  @spec get_ref(String.t(), String.t()) :: {:ok, VcsRef.t()} | {:error, :not_found}
  def get_ref(repo_id, name) do
    fetch_ref(repo_id, name)
  end

  # ---------------------------------------------------------------------------
  # Origin Cert v2 (x00ca)
  # ---------------------------------------------------------------------------

  @doc "Issue an Authorship Origin Cert for an existing commit_hash."
  @spec issue_authorship(String.t(), String.t()) ::
          {:ok, Cert.t()} | {:error, term()}
  defdelegate issue_authorship(author_sub, commit_hash), to: Cert

  @doc "Issue a Release Origin Cert for repo_id + tag_name + commit_hash."
  @spec issue_release(String.t(), String.t(), String.t(), String.t()) ::
          {:ok, Cert.t()} | {:error, term()}
  defdelegate issue_release(signer_sub, repo_id, tag_name, commit_hash), to: Cert

  @doc "Verify a stored Origin Cert by cert_id."
  @spec verify_cert(String.t()) :: :ok | {:error, :tampered | :not_found | term()}
  defdelegate verify_cert(cert_id), to: Cert, as: :verify

  # ---------------------------------------------------------------------------
  # Helpers used by ItemRef / Cert / Promote
  # ---------------------------------------------------------------------------

  @doc false
  def get_commit(commit_hash) do
    case Repo.get(Commit, commit_hash) do
      nil -> {:error, :not_found}
      %Commit{} = c -> {:ok, c}
    end
  end

  @doc false
  def get_object(hash) do
    case Repo.get(Object, hash) do
      nil -> {:error, :not_found}
      %Object{} = o -> {:ok, o}
    end
  end

  @doc false
  def first_parent_hash(commit_hash) do
    case Repo.get_by(CommitParent, commit_hash: commit_hash, idx: 0) do
      nil -> nil
      %CommitParent{parent_hash: h} -> h
    end
  end

  @doc false
  def commit_in_repo?(repo_id, commit_hash) do
    Repo.exists?(
      from(rc in RepoCommit,
        where: rc.repo_id == ^repo_id and rc.commit_hash == ^commit_hash
      )
    )
  end

  @doc false
  def create_ref(repo_id, name, kind, commit_hash, is_frozen) do
    with :ok <- assert_commit_in_repo(repo_id, commit_hash) do
      Repo.insert(
        VcsRef.changeset(%VcsRef{}, %{
          ref_id: generate_id(),
          repo_id: repo_id,
          name: name,
          kind: kind,
          commit_hash: commit_hash,
          is_frozen: is_frozen,
          protected: false
        })
      )
    end
  end

  @doc false
  def generate_id, do: do_generate_id()

  @doc false
  def generate_id_for_test, do: generate_id()

  @doc false
  def insert_commit_for_test!(attrs, parents \\ []) when is_map(attrs) do
    commit_hash = Map.fetch!(attrs, :commit_hash)
    repo_id = Map.get(attrs, :repo_id)
    commit_attrs = Map.drop(attrs, [:repo_id])

    {:ok, commit} = Repo.insert(Commit.changeset(%Commit{}, commit_attrs))

    parents
    |> Enum.with_index()
    |> Enum.each(fn {parent_hash, idx} ->
      {:ok, _} =
        Repo.insert(
          CommitParent.changeset(%CommitParent{}, %{
            commit_hash: commit_hash,
            idx: idx,
            parent_hash: parent_hash
          })
        )
    end)

    if repo_id do
      {:ok, _} =
        Repo.insert(
          RepoCommit.changeset(%RepoCommit{}, %{repo_id: repo_id, commit_hash: commit_hash})
        )
    end

    commit
  end

  @doc false
  def insert_object_for_test!(hash, kind, bytes) do
    case Repo.get(Object, hash) do
      %Object{} = o ->
        o

      nil ->
        {:ok, o} =
          Repo.insert(Object.changeset(%Object{}, %{hash: hash, kind: kind, bytes: bytes}))

        o
    end
  end

  # ---------------------------------------------------------------------------
  # Private — ref / fast-forward helpers
  # ---------------------------------------------------------------------------

  defp fetch_ref(repo_id, name) do
    case Repo.get_by(VcsRef, repo_id: repo_id, name: name) do
      nil -> {:error, :not_found}
      %VcsRef{} = ref -> {:ok, ref}
    end
  end

  defp fetch_repo(repo_id) do
    case Repo.get(VcsRepo, repo_id) do
      nil -> {:error, :not_found}
      %VcsRepo{} = repo -> {:ok, repo}
    end
  end

  defp assert_not_frozen(%VcsRef{is_frozen: true}), do: {:error, :frozen}
  defp assert_not_frozen(%VcsRef{}), do: :ok

  defp assert_not_protected(%VcsRef{protected: true}), do: {:error, :ref_protected}
  defp assert_not_protected(%VcsRef{}), do: :ok

  defp assert_commit_in_repo(repo_id, commit_hash) do
    if commit_in_repo?(repo_id, commit_hash) do
      :ok
    else
      {:error, :not_found}
    end
  end

  defp assert_fast_forward(old_hash, new_hash) do
    case get_commit(old_hash) do
      {:ok, %Commit{generation: old_gen}} ->
        do_ff_check(old_hash, new_hash, old_gen, @max_ff_visits)

      {:error, _} ->
        {:error, :not_fast_forward}
    end
  end

  defp do_ff_check(old, current, _old_gen, _visits) when old == current, do: :ok
  defp do_ff_check(_old, _current, _old_gen, 0), do: {:error, :not_fast_forward}

  defp do_ff_check(old, current, old_gen, visits) do
    case get_commit(current) do
      {:ok, %Commit{generation: gen}} when gen < old_gen ->
        {:error, :not_fast_forward}

      {:ok, %Commit{}} ->
        case first_parent_hash(current) do
          nil -> {:error, :not_fast_forward}
          parent -> do_ff_check(old, parent, old_gen, visits - 1)
        end

      {:error, _} ->
        {:error, :not_fast_forward}
    end
  end

  defp do_generate_id do
    :crypto.strong_rand_bytes(16)
    |> Base.encode16(case: :lower)
    |> then(fn hex ->
      <<a::binary-8, b::binary-4, c::binary-4, d::binary-4, e::binary-12>> = hex
      "#{a}-#{b}-#{c}-#{d}-#{e}"
    end)
  end
end
