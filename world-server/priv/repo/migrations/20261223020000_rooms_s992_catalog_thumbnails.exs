defmodule World.Repo.Migrations.RoomsS992CatalogThumbnails do
  @moduledoc """
  s-992: optional `thumbnail_uri` (`alch://` blob URI) field on `rooms`
  for lazy catalog card thumbnails (existing rows remain `nil`).
  """
  use Ecto.Migration

  def up do
    alter table(:rooms) do
      add :thumbnail_uri, :string
    end
  end

  def down do
    alter table(:rooms) do
      remove :thumbnail_uri
    end
  end
end
