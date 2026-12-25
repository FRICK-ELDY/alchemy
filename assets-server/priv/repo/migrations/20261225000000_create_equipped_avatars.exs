defmodule Assets.Repo.Migrations.CreateEquippedAvatars do
  use Ecto.Migration

  @doc """
  EquippedAvatar: per-account canonical equipped avatar DriveNode reference (s-1155).

  One row per `owner_sub` (primary key). `drive_node_id` references a `drive_nodes`
  prefab owned by `owner_sub` (application invariant; no FK enforced, matching project convention).
  """
  def up do
    create table(:equipped_avatars, primary_key: false) do
      add :owner_sub, :string, primary_key: true, null: false
      add :drive_node_id, :string, null: false

      timestamps(type: :utc_datetime_usec)
    end

    create index(:equipped_avatars, [:drive_node_id])
  end

  def down do
    drop table(:equipped_avatars)
  end
end
