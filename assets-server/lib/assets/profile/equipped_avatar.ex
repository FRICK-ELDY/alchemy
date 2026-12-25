defmodule Assets.Profile.EquippedAvatar do
  @moduledoc """
  Per-account canonical equipped avatar pointer (`equipped_avatars`, s-1155).

  Guarantees:
  - At most one equipped avatar reference per `owner_sub` (primary key).
  - Requires non-empty `owner_sub` and `drive_node_id`.

  Non-guarantees:
  - Ownership or `BlobGrant` verification (enforced fail-closed by `Assets.Profile`).
  """

  use Ecto.Schema
  import Ecto.Changeset

  @type t :: %__MODULE__{
          owner_sub: String.t() | nil,
          drive_node_id: String.t() | nil,
          inserted_at: DateTime.t() | nil,
          updated_at: DateTime.t() | nil
        }

  @primary_key {:owner_sub, :string, autogenerate: false}
  @foreign_key_type :string

  schema "equipped_avatars" do
    field :drive_node_id, :string

    timestamps(type: :utc_datetime_usec)
  end

  @doc "Build a changeset for upserting an equipped avatar pointer."
  @spec changeset(t(), map()) :: Ecto.Changeset.t()
  def changeset(record, attrs) do
    record
    |> cast(attrs, [:owner_sub, :drive_node_id])
    |> validate_required([:owner_sub, :drive_node_id])
    |> validate_length(:owner_sub, min: 1, max: 128)
    |> validate_length(:drive_node_id, min: 1, max: 128)
  end
end
