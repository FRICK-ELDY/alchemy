defmodule World.ContentRatingTest do
  use ExUnit.Case, async: true

  alias World.AgeTier
  alias World.ContentRating

  describe "parse/1" do
    test "accepts the three wire names" do
      for rating <- ~w(all_ages adult_social nsfw) do
        assert {:ok, ^rating} = ContentRating.parse(rating)
      end
    end

    test "rejects unknown / non-binary values" do
      for bad <- ["", "ALL_AGES", "adult", "R18", nil, :all_ages, 1] do
        assert {:error, :invalid_content_rating} = ContentRating.parse(bad)
      end
    end

    test "default is all_ages" do
      assert ContentRating.default() == "all_ages"
    end
  end

  describe "rank/1 / promotion?/2 (x0147)" do
    test "orders all_ages < adult_social < nsfw; promotion is strictly stricter" do
      assert [0, 1, 2] = Enum.map(~w(all_ages adult_social nsfw), &ContentRating.rank/1)
      assert ContentRating.promotion?("all_ages", "adult_social")
      assert ContentRating.promotion?("adult_social", "nsfw")
      refute ContentRating.promotion?("nsfw", "nsfw")
      refute ContentRating.promotion?("nsfw", "all_ages")
    end
  end

  describe "authorize/2 (Hard AccessGate)" do
    test "adult may enter every rating" do
      for rating <- ContentRating.ratings() do
        assert :ok = ContentRating.authorize(rating, "adult")
      end
    end

    test "minor may enter only all_ages" do
      assert :ok = ContentRating.authorize("all_ages", "minor")

      for rating <- ~w(adult_social nsfw) do
        assert {:error, :content_rating_forbidden} = ContentRating.authorize(rating, "minor")
      end
    end

    test "unknown or missing tier fails closed like minor" do
      for tier <- [nil, "", "child", :adult, 18] do
        assert :ok = ContentRating.authorize("all_ages", tier)
        assert {:error, :content_rating_forbidden} = ContentRating.authorize("nsfw", tier)
      end
    end

    test "unknown rating is rejected even for adult" do
      assert {:error, :content_rating_forbidden} = ContentRating.authorize("bogus", "adult")
      assert {:error, :content_rating_forbidden} = ContentRating.authorize(nil, "adult")
    end
  end

  describe "AgeTier.from_claims/1" do
    test "adult claim is adult" do
      assert "adult" = AgeTier.from_claims(%{"age_tier" => "adult"})
    end

    test "minor, missing, unknown claim and non-map resolve to minor" do
      assert "minor" = AgeTier.from_claims(%{"age_tier" => "minor"})
      assert "minor" = AgeTier.from_claims(%{"sub" => "x"})
      assert "minor" = AgeTier.from_claims(%{"age_tier" => "ADULT"})
      assert "minor" = AgeTier.from_claims(%{"age_tier" => nil})
      assert "minor" = AgeTier.from_claims(nil)
      assert "minor" = AgeTier.from_claims("adult")
    end
  end
end
