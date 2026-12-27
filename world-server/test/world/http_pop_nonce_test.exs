defmodule World.HttpPop.NonceTest do
  use ExUnit.Case, async: false

  alias World.HttpPop
  alias World.HttpPop.Nonce
  alias World.TestPruneMetaHelpers

  setup do
    Nonce.ensure_table!()
    :ok
  end

  test "claim accepts once and rejects reuse" do
    jti = "jti-reuse-#{System.unique_integer([:positive])}"
    nonce = "n1"
    ts = System.system_time(:second)

    assert :ok = Nonce.claim(jti, nonce, ts)
    assert {:error, :pop_nonce_reused} = Nonce.claim(jti, nonce, ts)
  end

  test "claim TTL is pop_ts + skew (covers future-skewed window)" do
    jti = "jti-future-#{System.unique_integer([:positive])}"
    nonce = "n-future"
    now = System.system_time(:second)
    skew = HttpPop.skew_secs()
    # Host clock ahead: still within ±skew.
    ts = now + skew - 5

    assert :ok = Nonce.claim(jti, nonce, ts)
    assert {:ok, exp} = Nonce.consume_exp(jti, nonce)
    assert exp == ts + skew
    # At now+skew+1 the old claim-relative TTL (now+skew) would have pruned, but
    # skew still accepts this ts. Entry must outlive that point.
    assert exp > now + skew + 1
    assert {:error, :pop_nonce_reused} = Nonce.claim(jti, nonce, ts)
  end

  test "reclaim after expiry prune" do
    jti = "jti-expire-#{System.unique_integer([:positive])}"
    nonce = "n-expire"
    ts = System.system_time(:second)

    assert :ok = Nonce.claim(jti, nonce, ts)
    # Well past the 60s prune grace after `exp` (s-1185).
    assert :ok = Nonce.put_exp_for_test!(jti, nonce, ts - 3_600)
    assert :ok = Nonce.force_prune_expired!()
    assert :error = Nonce.consume_exp(jti, nonce)
    assert :ok = Nonce.claim(jti, nonce, ts)
  end

  test "invalid nonce shapes" do
    ts = System.system_time(:second)
    assert {:error, :invalid_pop_nonce} = Nonce.claim("", "n", ts)
    assert {:error, :invalid_pop_nonce} = Nonce.claim("jti", "", ts)
    assert {:error, :invalid_pop_nonce} = Nonce.claim("jti", String.duplicate("a", 129), ts)
    assert {:error, :invalid_pop_nonce} = Nonce.claim("jti", "n", -1)
  end

  test "force_prune keeps unexpired entries" do
    jti = "jti-keep-#{System.unique_integer([:positive])}"
    nonce = "n-keep"
    ts = System.system_time(:second)

    assert :ok = Nonce.claim(jti, nonce, ts)
    assert :ok = Nonce.force_prune_expired!()
    assert {:ok, _} = Nonce.consume_exp(jti, nonce)
    assert {:error, :pop_nonce_reused} = Nonce.claim(jti, nonce, ts)
  end

  describe "automatic prune via claim/3 (s-1185)" do
    setup do
      TestPruneMetaHelpers.isolate_last_prune!(Nonce)

      id = System.unique_integer([:positive])
      now = System.system_time(:second)
      stale = "jti-stale-#{id}"
      :ok = Nonce.put_exp_for_test!(stale, "n", now - 3_600)
      %{stale: stale, caller: "jti-caller-#{id}", now: now}
    end

    test "clock passing exp between skew check and claim does not reopen reuse", ctx do
      # Replay accepted by the skew check at pop_ts+skew, claimed one second later.
      pop_ts = ctx.now - HttpPop.skew_secs() - 1
      :ok = Nonce.put_exp_for_test!(ctx.caller, "n", pop_ts + HttpPop.skew_secs())

      assert {:error, :pop_nonce_reused} = Nonce.claim(ctx.caller, "n", pop_ts)
      # The prune did run during that call.
      assert :error = Nonce.consume_exp(ctx.stale, "n")
    end

    test "first call after boot prunes expired rows and keeps live nonces single-use", ctx do
      live = "jti-live-#{System.unique_integer([:positive])}"
      :ok = Nonce.put_exp_for_test!(live, "n", ctx.now + HttpPop.skew_secs())

      assert :ok = Nonce.claim(ctx.caller, "n", ctx.now)

      assert :error = Nonce.consume_exp(ctx.stale, "n")
      assert {:error, :pop_nonce_reused} = Nonce.claim(live, "n", ctx.now)
      assert {:error, :pop_nonce_reused} = Nonce.claim(ctx.caller, "n", ctx.now)
    end

    test "second call within the interval does not prune", ctx do
      assert :ok = Nonce.claim(ctx.caller, "n1", ctx.now)
      assert :error = Nonce.consume_exp(ctx.stale, "n")
      :ok = Nonce.put_exp_for_test!(ctx.stale, "n", ctx.now - 3_600)

      assert :ok = Nonce.claim(ctx.caller, "n2", ctx.now)
      assert {:ok, _} = Nonce.consume_exp(ctx.stale, "n")
    end

    test "prunes again once the interval has elapsed", ctx do
      TestPruneMetaHelpers.put_last_prune_ago!(Nonce, 5_000)

      assert :ok = Nonce.claim(ctx.caller, "n", ctx.now)
      assert :error = Nonce.consume_exp(ctx.stale, "n")
    end
  end
end
