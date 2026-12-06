defmodule World.Moderation.IssuanceWindows do
  @moduledoc """
  x0153: pure interval arithmetic for issuance-ledger validity windows (milliseconds).

  A user can accumulate thousands of ledger rows per room (every Token renewal is a row), so the
  verifier must not compare rows pairwise or frames × windows. Everything here is
  `O(n log n)`: rows are merged into disjoint sorted windows, two users' windows are intersected
  with one two-pointer sweep, and frame timestamps are checked against windows with another.

  Guarantees: windows are inclusive on both ends (a Token that expires in the same millisecond
  another starts still touches it); results are sorted and disjoint; `covered?/3` is exactly
  "every timestamp lies in some window widened by `skew_ms`".

  Non-guarantees: anything about what the rows mean (callers decide epoch / room scoping).
  """

  @type window :: {integer(), integer()}

  @doc "Sort and merge overlapping or touching windows."
  @spec merge([window()]) :: [window()]
  def merge(windows) do
    windows
    |> Enum.sort()
    |> Enum.reduce([], fn
      {from, to}, [{prev_from, prev_to} | rest] when from <= prev_to ->
        [{prev_from, max(prev_to, to)} | rest]

      window, acc ->
        [window | acc]
    end)
    |> Enum.reverse()
  end

  @doc "Intersection of two **merged** window lists (two-pointer sweep)."
  @spec intersect([window()], [window()]) :: [window()]
  def intersect(a, b), do: do_intersect(a, b, [])

  defp do_intersect([], _b, acc), do: Enum.reverse(acc)
  defp do_intersect(_a, [], acc), do: Enum.reverse(acc)

  defp do_intersect([{a_from, a_to} | a_rest] = a, [{b_from, b_to} | b_rest] = b, acc) do
    from = max(a_from, b_from)
    to = min(a_to, b_to)
    acc = if from <= to, do: [{from, to} | acc], else: acc

    # Advance whichever window ends first; the other may still overlap the next one.
    if a_to < b_to, do: do_intersect(a_rest, b, acc), else: do_intersect(a, b_rest, acc)
  end

  @doc """
  `true` when every timestamp lies inside some window widened by `skew_ms` on both sides.
  `windows` need not be merged; an empty window list covers nothing.
  """
  @spec covered?([integer()], [window()], non_neg_integer()) :: boolean()
  def covered?(timestamps, windows, skew_ms) do
    widened = windows |> Enum.map(fn {from, to} -> {from - skew_ms, to + skew_ms} end) |> merge()
    sweep(Enum.sort(timestamps), widened)
  end

  defp sweep([], _windows), do: true
  defp sweep(_timestamps, []), do: false

  defp sweep([ts | rest] = all, [{from, to} | windows]) do
    cond do
      ts < from -> false
      ts <= to -> sweep(rest, [{from, to} | windows])
      true -> sweep(all, windows)
    end
  end
end
