defmodule Auth.Accounts.Validations.MinimumAge do
  @moduledoc """
  COPPA-style registration gate: declared birthday must be at least 13.

  Self-attested only — does not prove real-world age. Non-`Date` attribute
  values are ignored here because Ash type casting rejects them earlier.
  """

  use Ash.Resource.Validation

  alias Ash.Error.Changes.InvalidAttribute
  alias Auth.Accounts.AgeTier

  @impl true
  def validate(changeset, _opts, _context) do
    case Ash.Changeset.get_attribute(changeset, :birthday) do
      nil ->
        :ok

      %Date{} = birthday ->
        cond do
          # Future dates are owned by BirthdayInPast; avoid a second field error.
          Date.compare(birthday, Date.utc_today()) == :gt ->
            :ok

          AgeTier.eligible_to_register?(birthday) ->
            :ok

          true ->
            {:error,
             InvalidAttribute.exception(
               field: :birthday,
               message: "must be at least 13 years old"
             )}
        end

      # Prefer fail-closed if casting ever changes; Ash `:date` normally rejects earlier.
      _other ->
        {:error, InvalidAttribute.exception(field: :birthday, message: "is invalid")}
    end
  end
end
