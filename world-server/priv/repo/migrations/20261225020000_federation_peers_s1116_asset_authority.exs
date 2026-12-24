defmodule World.Repo.Migrations.FederationPeersS1116AssetAuthority do
  @moduledoc """
  s-1116: explicit operator-approved external Assets authority columns on `federation_peers`.

  `allow_external_assets` defaults to `false` (fail-closed) and `asset_authority` is nullable.
  """
  use Ecto.Migration

  def up do
    alter table(:federation_peers) do
      add :asset_authority, :string
      add :allow_external_assets, :boolean, null: false, default: false
    end
  end

  def down do
    alter table(:federation_peers) do
      remove :allow_external_assets
      remove :asset_authority
    end
  end
end
