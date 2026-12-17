defmodule Assets.Vcs.Ref do
  @moduledoc """
  VcsRef — Branch (mutable head) or Tag (immutable pin) (x0064 / x00c9 / x00cc).

  Guarantees:
  - Ref name is unique per repo.
  - Tags are frozen (is_frozen=true): updating their commit_hash is rejected.
  - Branch heads may be advanced (fast-forward only) unless `protected`.
  - Points at content-addressed `commit_hash` (x00c9).
  - `protected` (x00cc): direct push / advance_branch → `:ref_protected`.

  Non-guarantees: 3-way merge, rebase, reflog, branch delete API.
  """

  use Ecto.Schema
  import Ecto.Changeset

  @type t :: %__MODULE__{}

  @kind_values ~w(branch tag)
  @name_max 255

  @primary_key {:ref_id, :string, autogenerate: false}
  @foreign_key_type :string

  schema "vcs_refs" do
    field :repo_id, :string
    field :name, :string
    field :kind, :string
    field :commit_hash, :string
    field :is_frozen, :boolean, default: false
    field :protected, :boolean, default: false

    timestamps(type: :utc_datetime_usec)
  end

  def changeset(ref, attrs) do
    ref
    |> cast(attrs, [:ref_id, :repo_id, :name, :kind, :commit_hash, :is_frozen, :protected])
    |> validate_required([:ref_id, :repo_id, :name, :kind, :commit_hash])
    |> validate_inclusion(:kind, @kind_values)
    |> validate_length(:name, min: 1, max: @name_max)
    |> validate_format(:name, ~r/^[^\x00-\x1f\/\\:*?"<>|]+$/,
      message: "contains invalid characters"
    )
    |> unique_constraint([:repo_id, :name], name: :vcs_refs_repo_id_name_index)
  end

  @doc "Update-only changeset for advancing a branch (must not be frozen)."
  def advance_changeset(ref, attrs) do
    ref
    |> cast(attrs, [:commit_hash])
    |> validate_required([:commit_hash])
    |> validate_not_frozen()
  end

  @doc "Owner toggles branch protection (branch only)."
  def protection_changeset(ref, attrs) do
    ref
    |> cast(attrs, [:protected])
    |> validate_required([:protected])
  end

  defp validate_not_frozen(changeset) do
    if get_field(changeset, :is_frozen) do
      add_error(changeset, :commit_hash, "tag is immutable — target cannot be changed")
    else
      changeset
    end
  end
end
