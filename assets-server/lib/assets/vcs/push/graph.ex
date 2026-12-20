defmodule Assets.Vcs.Push.Graph do
  @moduledoc """
  Commit DAG lookup, tip reachability, joining/new commit partitioning, and
  generation-bounded fast-forward verification for `Assets.Vcs.Push.Validation` (x00cc).

  Guarantees:
  - Commit lookup combines pushed commit summaries with persisted `Commit` / `CommitParent`
    rows, bounded by `@max_ff_visits` to prevent unbounded graph traversal.
  - Rejects pushes containing commits unreachable from the target tip.
  - Enforces joining commit cap (`<= 256`) and generation-bounded fast-forward ancestry.

  Non-guarantees: CBOR object verification, author/tree/blob/grant validation
  (`Assets.Vcs.Push.Validation`), or DB writes (`Assets.Vcs.Push.Writer`).

  Internal implementation unit for `Assets.Vcs.Push.Validation`.
  """

  import Ecto.Query, only: [from: 2]

  alias Assets.Repo
  alias Assets.Vcs.Commit
  alias Assets.Vcs.CommitParent
  alias Assets.Vcs.RepoCommit

  @max_new_commits 256
  @max_ff_visits 10_000

  @doc """
  Build a combined commit lookup map from pushed commit summaries and persisted DB rows,
  expanding parent chains from `tip_hash` and `push_commits`.
  """
  @spec build_commit_lookup(String.t(), map()) ::
          {:ok, map()} | {:error, :commit_graph_too_deep | {:missing_commit, String.t()}}
  def build_commit_lookup(tip_hash, push_commits) do
    seed =
      [tip_hash | Enum.flat_map(Map.values(push_commits), &List.wrap(&1.summary["parents_hex"]))]
      |> Enum.uniq()

    expand_commit_lookup(MapSet.new(seed), push_commits, %{}, 0)
  end

  @doc "Confirm that `tip` exists in the resolved commit lookup."
  @spec assert_tip_in_lookup(String.t(), map()) :: :ok | {:error, :missing_tip_commit}
  def assert_tip_in_lookup(tip, lookup) do
    if Map.has_key?(lookup, tip), do: :ok, else: {:error, :missing_tip_commit}
  end

  @doc "Return the set of all commit hashes reachable from `tip` within `lookup`."
  @spec reachable_from_tip(String.t(), map()) ::
          {:ok, MapSet.t(String.t())}
          | {:error, :commit_graph_too_deep | {:missing_commit, String.t()}}
  def reachable_from_tip(tip, lookup), do: walk_reachable([tip], MapSet.new(), lookup, 0)

  @doc "Reject any pushed commits that are not reachable from the target tip."
  @spec assert_no_unreachable_push_commits(map(), MapSet.t(String.t())) ::
          :ok | {:error, {:unreachable_commit, String.t()}}
  def assert_no_unreachable_push_commits(push_commits, reachable) do
    unreachable =
      push_commits
      |> Map.keys()
      |> Enum.reject(&MapSet.member?(reachable, &1))

    if unreachable == [], do: :ok, else: {:error, {:unreachable_commit, hd(unreachable)}}
  end

  @doc "Compute commits in `reachable` that are not yet linked to `repo_id`."
  @spec joining_commits(String.t(), MapSet.t(String.t())) :: {:ok, MapSet.t(String.t())}
  def joining_commits(repo_id, reachable) do
    hashes = MapSet.to_list(reachable)

    present =
      from(rc in RepoCommit,
        where: rc.repo_id == ^repo_id and rc.commit_hash in ^hashes,
        select: rc.commit_hash
      )
      |> Repo.all()
      |> MapSet.new()

    {:ok, MapSet.difference(reachable, present)}
  end

  @doc "Enforce the per-push joining commit limit (`<= 256`)."
  @spec assert_joining_limit(MapSet.t(String.t())) :: :ok | {:error, :too_many_commits}
  def assert_joining_limit(joining) do
    if MapSet.size(joining) <= @max_new_commits,
      do: :ok,
      else: {:error, :too_many_commits}
  end

  @doc "Select reachable pushed commits that do not yet exist in the global `commits` table."
  @spec select_new_commits(map(), MapSet.t(String.t())) :: {:ok, [map()]}
  def select_new_commits(push_commits, reachable) do
    push_hashes =
      push_commits
      |> Map.keys()
      |> Enum.filter(&MapSet.member?(reachable, &1))

    existing =
      push_hashes
      |> load_commits_and_parents()
      |> Map.keys()
      |> MapSet.new()

    new =
      push_hashes
      |> Enum.reject(&MapSet.member?(existing, &1))
      |> Enum.map(&Map.fetch!(push_commits, &1))

    {:ok, new}
  end

  @doc """
  Verify that `new_hash` fast-forwards from `old_hash` via first-parent walk bounded by
  `old_hash`'s generation and `@max_ff_visits`. `nil` `old_hash` (new branch) always passes.
  """
  @spec assert_fast_forward_push(String.t() | nil, String.t(), map()) ::
          :ok | {:error, :not_fast_forward}
  def assert_fast_forward_push(nil, _new_hash, _lookup), do: :ok

  def assert_fast_forward_push(old_hash, new_hash, lookup) do
    case Map.fetch(lookup, old_hash) do
      {:ok, %{generation: old_gen}} ->
        do_ff_check(old_hash, new_hash, old_gen, @max_ff_visits, lookup)

      :error ->
        {:error, :not_fast_forward}
    end
  end

  # ---------------------------------------------------------------------------
  # Private
  # ---------------------------------------------------------------------------

  defp expand_commit_lookup(_needed, _push, _acc, visits) when visits > @max_ff_visits do
    {:error, :commit_graph_too_deep}
  end

  defp expand_commit_lookup(needed, push_commits, acc, visits) do
    from_push = merge_push_entries(needed, push_commits, acc)

    missing =
      needed
      |> Enum.reject(&Map.has_key?(from_push, &1))

    db_rows = load_commits_and_parents(missing)
    merged = Map.merge(from_push, db_rows)

    still_missing = Enum.reject(needed, &Map.has_key?(merged, &1))

    if still_missing != [] do
      {:error, {:missing_commit, hd(still_missing)}}
    else
      parent_hashes =
        merged
        |> Map.values()
        |> Enum.flat_map(& &1.parents)
        |> Enum.reject(&Map.has_key?(merged, &1))

      if parent_hashes == [] do
        {:ok, merged}
      else
        next_needed = MapSet.new(Map.keys(merged) ++ parent_hashes)
        expand_commit_lookup(next_needed, push_commits, merged, visits + 1)
      end
    end
  end

  defp merge_push_entries(needed, push_commits, acc) do
    Enum.reduce(needed, acc, fn hash, map ->
      case Map.get(push_commits, hash) do
        %{summary: s} = push ->
          Map.put(map, hash, %{
            generation: s["generation"],
            parents: List.wrap(s["parents_hex"]),
            tree_hash: s["tree_hex"],
            author_sub: s["author_sub"],
            source: :push,
            push: push
          })

        nil ->
          map
      end
    end)
  end

  defp load_commits_and_parents([]), do: %{}

  defp load_commits_and_parents(hashes) do
    commits =
      from(c in Commit, where: c.commit_hash in ^hashes)
      |> Repo.all()
      |> Map.new(&{&1.commit_hash, &1})

    parents_by =
      from(p in CommitParent,
        where: p.commit_hash in ^hashes,
        order_by: [asc: p.idx]
      )
      |> Repo.all()
      |> Enum.group_by(& &1.commit_hash, & &1.parent_hash)

    hashes
    |> Enum.reduce(%{}, fn hash, acc ->
      case Map.get(commits, hash) do
        %Commit{} = c ->
          Map.put(acc, hash, %{
            generation: c.generation,
            parents: Map.get(parents_by, hash, []),
            tree_hash: c.tree_hash,
            author_sub: c.author_sub,
            source: :db
          })

        nil ->
          acc
      end
    end)
  end

  defp walk_reachable([], seen, _lookup, _visits), do: {:ok, seen}

  defp walk_reachable(_queue, _seen, _lookup, visits) when visits > @max_ff_visits do
    {:error, :commit_graph_too_deep}
  end

  defp walk_reachable([hash | rest], seen, lookup, visits) do
    if MapSet.member?(seen, hash) do
      walk_reachable(rest, seen, lookup, visits)
    else
      case Map.fetch(lookup, hash) do
        {:ok, %{parents: parents}} ->
          walk_reachable(parents ++ rest, MapSet.put(seen, hash), lookup, visits + 1)

        :error ->
          {:error, {:missing_commit, hash}}
      end
    end
  end

  defp do_ff_check(old, current, _old_gen, _visits, _lookup) when old == current, do: :ok
  defp do_ff_check(_old, _current, _old_gen, 0, _lookup), do: {:error, :not_fast_forward}

  defp do_ff_check(old, current, old_gen, visits, lookup) do
    with {:ok, meta} <- Map.fetch(lookup, current),
         :ok <- assert_ff_generation(meta.generation, old_gen),
         {:ok, parent} <- first_parent(meta.parents) do
      do_ff_check(old, parent, old_gen, visits - 1, lookup)
    else
      :error -> {:error, :not_fast_forward}
      {:error, _} = err -> err
    end
  end

  defp assert_ff_generation(gen, old_gen) when gen < old_gen, do: {:error, :not_fast_forward}
  defp assert_ff_generation(_gen, _old_gen), do: :ok

  defp first_parent([parent | _]), do: {:ok, parent}
  defp first_parent(_), do: {:error, :not_fast_forward}
end
