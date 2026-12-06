defmodule Auth.Accounts.Validations.CurrentTosVersion do
  @moduledoc """
  x014a: the `:tos_version` argument must equal the currently published Terms version.

  Defense in depth behind `Auth.Accounts.accept_tos/2`'s own stale check: a stale or
  forged version fails here too, so the user row is never stamped with it.
  """

  use Ash.Resource.Validation

  alias Ash.Error.Changes.InvalidArgument

  @impl true
  def validate(changeset, _opts, _context) do
    case Ash.Changeset.get_argument(changeset, :tos_version) do
      version when is_binary(version) ->
        if version == Auth.Tos.current_version() do
          :ok
        else
          {:error,
           InvalidArgument.exception(
             field: :tos_version,
             message: "is not the current Terms of Service version"
           )}
        end

      _other ->
        {:error, InvalidArgument.exception(field: :tos_version, message: "is required")}
    end
  end
end
