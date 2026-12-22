defmodule AssetsWeb.OperatorControllerTest do
  use AssetsWeb.ConnCase, async: false

  @valid_operator %{
    operator_id: "11111111-1111-4111-8111-111111111111",
    display_name: "FRICK Lab A",
    handle_domain: "a.example"
  }

  setup do
    previous_operator = Application.get_env(:assets, :operator)
    previous_rate_limit = Application.get_env(:assets, Assets.RateLimit)
    Assets.RateLimit.reset()

    on_exit(fn ->
      Application.put_env(:assets, :operator, previous_operator)
      Application.put_env(:assets, Assets.RateLimit, previous_rate_limit)
      Assets.RateLimit.reset()
    end)

    :ok
  end

  describe "GET /api/v1/operator" do
    test "returns 404 with operator_not_configured when operator is unset", %{conn: conn} do
      Application.put_env(:assets, :operator, nil)

      conn = get(conn, "/api/v1/operator")
      body = json_response(conn, 404)

      assert body == %{
               "errors" => %{
                 "code" => "operator_not_configured",
                 "detail" => "operator not configured"
               }
             }
    end

    test "returns 200 with strictly 4 public fields and no internal URLs, secrets, or endorsement flags",
         %{conn: conn} do
      Application.put_env(:assets, :operator, @valid_operator)

      conn = get(conn, "/api/v1/operator")
      body = json_response(conn, 200)

      assert body == %{
               "schema_version" => 1,
               "operator_id" => @valid_operator.operator_id,
               "display_name" => @valid_operator.display_name,
               "handle_domain" => @valid_operator.handle_domain
             }

      assert Map.keys(body) |> Enum.sort() == [
               "display_name",
               "handle_domain",
               "operator_id",
               "schema_version"
             ]

      refute Map.has_key?(body, "verified")
      refute Map.has_key?(body, "official")
      refute Map.has_key?(body, "world_base_url")
      refute Map.has_key?(body, "cas_s3")
      refute Map.has_key?(body, "users")
    end

    test "enforces rate limit and returns 429 when exceeded", %{conn: conn} do
      Application.put_env(:assets, :operator, @valid_operator)

      current_rl = Application.get_env(:assets, Assets.RateLimit, [])
      limits = Keyword.get(current_rl, :limits, %{})

      tight_limits =
        Map.put(limits, :operator_info, %{
          ip: %{limit: 2, period_ms: 60_000}
        })

      Application.put_env(
        :assets,
        Assets.RateLimit,
        Keyword.put(current_rl, :limits, tight_limits)
      )

      Assets.RateLimit.reset()

      assert json_response(get(conn, "/api/v1/operator"), 200)["schema_version"] == 1
      assert json_response(get(conn, "/api/v1/operator"), 200)["schema_version"] == 1

      rate_limited = get(conn, "/api/v1/operator")
      assert json_response(rate_limited, 429)
      assert get_resp_header(rate_limited, "retry-after") != []
    end
  end
end
