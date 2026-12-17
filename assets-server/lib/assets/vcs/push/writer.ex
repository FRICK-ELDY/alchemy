defmodule Assets.Vcs.Push.Writer do
  @moduledoc """
  Single-transaction DB writer for accepted VCS pushes (x00cc).

  Guarantees: re-verifies child Grants and CAS blobs inside the TX, inserts tip-reachable
  objects, commits, parents, repo_commits, repo_blobs, blob_origins, and Authorship certs,
  and atomically advances or creates the target ref (rejecting frozen/tag/protected refs).
  Non-guarantees: pre-TX object/DAG validation (handled by `Assets.Vcs.Push.Validation`).

  Internal implementation unit for `Assets.Vcs.Push`; external callers should use `Assets.Vcs.Push`.
  """

  alias Assets.Blobs
  alias Assets.Repo
  alias Assets.Vcs
  alias Assets.Vcs.BlobOrigin
  alias Assets.Vcs.Cert
  alias Assets.Vcs.Commit
  alias Assets.Vcs.CommitParent
  alias Assets.Vcs.Object
  alias Assets.Vcs.Push
  alias Assets.Vcs.Push.Validation
  alias Assets.Vcs.Ref, as: VcsRef
  alias Assets.Vcs.Repo, as: VcsRepo
  alias Assets.Vcs.RepoBlob
  alias Assets.Vcs.RepoCommit

  @doc false
  def write_push!(%VcsRepo{} = repo, owner_sub, prep) do
    case Push.fetch_owned_repo(repo.repo_id, owner_sub) do
      {:ok, _} -> :ok
      {:error, reason} -> Repo.rollback(reason)
    end

    # Fail-closed: re-check Grant + CAS inside the TX (promote と同型).
    assert_child_grants!(owner_sub, prep.blob_children)
    assert_cas_blobs!(prep.blob_children)

    Enum.each(prep.verified, fn %{hash_hex: hash, bytes: bytes, summary: summary} ->
      insert_object!(hash, summary["kind"], bytes)
    end)

    Enum.each(prep.new_commits, fn %{hash_hex: hash, summary: summary} ->
      insert_commit_row!(hash, summary)
      insert_parents!(hash, List.wrap(summary["parents_hex"]))
    end)

    Enum.each(MapSet.to_list(prep.joining), fn hash ->
      insert_repo_commit!(repo.repo_id, hash)
    end)

    insert_repo_blobs!(repo.repo_id, prep.blob_children)

    # Oldest-first so first-seen origin prefers the earlier joining commit.
    prep.joining
    |> joining_sorted(prep.lookup)
    |> Enum.each(fn hash -> insert_origins_for_commit!(hash, prep) end)

    Enum.each(prep.authorships, fn {_hash, prepared} ->
      Cert.insert_prepared_authorship!(prepared)
    end)

    update_or_create_ref!(
      repo.repo_id,
      prep.ref_name,
      prep.old_commit_hash,
      prep.new_commit_hash
    )
  end

  defp assert_child_grants!(owner_sub, children) do
    case Blobs.assert_child_grants(owner_sub, children) do
      :ok -> :ok
      {:error, reason} -> Repo.rollback(reason)
    end
  end

  defp assert_cas_blobs!(children) do
    case Validation.assert_cas_blobs(children) do
      :ok -> :ok
      {:error, reason} -> Repo.rollback(reason)
    end
  end

  defp insert_origins_for_commit!(hash, prep) do
    tree_hex = get_in(prep.lookup, [hash, :tree_hash])

    case get_in(prep.lookup, [hash, :author_sub]) do
      author_sub when is_binary(author_sub) ->
        insert_origins_with_author!(hash, tree_hex, prep.trees, author_sub)

      _ ->
        Repo.rollback({:missing_commit_author, hash})
    end
  end

  defp insert_origins_with_author!(hash, tree_hex, trees, author_sub) do
    case Validation.tree_children(tree_hex, trees) do
      {:ok, children} -> insert_blob_origins!(children, hash, author_sub)
      {:error, reason} -> Repo.rollback(reason)
    end
  end

  # Stable: generation asc, then commit_hash asc (same-gen first_commit_hash deterministic).
  defp joining_sorted(joining, lookup) do
    joining
    |> MapSet.to_list()
    |> Enum.sort_by(fn hash -> {get_in(lookup, [hash, :generation]) || 0, hash} end)
  end

  defp update_or_create_ref!(repo_id, ref_name, old_hash, new_hash) do
    case Repo.get_by(VcsRef, repo_id: repo_id, name: ref_name) do
      nil -> create_or_reject_missing_ref!(repo_id, ref_name, old_hash, new_hash)
      %VcsRef{} = vref -> advance_existing_ref!(vref, old_hash, new_hash)
    end
  end

  defp create_or_reject_missing_ref!(repo_id, ref_name, nil, new_hash) do
    create_branch_ref!(repo_id, ref_name, new_hash)
  end

  defp create_or_reject_missing_ref!(_repo_id, _ref_name, _old_hash, _new_hash) do
    Repo.rollback(:cas_mismatch)
  end

  defp advance_existing_ref!(%VcsRef{is_frozen: true}, _old, _new), do: Repo.rollback(:frozen)
  defp advance_existing_ref!(%VcsRef{kind: "tag"}, _old, _new), do: Repo.rollback(:frozen)

  defp advance_existing_ref!(%VcsRef{protected: true}, _old, _new),
    do: Repo.rollback(:ref_protected)

  defp advance_existing_ref!(%VcsRef{commit_hash: current} = vref, old_hash, new_hash) do
    if current == old_hash do
      apply_ref_advance!(vref, new_hash)
    else
      Repo.rollback(:cas_mismatch)
    end
  end

  defp apply_ref_advance!(vref, new_hash) do
    case Repo.update(VcsRef.advance_changeset(vref, %{commit_hash: new_hash})) do
      {:ok, updated} -> updated
      {:error, cs} -> Repo.rollback({:ref_update_failed, cs})
    end
  end

  defp create_branch_ref!(repo_id, name, commit_hash) do
    unless Vcs.commit_in_repo?(repo_id, commit_hash), do: Repo.rollback(:not_found)

    attrs = %{
      ref_id: Vcs.generate_id(),
      repo_id: repo_id,
      name: name,
      kind: "branch",
      commit_hash: commit_hash,
      is_frozen: false,
      protected: false
    }

    case Repo.insert(VcsRef.changeset(%VcsRef{}, attrs)) do
      {:ok, vref} -> vref
      {:error, cs} -> Repo.rollback({:ref_create_failed, cs})
    end
  end

  defp insert_object!(hash, kind, bytes) do
    case Repo.get(Object, hash) do
      %Object{kind: ^kind, bytes: ^bytes} -> :ok
      %Object{} -> Repo.rollback({:object_content_mismatch, hash})
      nil -> insert_object_new!(hash, kind, bytes)
    end
  end

  defp insert_object_new!(hash, kind, bytes) do
    case Repo.insert(
           Object.changeset(%Object{}, %{hash: hash, kind: kind, bytes: bytes}),
           on_conflict: :nothing,
           conflict_target: :hash
         ) do
      {:ok, _} -> assert_object_bytes!(hash, kind, bytes)
      {:error, cs} -> Repo.rollback({:object_insert_failed, cs})
    end
  end

  defp assert_object_bytes!(hash, kind, bytes) do
    case Repo.get(Object, hash) do
      %Object{kind: ^kind, bytes: ^bytes} -> :ok
      %Object{} -> Repo.rollback({:object_content_mismatch, hash})
      nil -> Repo.rollback({:object_insert_failed, :missing_after_insert})
    end
  end

  defp insert_commit_row!(hash, summary) do
    attrs = commit_attrs(hash, summary)

    case Repo.get(Commit, hash) do
      %Commit{} = existing -> assert_commit_attrs!(existing, attrs)
      nil -> insert_commit_new!(attrs)
    end
  end

  defp commit_attrs(hash, summary) do
    %{
      commit_hash: hash,
      tree_hash: summary["tree_hex"],
      generation: summary["generation"],
      author_sub: summary["author_sub"],
      created_at_ms: summary["created_at_ms"],
      message: summary["message"] || ""
    }
  end

  defp insert_commit_new!(attrs) do
    case Repo.insert(Commit.changeset(%Commit{}, attrs),
           on_conflict: :nothing,
           conflict_target: :commit_hash
         ) do
      {:ok, _} -> assert_commit_after_insert!(attrs)
      {:error, cs} -> Repo.rollback({:commit_insert_failed, cs})
    end
  end

  defp assert_commit_after_insert!(attrs) do
    case Repo.get(Commit, attrs.commit_hash) do
      %Commit{} = c -> assert_commit_attrs!(c, attrs)
      nil -> Repo.rollback({:commit_insert_failed, :missing_after_insert})
    end
  end

  defp assert_commit_attrs!(%Commit{} = c, attrs) do
    if commit_match?(c, attrs),
      do: :ok,
      else: Repo.rollback({:commit_content_mismatch, c.commit_hash})
  end

  defp commit_match?(%Commit{} = c, attrs) do
    c.tree_hash == attrs.tree_hash and
      c.generation == attrs.generation and
      c.author_sub == attrs.author_sub and
      c.created_at_ms == attrs.created_at_ms and
      c.message == attrs.message
  end

  defp insert_parents!(commit_hash, parents) do
    parents
    |> Enum.with_index()
    |> Enum.each(fn {parent_hash, idx} -> insert_one_parent!(commit_hash, idx, parent_hash) end)
  end

  defp insert_one_parent!(commit_hash, idx, parent_hash) do
    case Repo.get_by(CommitParent, commit_hash: commit_hash, idx: idx) do
      %CommitParent{parent_hash: ^parent_hash} -> :ok
      %CommitParent{} -> Repo.rollback({:parent_mismatch, commit_hash, idx})
      nil -> insert_parent_row!(commit_hash, idx, parent_hash)
    end
  end

  defp insert_parent_row!(commit_hash, idx, parent_hash) do
    case Repo.insert(
           CommitParent.changeset(%CommitParent{}, %{
             commit_hash: commit_hash,
             idx: idx,
             parent_hash: parent_hash
           }),
           on_conflict: :nothing,
           conflict_target: [:commit_hash, :idx]
         ) do
      {:ok, _} -> assert_parent_row!(commit_hash, idx, parent_hash)
      {:error, cs} -> Repo.rollback({:parent_insert_failed, cs})
    end
  end

  defp assert_parent_row!(commit_hash, idx, parent_hash) do
    case Repo.get_by(CommitParent, commit_hash: commit_hash, idx: idx) do
      %CommitParent{parent_hash: ^parent_hash} -> :ok
      %CommitParent{} -> Repo.rollback({:parent_mismatch, commit_hash, idx})
      nil -> Repo.rollback({:parent_insert_failed, :missing_after_insert})
    end
  end

  defp insert_repo_commit!(repo_id, commit_hash) do
    case Repo.insert(
           RepoCommit.changeset(%RepoCommit{}, %{repo_id: repo_id, commit_hash: commit_hash}),
           on_conflict: :nothing,
           conflict_target: [:repo_id, :commit_hash]
         ) do
      {:ok, _} -> :ok
      {:error, cs} -> Repo.rollback({:repo_commit_insert_failed, cs})
    end
  end

  defp insert_repo_blobs!(repo_id, children) when is_list(children) do
    children
    |> Enum.map(fn %{blake3: blake3} -> String.downcase(blake3) end)
    |> Enum.uniq()
    |> Enum.each(fn blake3 -> insert_one_repo_blob!(repo_id, blake3) end)
  end

  defp insert_one_repo_blob!(repo_id, blake3) do
    case Repo.insert(
           RepoBlob.changeset(%RepoBlob{}, %{repo_id: repo_id, blake3: blake3}),
           on_conflict: :nothing,
           conflict_target: [:repo_id, :blake3]
         ) do
      {:ok, _} -> :ok
      {:error, cs} -> Repo.rollback({:repo_blob_insert_failed, cs})
    end
  end

  defp insert_blob_origins!(children, commit_hash, author_sub) when is_list(children) do
    now = DateTime.utc_now() |> DateTime.truncate(:microsecond)

    children
    |> Enum.map(fn %{blake3: blake3} -> String.downcase(blake3) end)
    |> Enum.uniq()
    |> Enum.each(fn blake3 -> insert_one_origin!(blake3, commit_hash, author_sub, now) end)
  end

  defp insert_one_origin!(blake3, commit_hash, author_sub, now) do
    case Repo.insert(
           BlobOrigin.changeset(%BlobOrigin{}, %{
             blake3: blake3,
             first_commit_hash: commit_hash,
             author_sub: author_sub,
             first_seen_at: now
           }),
           on_conflict: :nothing,
           conflict_target: :blake3
         ) do
      {:ok, _} -> :ok
      {:error, cs} -> Repo.rollback({:blob_origin_insert_failed, cs})
    end
  end
end
