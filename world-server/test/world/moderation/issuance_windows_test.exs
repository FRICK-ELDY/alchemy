defmodule World.Moderation.IssuanceWindowsTest do
  use ExUnit.Case, async: true

  alias World.Moderation.IssuanceWindows, as: W

  test "merge sorts and joins overlapping or touching windows" do
    assert W.merge([{10, 20}, {0, 5}, {5, 8}, {18, 25}, {30, 31}]) == [{0, 8}, {10, 25}, {30, 31}]
    assert W.merge([]) == []
  end

  test "intersect keeps only common spans (inclusive ends)" do
    a = [{0, 10}, {20, 30}]
    b = [{5, 22}, {30, 40}]
    assert W.intersect(a, b) == [{5, 10}, {20, 22}, {30, 30}]
    assert W.intersect(a, []) == []
    assert W.intersect([{0, 1}], [{2, 3}]) == []
  end

  test "intersect of one long window with many short ones" do
    shorts = for i <- 0..999, do: {i * 10, i * 10 + 5}
    assert length(W.intersect([{0, 100_000}], shorts)) == 1_000
  end

  test "covered? requires every timestamp inside a (skew-widened) window" do
    windows = [{100, 200}, {300, 400}]
    assert W.covered?([100, 150, 200, 300, 400], windows, 0)
    refute W.covered?([100, 250], windows, 0)
    assert W.covered?([250], windows, 50)
    refute W.covered?([99], windows, 0)
    assert W.covered?([99], windows, 1)
    refute W.covered?([1], [], 1_000)
    assert W.covered?([], [], 0)
  end

  test "covered? handles unsorted timestamps and thousands of windows" do
    windows = for i <- 0..4_999, do: {i * 100, i * 100 + 50}
    inside = for i <- 4_999..0//-1, do: i * 100 + 25
    assert W.covered?(inside, windows, 0)
    refute W.covered?([60 | inside], windows, 0)
  end
end
