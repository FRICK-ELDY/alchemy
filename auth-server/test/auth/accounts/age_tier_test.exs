defmodule Auth.Accounts.AgeTierTest do
  use ExUnit.Case, async: true

  alias Auth.Accounts.AgeTier

  @today ~D[2026-03-06]

  describe "eligible_to_register?/2" do
    test "rejects the day before the 13th birthday" do
      birthday = Date.shift(@today, year: -13) |> Date.add(1)
      refute AgeTier.eligible_to_register?(birthday, @today)
    end

    test "accepts on the 13th birthday" do
      birthday = Date.shift(@today, year: -13)
      assert AgeTier.eligible_to_register?(birthday, @today)
    end
  end

  describe "from_birthday/2" do
    test "returns minor for ages 13 through 17" do
      assert AgeTier.from_birthday(Date.shift(@today, year: -13), @today) == "minor"
      assert AgeTier.from_birthday(Date.shift(@today, year: -17), @today) == "minor"

      assert AgeTier.from_birthday(Date.shift(@today, year: -18) |> Date.add(1), @today) ==
               "minor"
    end

    test "returns adult from the 18th birthday" do
      assert AgeTier.from_birthday(Date.shift(@today, year: -18), @today) == "adult"
      assert AgeTier.from_birthday(Date.shift(@today, year: -40), @today) == "adult"
    end

    test "treats Feb 29 birthdays as turning age on Mar 1 in common years" do
      # 2008-02-29 → 13th calendar anniversary falls on 2021-03-01 under {month, day} compare
      assert AgeTier.eligible_to_register?(~D[2008-02-29], ~D[2021-02-28]) == false
      assert AgeTier.eligible_to_register?(~D[2008-02-29], ~D[2021-03-01]) == true
      assert AgeTier.from_birthday(~D[2008-02-29], ~D[2026-02-28]) == "minor"
      assert AgeTier.from_birthday(~D[2008-02-29], ~D[2026-03-01]) == "adult"
    end
  end
end
