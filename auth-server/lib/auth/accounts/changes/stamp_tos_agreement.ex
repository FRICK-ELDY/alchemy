defmodule Auth.Accounts.Changes.StampTosAgreement do
  @moduledoc """
  Records the consent time and the agreed `tos_version`.

  `:register` stamps the currently published version. Actions that carry a `:tos_version`
  argument (`:accept_tos`, x014a) stamp **that presented version** instead; the paired
  `Auth.Accounts.Validations.CurrentTosVersion` rejects any presented version that is not the
  published one, so consent is never recorded against a version the user did not see.
  """

  use Ash.Resource.Change

  @impl true
  def change(changeset, _opts, _context) do
    version =
      case Ash.Changeset.get_argument(changeset, :tos_version) do
        version when is_binary(version) -> version
        _ -> Auth.Tos.current_version()
      end

    changeset
    |> Ash.Changeset.change_attribute(
      :tos_agreed_at,
      DateTime.utc_now() |> DateTime.truncate(:second)
    )
    |> Ash.Changeset.change_attribute(:tos_version, version)
  end
end
