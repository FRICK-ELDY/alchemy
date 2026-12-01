defmodule World.Repo.Migrations.RoomsX0105DeniedSubs do
  @moduledoc """
  x0105: `denied_subs` — owner kick deny-list (JSON array of subs).
  """
  use Ecto.Migration

  def up do
    alter table(:rooms) do
      add :denied_subs, :text, null: false, default: "[]"
    end
  end

  def down do
    alter table(:rooms) do
      remove :denied_subs
    end
  end
end
