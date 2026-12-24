defmodule AuthWeb.Plugs.RateLimitTest do
  use AuthWeb.ConnCase, async: false

  import Auth.AccountsFixtures

  alias Auth.RateLimit

  @strict_limits %{
    login: %{
      ip: %{limit: 2, period_ms: 60_000},
      identifier: %{limit: 2, period_ms: 60_000}
    },
    register: %{
      ip: %{limit: 2, period_ms: 60_000},
      email: %{limit: 2, period_ms: 60_000}
    },
    refresh: %{
      ip: %{limit: 2, period_ms: 60_000},
      token: %{limit: 2, period_ms: 60_000}
    },
    social_mutate: %{
      ip: %{limit: 2, period_ms: 60_000},
      user: %{limit: 2, period_ms: 60_000}
    },
    social_read: %{
      ip: %{limit: 2, period_ms: 60_000},
      user: %{limit: 2, period_ms: 60_000}
    }
  }

  setup do
    RateLimit.reset()
    previous = Application.get_env(:auth, RateLimit)
    previous_proxies = Application.get_env(:auth, :trusted_proxies)

    Application.put_env(:auth, RateLimit, Keyword.put(previous || [], :limits, @strict_limits))
    # with_ip/2 pins peer to 127.0.0.1; keep that peer trusted so XFF is honored.
    Application.put_env(:auth, :trusted_proxies, ["127.0.0.1", "::1"])

    on_exit(fn ->
      case previous do
        nil -> Application.delete_env(:auth, RateLimit)
        value -> Application.put_env(:auth, RateLimit, value)
      end

      case previous_proxies do
        nil -> Application.delete_env(:auth, :trusted_proxies)
        value -> Application.put_env(:auth, :trusted_proxies, value)
      end
    end)

    :ok
  end

  defp with_ip(conn, ip) do
    conn
    |> Map.put(:remote_ip, {127, 0, 0, 1})
    |> Plug.Conn.put_req_header("x-forwarded-for", ip)
  end

  # Public TEST-NET ranges only — RemoteIp drops reserved/private XFF hops.
  defp unique_client_ip do
    n = System.unique_integer([:positive, :monotonic])
    host = rem(n, 254) + 1

    case rem(div(n, 254), 3) do
      0 -> "192.0.2.#{host}"
      1 -> "198.51.100.#{host}"
      2 -> "203.0.113.#{host}"
    end
  end

  defp put_social_limits(limits) do
    previous = Application.get_env(:auth, RateLimit)
    Application.put_env(:auth, RateLimit, Keyword.put(previous || [], :limits, limits))
    RateLimit.reset()

    on_exit(fn ->
      case previous do
        nil -> Application.delete_env(:auth, RateLimit)
        value -> Application.put_env(:auth, RateLimit, value)
      end
    end)
  end

  defp social_base_limits(social_mutate, social_read \\ nil) do
    %{
      login: %{
        ip: %{limit: 10_000, period_ms: 60_000},
        identifier: %{limit: 10_000, period_ms: 60_000}
      },
      register: %{
        ip: %{limit: 10_000, period_ms: 60_000},
        email: %{limit: 10_000, period_ms: 60_000}
      },
      refresh: %{
        ip: %{limit: 10_000, period_ms: 60_000},
        token: %{limit: 10_000, period_ms: 60_000}
      },
      social_mutate: social_mutate,
      social_read:
        social_read ||
          %{
            ip: %{limit: 10_000, period_ms: 60_000},
            user: %{limit: 10_000, period_ms: 60_000}
          }
    }
  end

  describe "POST /api/v1/auth/login" do
    setup do
      user_fixture(%{username: "rate_user", email: "rate@example.com"})
      :ok
    end

    test "returns 429 when the IP limit is exceeded", %{conn: conn} do
      client_ip = unique_client_ip()
      conn = with_ip(conn, client_ip)
      assert AuthWeb.ClientIp.from_conn(conn) == client_ip

      for _ <- 1..2 do
        response =
          post(conn, ~p"/api/v1/auth/login", %{
            "identifier" => "rate@example.com",
            "password" => "Wrong-password1"
          })

        assert json_response(response, 401)
      end

      response =
        post(conn, ~p"/api/v1/auth/login", %{
          "identifier" => "rate@example.com",
          "password" => "Wrong-password1"
        })

      assert %{"errors" => %{"detail" => "Too many requests"}} = json_response(response, 429)

      [retry_after] = get_resp_header(response, "retry-after")
      assert String.to_integer(retry_after) in 1..60
    end

    test "returns 429 when the identifier limit is exceeded", %{conn: conn} do
      for index <- 1..2 do
        conn =
          conn
          |> with_ip("10.0.0.#{index}")
          |> post(~p"/api/v1/auth/login", %{
            "identifier" => "rate@example.com",
            "password" => "Wrong-password1"
          })

        assert json_response(conn, 401)
      end

      conn =
        conn
        |> with_ip("10.0.0.99")
        |> post(~p"/api/v1/auth/login", %{
          "identifier" => "rate@example.com",
          "password" => "Wrong-password1"
        })

      assert json_response(conn, 429)
    end

    test "returns 429 when the short window is exceeded (x010f)", %{conn: conn} do
      previous = Application.get_env(:auth, RateLimit)

      short_limits = %{
        login: %{
          ip: %{
            limit: 10_000,
            period_ms: 60_000,
            short: %{limit: 2, period_ms: 10_000}
          },
          identifier: %{
            limit: 10_000,
            period_ms: 60_000,
            short: %{limit: 2, period_ms: 10_000}
          }
        },
        register: @strict_limits.register,
        refresh: @strict_limits.refresh,
        social_mutate: @strict_limits.social_mutate
      }

      Application.put_env(:auth, RateLimit, Keyword.put(previous || [], :limits, short_limits))
      RateLimit.reset()

      client_ip = unique_client_ip()
      conn = with_ip(conn, client_ip)

      for _ <- 1..2 do
        response =
          post(conn, ~p"/api/v1/auth/login", %{
            "identifier" => "rate@example.com",
            "password" => "Wrong-password1"
          })

        assert json_response(response, 401)
      end

      response =
        post(conn, ~p"/api/v1/auth/login", %{
          "identifier" => "rate@example.com",
          "password" => "Wrong-password1"
        })

      assert %{"errors" => %{"detail" => "Too many requests"}} = json_response(response, 429)
      assert get_resp_header(response, "retry-after") != []
    end

    test "allows successful login below the limit", %{conn: conn} do
      conn =
        with_ip(conn, "10.20.30.50")
        |> post(~p"/api/v1/auth/login", %{
          "identifier" => "rate@example.com",
          "password" => default_password()
        })

      assert %{"access_token" => _} = json_response(conn, 200)
    end

    test "falls back to remote_ip when x-forwarded-for is blank", %{conn: conn} do
      exhausted_conn =
        conn
        |> Map.put(:remote_ip, {10, 0, 0, 1})
        |> Plug.Conn.delete_req_header("x-forwarded-for")

      for index <- 1..2 do
        exhausted_conn =
          post(exhausted_conn, ~p"/api/v1/auth/login", %{
            "identifier" => "blank-ip-#{index}@example.com",
            "password" => "Wrong-password1"
          })

        assert json_response(exhausted_conn, 401)
      end

      assert json_response(
               post(exhausted_conn, ~p"/api/v1/auth/login", %{
                 "identifier" => "blank-ip-3@example.com",
                 "password" => "Wrong-password1"
               }),
               429
             )

      other_conn =
        conn
        |> Map.put(:remote_ip, {10, 0, 0, 2})
        |> Plug.Conn.delete_req_header("x-forwarded-for")
        |> post(~p"/api/v1/auth/login", %{
          "identifier" => "other-remote@example.com",
          "password" => "Wrong-password1"
        })

      assert json_response(other_conn, 401)
    end

    test "ignores spoofed x-forwarded-for from untrusted peers", %{conn: conn} do
      attacker_ip = {203, 0, 113, 10}

      for index <- 1..2 do
        conn =
          conn
          |> Map.put(:remote_ip, attacker_ip)
          |> Plug.Conn.put_req_header("x-forwarded-for", "1.1.1.#{index}")
          |> post(~p"/api/v1/auth/login", %{
            "identifier" => "spoof-#{index}@example.com",
            "password" => "Wrong-password1"
          })

        assert json_response(conn, 401)
      end

      conn =
        conn
        |> Map.put(:remote_ip, attacker_ip)
        |> Plug.Conn.put_req_header("x-forwarded-for", "8.8.8.8")
        |> post(~p"/api/v1/auth/login", %{
          "identifier" => "spoof-3@example.com",
          "password" => "Wrong-password1"
        })

      assert json_response(conn, 429)
    end
  end

  describe "POST /api/v1/auth/register" do
    test "returns 429 when the email limit is exceeded", %{conn: conn} do
      for index <- 1..2 do
        conn =
          conn
          |> with_ip("10.1.0.#{index}")
          |> post(~p"/api/v1/auth/register", %{
            "username" => "user#{index}",
            "email" => "same@example.com",
            "password" => default_password(),
            "birthday" => "2000-01-31",
            "tos_agreed" => true
          })

        assert conn.status in [201, 422]
      end

      conn =
        conn
        |> with_ip("10.1.0.99")
        |> post(~p"/api/v1/auth/register", %{
          "username" => "another",
          "email" => "same@example.com",
          "password" => default_password(),
          "birthday" => "2000-01-31",
          "tos_agreed" => true
        })

      assert json_response(conn, 429)
    end
  end

  describe "POST /api/v1/auth/refresh" do
    setup do
      user = user_fixture()
      {:ok, session} = Auth.Accounts.issue_session(user, true)
      %{refresh_token: session.refresh_token}
    end

    test "returns 429 when the token family limit is exceeded", %{refresh_token: refresh_token} do
      current_token =
        Enum.reduce(1..2, refresh_token, fn index, token ->
          conn =
            build_conn()
            |> with_ip("10.2.0.#{index}")
            |> post(~p"/api/v1/auth/refresh", %{"refresh_token" => token})

          assert %{"refresh_token" => next_token} = json_response(conn, 200)
          next_token
        end)

      conn =
        build_conn()
        |> with_ip("10.2.0.99")
        |> post(~p"/api/v1/auth/refresh", %{"refresh_token" => current_token})

      assert json_response(conn, 429)
    end
  end

  describe "POST /api/v1/social/follows/:user_id (x0043)" do
    setup do
      alice = user_fixture(%{username: "social_rate_alice"})
      bob = user_fixture(%{username: "social_rate_bob"})
      carol = user_fixture(%{username: "social_rate_carol"})
      dave = user_fixture(%{username: "social_rate_dave"})
      eve = user_fixture(%{username: "social_rate_eve"})
      {:ok, alice_session} = Auth.Accounts.issue_session(alice, false)
      {:ok, bob_session} = Auth.Accounts.issue_session(bob, false)

      %{
        alice_token: alice_session.access_token,
        bob_token: bob_session.access_token,
        targets: [carol, dave, eve]
      }
    end

    test "returns 429 when the user limit is exceeded", %{
      conn: conn,
      alice_token: token,
      targets: [carol, dave, eve]
    } do
      put_social_limits(
        social_base_limits(%{
          ip: %{limit: 10_000, period_ms: 60_000},
          user: %{limit: 2, period_ms: 60_000}
        })
      )

      for target <- [carol, dave] do
        conn =
          conn
          |> with_ip("10.3.0.1")
          |> put_req_header("authorization", "Bearer #{token}")
          |> post("/api/v1/social/follows/#{target.id}")

        assert %{"ok" => true} = json_response(conn, 200)
      end

      conn =
        conn
        |> with_ip("10.3.0.1")
        |> put_req_header("authorization", "Bearer #{token}")
        |> post("/api/v1/social/follows/#{eve.id}")

      assert %{"errors" => %{"detail" => "Too many requests"}} = json_response(conn, 429)
      [retry_after] = get_resp_header(conn, "retry-after")
      assert String.to_integer(retry_after) in 1..60
    end

    test "returns 429 when the IP limit is exceeded across users", %{
      conn: conn,
      alice_token: alice_token,
      bob_token: bob_token,
      targets: [carol, dave, eve]
    } do
      # NAT-shared IP: different Bearer users still share the IP bucket.
      put_social_limits(
        social_base_limits(%{
          ip: %{limit: 2, period_ms: 60_000},
          user: %{limit: 10_000, period_ms: 60_000}
        })
      )

      assert %{"ok" => true} =
               conn
               |> with_ip("10.3.0.50")
               |> put_req_header("authorization", "Bearer #{alice_token}")
               |> post("/api/v1/social/follows/#{carol.id}")
               |> json_response(200)

      assert %{"ok" => true} =
               conn
               |> with_ip("10.3.0.50")
               |> put_req_header("authorization", "Bearer #{bob_token}")
               |> post("/api/v1/social/follows/#{dave.id}")
               |> json_response(200)

      conn =
        conn
        |> with_ip("10.3.0.50")
        |> put_req_header("authorization", "Bearer #{alice_token}")
        |> post("/api/v1/social/follows/#{eve.id}")

      assert %{"errors" => %{"detail" => "Too many requests"}} = json_response(conn, 429)
      [retry_after] = get_resp_header(conn, "retry-after")
      assert String.to_integer(retry_after) in 1..60
    end
  end

  describe "POST /api/v1/social/friends/check (s-1124)" do
    setup do
      alice = user_fixture(%{username: "social_read_alice"})
      bob = user_fixture(%{username: "social_read_bob"})
      carol = user_fixture(%{username: "social_read_carol"})
      {:ok, alice_session} = Auth.Accounts.issue_session(alice, false)
      {:ok, bob_session} = Auth.Accounts.issue_session(bob, false)

      %{
        alice_token: alice_session.access_token,
        bob_token: bob_session.access_token,
        bob: bob,
        carol: carol
      }
    end

    test "returns 429 with Retry-After on short-window burst per user", %{
      conn: conn,
      alice_token: token,
      bob: bob
    } do
      put_social_limits(
        social_base_limits(
          %{
            ip: %{limit: 10_000, period_ms: 60_000},
            user: %{limit: 10_000, period_ms: 60_000}
          },
          %{
            ip: %{
              limit: 10_000,
              period_ms: 60_000,
              short: %{limit: 10_000, period_ms: 10_000}
            },
            user: %{
              limit: 10_000,
              period_ms: 60_000,
              short: %{limit: 2, period_ms: 10_000}
            }
          }
        )
      )

      client_ip = unique_client_ip()

      for _ <- 1..2 do
        response =
          conn
          |> with_ip(client_ip)
          |> put_req_header("authorization", "Bearer #{token}")
          |> post("/api/v1/social/friends/check", %{"user_ids" => [bob.id]})

        assert %{"friend_ids" => []} = json_response(response, 200)
      end

      response =
        conn
        |> with_ip(client_ip)
        |> put_req_header("authorization", "Bearer #{token}")
        |> post("/api/v1/social/friends/check", %{"user_ids" => [bob.id]})

      assert %{"errors" => %{"detail" => "Too many requests"}} = json_response(response, 429)
      [retry_after] = get_resp_header(response, "retry-after")
      assert String.to_integer(retry_after) in 1..10
    end

    test "returns 429 with Retry-After when the IP limit is exceeded across users", %{
      conn: conn,
      alice_token: alice_token,
      bob_token: bob_token,
      bob: bob,
      carol: carol
    } do
      put_social_limits(
        social_base_limits(
          %{
            ip: %{limit: 10_000, period_ms: 60_000},
            user: %{limit: 10_000, period_ms: 60_000}
          },
          %{
            ip: %{
              limit: 2,
              period_ms: 60_000,
              short: %{limit: 10_000, period_ms: 10_000}
            },
            user: %{
              limit: 10_000,
              period_ms: 60_000,
              short: %{limit: 10_000, period_ms: 10_000}
            }
          }
        )
      )

      shared_ip = unique_client_ip()

      assert %{"friend_ids" => []} =
               conn
               |> with_ip(shared_ip)
               |> put_req_header("authorization", "Bearer #{alice_token}")
               |> post("/api/v1/social/friends/check", %{"user_ids" => [carol.id]})
               |> json_response(200)

      assert %{"friend_ids" => []} =
               conn
               |> with_ip(shared_ip)
               |> put_req_header("authorization", "Bearer #{bob_token}")
               |> post("/api/v1/social/friends/check", %{"user_ids" => [carol.id]})
               |> json_response(200)

      response =
        conn
        |> with_ip(shared_ip)
        |> put_req_header("authorization", "Bearer #{alice_token}")
        |> post("/api/v1/social/friends/check", %{"user_ids" => [bob.id]})

      assert %{"errors" => %{"detail" => "Too many requests"}} = json_response(response, 429)
      [retry_after] = get_resp_header(response, "retry-after")
      assert String.to_integer(retry_after) in 1..60
    end

    test "does not consume :social_mutate budget even after friends/check hits 429", %{
      conn: conn,
      alice_token: token,
      bob: bob,
      carol: carol
    } do
      # :social_mutate allows exactly 1 request on both IP and user axes; if friends/check
      # touched either mutate bucket even once, the follow below would fail with 429.
      put_social_limits(
        social_base_limits(
          %{
            ip: %{limit: 1, period_ms: 60_000},
            user: %{limit: 1, period_ms: 60_000}
          },
          %{
            ip: %{limit: 2, period_ms: 60_000, short: %{limit: 2, period_ms: 10_000}},
            user: %{limit: 2, period_ms: 60_000, short: %{limit: 2, period_ms: 10_000}}
          }
        )
      )

      client_ip = unique_client_ip()

      for _ <- 1..2 do
        response =
          conn
          |> with_ip(client_ip)
          |> put_req_header("authorization", "Bearer #{token}")
          |> post("/api/v1/social/friends/check", %{"user_ids" => [bob.id]})

        assert %{"friend_ids" => []} = json_response(response, 200)
      end

      throttled =
        conn
        |> with_ip(client_ip)
        |> put_req_header("authorization", "Bearer #{token}")
        |> post("/api/v1/social/friends/check", %{"user_ids" => [bob.id]})

      assert %{"errors" => %{"detail" => "Too many requests"}} = json_response(throttled, 429)
      assert get_resp_header(throttled, "retry-after") != []

      follow_response =
        conn
        |> with_ip(client_ip)
        |> put_req_header("authorization", "Bearer #{token}")
        |> post("/api/v1/social/follows/#{carol.id}")

      assert %{"ok" => true} = json_response(follow_response, 200)
    end

    test "rejects unauthenticated requests with 401 before rate limiting", %{
      conn: conn,
      alice_token: token,
      bob: bob
    } do
      put_social_limits(
        social_base_limits(
          %{
            ip: %{limit: 10_000, period_ms: 60_000},
            user: %{limit: 10_000, period_ms: 60_000}
          },
          %{
            ip: %{limit: 1, period_ms: 60_000, short: %{limit: 1, period_ms: 10_000}},
            user: %{limit: 1, period_ms: 60_000, short: %{limit: 1, period_ms: 10_000}}
          }
        )
      )

      client_ip = unique_client_ip()

      for _ <- 1..3 do
        unauth =
          conn
          |> with_ip(client_ip)
          |> post("/api/v1/social/friends/check", %{"user_ids" => [bob.id]})

        assert json_response(unauth, 401)
      end

      # Unauthenticated rejections must not have consumed the IP's :social_read bucket.
      authed =
        conn
        |> with_ip(client_ip)
        |> put_req_header("authorization", "Bearer #{token}")
        |> post("/api/v1/social/friends/check", %{"user_ids" => [bob.id]})

      assert %{"friend_ids" => []} = json_response(authed, 200)
    end
  end
end
