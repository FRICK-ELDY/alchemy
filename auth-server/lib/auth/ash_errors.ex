defmodule Auth.AshErrors do
  @moduledoc false

  @spec not_found?(term()) :: boolean()
  def not_found?(%Ash.Error.Query.NotFound{}), do: true

  def not_found?(%Ash.Error.Invalid{errors: errors}) when is_list(errors) do
    Enum.any?(errors, &not_found?/1)
  end

  def not_found?(_), do: false

  # Ash stringifies unknown exceptions: "** (Postgrex.Error) ERROR 42703 (undefined_column) ...".
  # Only the module name and SQLSTATE at the fixed start of the string are captured.
  @unknown_error_prefix ~r/\A\*\* \(([A-Z][A-Za-z0-9_.]*)\)(?: [A-Z]+ ([0-9A-Z]{5}) )?/

  @doc """
  Classifies an error for logs: the names of the leaf exception modules (and the SQLSTATE of a
  database error), never their messages or values (those can carry query parameters and row
  contents such as token hashes).
  """
  @spec reason(term()) :: String.t()
  def reason(error) do
    case error |> leaf_names() |> Enum.uniq() do
      [] -> "unclassified"
      names -> Enum.join(names, ",")
    end
  end

  defp leaf_names(errors) when is_list(errors), do: Enum.flat_map(errors, &leaf_names/1)
  defp leaf_names(%{errors: [_ | _] = errors}), do: leaf_names(errors)

  defp leaf_names(%Ash.Error.Unknown.UnknownError{error: message}) when is_binary(message) do
    case Regex.run(@unknown_error_prefix, message, capture: :all_but_first) do
      [module, sqlstate] -> ["#{module}(#{sqlstate})"]
      [module] -> [module]
      nil -> [inspect(Ash.Error.Unknown.UnknownError)]
    end
  end

  defp leaf_names(%module{} = error) when is_exception(error), do: [inspect(module)]
  defp leaf_names(reason) when is_atom(reason) and not is_nil(reason), do: [inspect(reason)]
  defp leaf_names(_), do: []
end
