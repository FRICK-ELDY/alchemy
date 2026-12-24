defmodule Assets.Vcs.Promote do
  @moduledoc """
  Prefab → VcsRepo promotion (x0062 / x00c9 / x00ca / x00cb).

  Guarantees:
  - Port CBOR Tree/Commit encoding and verification, plus Origin Cert v2 Authorship
    signing, execute **outside** the database transaction.
  - The short database transaction re-checks ownership, prefab kind, CAS `blake3`
    immutability, and child BlobGrants before writing `VcsRepo`, `Object`s, `Commit`,
    `RepoCommit`, `main` ref, Authorship cert, `BlobOrigin`s, `RepoBlob`s, and
    updating the `Drive.Node`.
  - New repositories default to `visibility: "private"`.

  Non-guarantees: branch/tag management after promotion, push validation, or visibility
  updates (handled by `Assets.Vcs` and `Assets.Vcs.Push`).

  Internal implementation unit for `Assets.Vcs`; external callers should use `Assets.Vcs`.
  """

  alias Assets.Blobs
  alias Assets.Drive.Node
  alias Assets.Prefab.Payload
  alias Assets.Repo
  alias Assets.Vcs
  alias Assets.Vcs.BlobOrigin
  alias Assets.Vcs.Cert
  alias Assets.Vcs.Commit
  alias Assets.Vcs.Object
  alias Assets.Vcs.Repo, as: VcsRepo
  alias Assets.Vcs.RepoBlob
  alias Assets.Vcs.RepoCommit
  alias Assets.VcsObject

  @doc """
  Promote DriveNode(kind=prefab) to VcsRepo with content-addressed root Commit.

  Creates `main` branch pointing at the new commit_hash.
  New repos start as `visibility=private` and index Prefab child mesh blake3s
  into `vcs_repo_blobs` (RepoRead).
  Port IPC runs before the DB transaction; the TX re-checks ownership, prefab
  kind, CAS blake3 identity, and child grants, then writes only.
  """
  @spec promote_prefab(String.t(), String.t()) ::
          {:ok, %{repo: VcsRepo.t(), commit: Commit.t(), node: Node.t()}}
          | {:error, :not_found | :not_prefab | :no_grant | :invalid_prefab | term()}
  def promote_prefab(owner_sub, node_id) do
    with {:ok, prep} <- prepare_promote(owner_sub, node_id),
         # Sign outside TX unless Authorship already exists for this commit_hash.
         {:ok, authorship} <-
           Cert.prepare_authorship_unless_present(owner_sub, prep.commit_hash) do
      Repo.transaction(fn -> write_promote!(owner_sub, node_id, prep, authorship) end)
    end
  end

  @doc """
  Idempotent Prefab → VcsRepo promotion for HTTP (`POST /api/v1/drive/nodes/:node_id/promote_vcs`, s-1105).

  Promotes a `kind = "prefab"` Drive node via `promote_prefab/2`. If the owner's node is
  already promoted (`kind = "vcs_repo"` with a valid `vcs_repo_id`), returns the existing
  `repo_id`, default branch (`"main"`), and current `main` head commit hash idempotently.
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
  def promote_prefab_idempotent(owner_sub, node_id)
      when is_binary(owner_sub) and is_binary(node_id) do
    case promote_prefab(owner_sub, node_id) do
      {:ok, %{repo: repo, commit: commit, node: node}} ->
        head_bytes =
          case Vcs.get_object(commit.commit_hash) do
            {:ok, obj} -> obj.bytes
            _ -> nil
          end

        {:ok,
         %{
           repo_id: repo.repo_id,
           default_branch: "main",
           head_commit_hash: commit.commit_hash,
           head_commit_bytes: head_bytes,
           node: node
         }}

      {:error, :not_prefab} ->
        fetch_already_promoted(owner_sub, node_id)

      {:error, _} = err ->
        err
    end
  end

  defp fetch_already_promoted(owner_sub, node_id) do
    case Repo.get_by(Node, node_id: node_id, owner_sub: owner_sub) do
      %Node{kind: "vcs_repo", vcs_repo_id: repo_id} = node
      when is_binary(repo_id) and repo_id != "" ->
        with %VcsRepo{owner_sub: ^owner_sub} <- Repo.get(VcsRepo, repo_id),
             {:ok, vref} <- Vcs.get_ref(repo_id, "main") do
          head_bytes =
            case Vcs.get_object(vref.commit_hash) do
              {:ok, obj} -> obj.bytes
              _ -> nil
            end

          {:ok,
           %{
             repo_id: repo_id,
             default_branch: "main",
             head_commit_hash: vref.commit_hash,
             head_commit_bytes: head_bytes,
             node: node
           }}
        else
          _ -> {:error, :not_found}
        end

      %Node{} ->
        {:error, :not_prefab}

      nil ->
        {:error, :not_found}
    end
  end

  # ---------------------------------------------------------------------------
  # Private — promote prepare (Port IPC, no DB TX)
  # ---------------------------------------------------------------------------

  defp prepare_promote(owner_sub, node_id) do
    with {:ok, node} <- fetch_prefab_for_owner(owner_sub, node_id),
         {:ok, tree_json} <- Assets.CAS.read(node.blake3),
         {:ok, payload} <- decode_payload(tree_json),
         :ok <- Blobs.assert_child_grants(owner_sub, payload.children),
         {:ok, %{bytes: tree_bytes, hash_hex: tree_hash}} <- encode_tree(payload),
         created_at_ms = promote_created_at_ms(),
         {:ok, %{bytes: commit_bytes, hash_hex: commit_hash}} <-
           encode_commit(%{
             "tree" => tree_hash,
             "parents" => [],
             "generation" => 1,
             "author_sub" => owner_sub,
             "created_at_ms" => created_at_ms,
             "message" => "promote"
           }),
         :ok <- verify_object(tree_bytes, tree_hash, "tree"),
         :ok <- verify_object(commit_bytes, commit_hash, "commit") do
      {:ok,
       %{
         blake3: node.blake3,
         payload: payload,
         tree_bytes: tree_bytes,
         tree_hash: tree_hash,
         commit_bytes: commit_bytes,
         commit_hash: commit_hash,
         created_at_ms: created_at_ms
       }}
    else
      {:error, :not_found} = err -> err
      {:error, :not_prefab} = err -> err
      {:error, :no_grant} = err -> err
      {:error, :invalid_prefab} = err -> err
      {:error, {:cas_error, reason}} -> {:error, {:cas_error, reason}}
      {:error, reason} -> {:error, reason}
    end
  end

  defp fetch_prefab_for_owner(owner_sub, node_id) do
    case Repo.get_by(Node, node_id: node_id, owner_sub: owner_sub) do
      nil -> {:error, :not_found}
      %Node{kind: "prefab"} = node -> {:ok, node}
      %Node{} -> {:error, :not_prefab}
    end
  end

  defp fetch_prefab_for_owner!(owner_sub, node_id) do
    case fetch_prefab_for_owner(owner_sub, node_id) do
      {:ok, node} -> node
      {:error, reason} -> Repo.rollback(reason)
    end
  end

  defp decode_payload(tree_json) do
    case Payload.from_json(tree_json) do
      {:ok, payload} -> {:ok, payload}
      {:error, _} -> {:error, :invalid_prefab}
    end
  end

  defp assert_child_grants!(owner_sub, %Payload{children: children}) do
    case Blobs.assert_child_grants(owner_sub, children) do
      :ok -> :ok
      {:error, :no_grant} -> Repo.rollback(:no_grant)
    end
  end

  defp encode_tree(%Payload{} = payload) do
    children =
      payload.children
      |> Enum.sort_by(& &1.local_id, :asc)
      |> Enum.map(&child_to_port/1)

    case VcsObject.encode_tree(%{"children" => children}) do
      {:ok, result} -> {:ok, result}
      {:error, reason} -> {:error, {:vcs_object_encode_tree, reason}}
    end
  end

  defp child_to_port(%{local_id: lid, blake3: b3, trs: nil}) do
    %{"local_id" => lid, "blake3" => String.downcase(b3)}
  end

  defp child_to_port(%{local_id: lid, blake3: b3, trs: trs}) do
    %{
      "local_id" => lid,
      "blake3" => String.downcase(b3),
      "trs" => trs_to_b64(trs)
    }
  end

  # Port `encode_tree` re-runs normalize_f32 on decoded TRS. Do not reuse this
  # helper as a source of already-canonical stored bytes without that pass.
  defp trs_to_b64(%{translation: t, rotation: r, scale: s}) do
    floats = t ++ r ++ s

    bin =
      for f <- floats, into: <<>> do
        <<f32_bits(f)::little-float-32>>
      end

    Base.encode64(bin)
  end

  defp f32_bits(v) when is_integer(v), do: v * 1.0
  defp f32_bits(v) when is_float(v), do: v

  defp encode_commit(fields) do
    case VcsObject.encode_commit(fields) do
      {:ok, result} -> {:ok, result}
      {:error, reason} -> {:error, {:vcs_object_encode_commit, reason}}
    end
  end

  defp verify_object(bytes, expect_hash, expect_kind)
       when expect_kind in ["tree", "commit"] do
    case VcsObject.verify(bytes) do
      {:ok, %{"hash_hex" => ^expect_hash, "kind" => ^expect_kind}} ->
        :ok

      {:ok, %{"hash_hex" => ^expect_hash, "kind" => other}} ->
        {:error, {:kind_mismatch, other, expect_kind}}

      {:ok, %{"hash_hex" => ^expect_hash} = summary} ->
        {:error, {:invalid_summary, Map.take(summary, ["kind", "hash_hex"])}}

      {:ok, %{"hash_hex" => other}} when is_binary(other) ->
        {:error, {:hash_mismatch, other, expect_hash}}

      {:ok, summary} ->
        {:error, {:invalid_summary, summary}}

      {:error, reason} ->
        {:error, {:vcs_object_verify, reason}}
    end
  end

  # ---------------------------------------------------------------------------
  # Private — DB writes
  # ---------------------------------------------------------------------------

  defp insert_vcs_repo!(repo_id, owner_sub, node_id) do
    case Repo.insert(
           VcsRepo.changeset(%VcsRepo{}, %{
             repo_id: repo_id,
             owner_sub: owner_sub,
             node_id: node_id,
             visibility: "private"
           })
         ) do
      {:ok, repo} -> repo
      {:error, cs} -> Repo.rollback({:repo_insert_failed, cs})
    end
  end

  defp write_promote!(owner_sub, node_id, prep, authorship) do
    node = fetch_prefab_for_owner!(owner_sub, node_id)
    assert_prefab_unchanged!(node, prep.blake3)
    assert_child_grants!(owner_sub, prep.payload)

    repo_id = Vcs.generate_id()
    repo = insert_vcs_repo!(repo_id, owner_sub, node_id)

    insert_object!(prep.tree_hash, "tree", prep.tree_bytes)
    insert_object!(prep.commit_hash, "commit", prep.commit_bytes)

    commit =
      insert_commit!(%{
        commit_hash: prep.commit_hash,
        tree_hash: prep.tree_hash,
        generation: 1,
        author_sub: owner_sub,
        created_at_ms: prep.created_at_ms,
        message: "promote"
      })

    insert_repo_commit!(repo_id, prep.commit_hash)
    insert_main_branch!(repo_id, prep.commit_hash)
    # Idempotent: same commit_hash reuses the first Authorship row.
    Cert.insert_prepared_authorship!(authorship)
    insert_blob_origins!(prep.payload.children, prep.commit_hash, owner_sub)
    insert_repo_blobs!(repo_id, prep.payload.children)

    updated_node = update_drive_node_to_vcs!(node, repo_id)
    %{repo: repo, commit: commit, node: updated_node}
  end

  defp insert_repo_blobs!(repo_id, children) when is_list(children) do
    children
    |> Enum.map(fn %{blake3: blake3} -> String.downcase(blake3) end)
    |> Enum.uniq()
    |> Enum.each(fn blake3 ->
      case Repo.insert(
             RepoBlob.changeset(%RepoBlob{}, %{repo_id: repo_id, blake3: blake3}),
             on_conflict: :nothing,
             conflict_target: [:repo_id, :blake3]
           ) do
        {:ok, _} -> :ok
        {:error, cs} -> Repo.rollback({:repo_blob_insert_failed, cs})
      end
    end)
  end

  defp insert_blob_origins!(children, commit_hash, author_sub) when is_list(children) do
    now = DateTime.utc_now() |> DateTime.truncate(:microsecond)

    children
    |> Enum.map(fn %{blake3: blake3} -> String.downcase(blake3) end)
    |> Enum.uniq()
    |> Enum.each(fn blake3 ->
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
    end)
  end

  defp assert_prefab_unchanged!(%Node{blake3: blake3}, expect_blake3) do
    if blake3 == expect_blake3 do
      :ok
    else
      Repo.rollback(:prefab_changed)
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
      {:ok, _} -> assert_object_match!(hash, kind, bytes)
      {:error, cs} -> Repo.rollback({:object_insert_failed, cs})
    end
  end

  defp assert_object_match!(hash, kind, bytes) do
    case Repo.get(Object, hash) do
      %Object{kind: ^kind, bytes: ^bytes} -> :ok
      %Object{} -> Repo.rollback({:object_content_mismatch, hash})
      nil -> Repo.rollback({:object_insert_failed, :missing_after_insert})
    end
  end

  defp insert_commit!(attrs) when is_map(attrs) do
    commit_hash = Map.fetch!(attrs, :commit_hash)

    case Repo.get(Commit, commit_hash) do
      %Commit{} = existing -> assert_commit_match!(existing, attrs)
      nil -> insert_commit_new!(attrs)
    end
  end

  defp insert_commit_new!(attrs) do
    commit_hash = Map.fetch!(attrs, :commit_hash)

    case Repo.insert(Commit.changeset(%Commit{}, attrs),
           on_conflict: :nothing,
           conflict_target: :commit_hash
         ) do
      {:ok, _} ->
        case Repo.get(Commit, commit_hash) do
          %Commit{} = c -> assert_commit_match!(c, attrs)
          nil -> Repo.rollback({:commit_insert_failed, :missing_after_insert})
        end

      {:error, cs} ->
        Repo.rollback({:commit_insert_failed, cs})
    end
  end

  defp assert_commit_match!(%Commit{} = c, attrs) do
    if commit_fields_match?(c, attrs) do
      c
    else
      Repo.rollback({:commit_content_mismatch, c.commit_hash})
    end
  end

  defp commit_fields_match?(%Commit{} = c, attrs) do
    c.tree_hash == Map.fetch!(attrs, :tree_hash) and
      c.generation == Map.fetch!(attrs, :generation) and
      c.author_sub == Map.fetch!(attrs, :author_sub) and
      c.created_at_ms == Map.fetch!(attrs, :created_at_ms) and
      c.message == Map.fetch!(attrs, :message)
  end

  defp insert_repo_commit!(repo_id, commit_hash) do
    case Repo.insert(
           RepoCommit.changeset(%RepoCommit{}, %{repo_id: repo_id, commit_hash: commit_hash})
         ) do
      {:ok, _} -> :ok
      {:error, cs} -> Repo.rollback({:repo_commit_insert_failed, cs})
    end
  end

  defp insert_main_branch!(repo_id, commit_hash) do
    case Vcs.create_ref(repo_id, "main", "branch", commit_hash, false) do
      {:ok, _} -> :ok
      {:error, reason} -> Repo.rollback({:main_branch_failed, reason})
    end
  end

  defp update_drive_node_to_vcs!(%Node{} = node, repo_id) do
    case Repo.update(Node.changeset(node, %{kind: "vcs_repo", vcs_repo_id: repo_id})) do
      {:ok, updated} -> updated
      {:error, cs} -> Repo.rollback({:node_update_failed, cs})
    end
  end

  # Test-only: `Application.put_env(:assets, :vcs_test_created_at_ms, ms)`.
  defp promote_created_at_ms do
    if mix_test_env?() do
      case Application.get_env(:assets, :vcs_test_created_at_ms) do
        ms when is_integer(ms) and ms >= 0 -> ms
        _ -> System.system_time(:millisecond)
      end
    else
      System.system_time(:millisecond)
    end
  end

  defp mix_test_env? do
    Code.ensure_loaded?(Mix) and function_exported?(Mix, :env, 0) and Mix.env() == :test
  end
end
