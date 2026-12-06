defmodule World.Repo.Migrations.RoomsX0146ContentRating do
  @moduledoc """
  x0146: `content_rating` — `all_ages` | `adult_social` | `nsfw` (existing rows → `all_ages`).
  """
  use Ecto.Migration

  def up do
    alter table(:rooms) do
      add :content_rating, :string, null: false, default: "all_ages"
    end
  end

  def down do
    alter table(:rooms) do
      remove :content_rating
    end
  end
end
