defmodule World.Repo.Migrations.RoomsS991CatalogPreview do
  @moduledoc """
  s-991: optional `display_name` and `description` preview fields on `rooms`
  (existing rows remain `nil`, falling back to `room_id` on clients).
  """
  use Ecto.Migration

  def up do
    alter table(:rooms) do
      add :display_name, :string
      add :description, :string
    end
  end

  def down do
    alter table(:rooms) do
      remove :description
      remove :display_name
    end
  end
end
