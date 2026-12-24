defmodule World.Repo.Migrations.RoomsS1115Federation do
  @moduledoc """
  s-1115: room-level `allow_federated_exhibit` opt-in flag (default false) and
  explicit operator-managed `federation_peers` ledger table.
  """
  use Ecto.Migration

  def up do
    alter table(:rooms) do
      add :allow_federated_exhibit, :boolean, null: false, default: false
    end

    create table(:federation_peers, primary_key: false) do
      add :operator_id, :string, primary_key: true
      add :display_name, :string, null: false
      add :exhibit_endpoint, :string, null: false
      add :entry_endpoint, :string, null: false
      add :receive_exhibits, :boolean, null: false, default: false
      add :publish_exhibits, :boolean, null: false, default: false
      add :suspended, :boolean, null: false, default: false
      add :outbound_token, :string
      add :inbound_token_hash, :string

      timestamps(type: :utc_datetime)
    end
  end

  def down do
    drop table(:federation_peers)

    alter table(:rooms) do
      remove :allow_federated_exhibit
    end
  end
end
