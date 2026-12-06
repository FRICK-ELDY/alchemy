defmodule World.VoiceRoutingTest do
  use ExUnit.Case, async: true

  alias World.VoiceRouting

  describe "allow_p2p/1 (x014b: constant false this wave)" do
    test "is false for minor and adult" do
      refute VoiceRouting.allow_p2p("minor")
      refute VoiceRouting.allow_p2p("adult")
    end

    test "is false for missing / unknown tiers (fail-closed, no input widens it)" do
      for tier <- [nil, "", "unknown", :adult, 18, %{}] do
        assert VoiceRouting.allow_p2p(tier) == false
      end
    end
  end
end
