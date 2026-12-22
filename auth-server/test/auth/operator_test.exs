defmodule Auth.OperatorTest do
  use ExUnit.Case, async: false

  @moduledoc false

  alias Auth.Operator

  @valid_id "11111111-1111-4111-8111-111111111111"
  @valid_name "FRICK Lab A"
  @valid_domain "a.example"

  @env_keys ~w(OPERATOR_ID OPERATOR_DISPLAY_NAME OPERATOR_HANDLE_DOMAIN)

  setup do
    previous_operator = Application.get_env(:auth, :operator)
    previous_env = Map.new(@env_keys, &{&1, System.get_env(&1)})

    on_exit(fn ->
      Application.put_env(:auth, :operator, previous_operator)

      Enum.each(previous_env, fn
        {key, nil} -> System.delete_env(key)
        {key, value} -> System.put_env(key, value)
      end)
    end)

    :ok
  end

  describe "parse/1" do
    test "returns {:ok, nil} when unset" do
      assert {:ok, nil} == Operator.parse(nil)

      assert {:ok, nil} ==
               Operator.parse(%{operator_id: nil, display_name: nil, handle_domain: nil})

      assert {:ok, nil} ==
               Operator.parse(%{operator_id: "", display_name: "", handle_domain: ""})
    end

    test "accepts valid operator config and normalizes UUID and display_name" do
      assert {:ok,
              %{
                operator_id: @valid_id,
                display_name: @valid_name,
                handle_domain: @valid_domain
              }} ==
               Operator.parse(%{
                 operator_id: String.upcase(@valid_id),
                 display_name: "  #{@valid_name}  ",
                 handle_domain: @valid_domain
               })
    end

    test "accepts valid handle domains including boundary length 253" do
      valid_domains = [
        "a.example",
        "lab-1.frick-eldy.com",
        "sub.auth.example",
        "auth-lab.example",
        "123.example",
        # 63 + 1 + 63 + 1 + 63 + 1 + 61 = 253
        Enum.join(
          [
            String.duplicate("a", 63),
            String.duplicate("b", 63),
            String.duplicate("c", 63),
            String.duplicate("d", 61)
          ],
          "."
        )
      ]

      for domain <- valid_domains do
        assert byte_size(domain) <= 253

        assert {:ok, %{handle_domain: ^domain}} =
                 Operator.parse(%{
                   operator_id: @valid_id,
                   display_name: @valid_name,
                   handle_domain: domain
                 }),
               "expected #{inspect(domain)} to be accepted"
      end
    end

    test "rejects unknown or typo keys instead of silently treating as unset" do
      invalid_maps = [
        %{id: @valid_id},
        %{
          "operator_id" => @valid_id,
          "display_name" => @valid_name,
          "handle_domain" => @valid_domain
        },
        %{
          operator_id: @valid_id,
          display_name: @valid_name,
          handle_domain: @valid_domain,
          verified: true
        }
      ]

      for bad_map <- invalid_maps do
        assert {:error, :invalid_operator_config} == Operator.parse(bad_map)
      end
    end

    test "rejects partial configuration" do
      partials = [
        %{operator_id: @valid_id, display_name: nil, handle_domain: nil},
        %{operator_id: nil, display_name: @valid_name, handle_domain: nil},
        %{operator_id: nil, display_name: nil, handle_domain: @valid_domain},
        %{operator_id: @valid_id, display_name: @valid_name, handle_domain: ""},
        %{operator_id: @valid_id, display_name: "", handle_domain: @valid_domain},
        %{operator_id: "", display_name: @valid_name, handle_domain: @valid_domain}
      ]

      for partial <- partials do
        assert {:error, :incomplete_operator_config} == Operator.parse(partial)
      end
    end

    test "rejects invalid UUID" do
      invalid_ids = [
        "not-a-uuid",
        "11111111111141118111111111111111",
        " #{@valid_id} ",
        "11111111-1111-4111-8111-11111111111g"
      ]

      for bad_id <- invalid_ids do
        assert {:error, :invalid_operator_id} ==
                 Operator.parse(%{
                   operator_id: bad_id,
                   display_name: @valid_name,
                   handle_domain: @valid_domain
                 })
      end
    end

    test "rejects blank display_name" do
      for blank <- ["   ", "\t\n"] do
        assert {:error, :invalid_display_name} ==
                 Operator.parse(%{
                   operator_id: @valid_id,
                   display_name: blank,
                   handle_domain: @valid_domain
                 })
      end
    end

    test "rejects forbidden leading labels" do
      for label <- ~w(auth world assets relay www) do
        assert {:error, {:reserved_leading_label, ^label}} =
                 Operator.parse(%{
                   operator_id: @valid_id,
                   display_name: @valid_name,
                   handle_domain: "#{label}.example"
                 })
      end
    end

    test "rejects invalid handle_domain values" do
      over_253 =
        Enum.join(
          [
            String.duplicate("a", 63),
            String.duplicate("b", 63),
            String.duplicate("c", 63),
            String.duplicate("d", 62)
          ],
          "."
        )

      assert byte_size(over_253) == 254

      invalid_domains = [
        # scheme
        "https://a.example",
        "http://a.example",
        # trailing slash / path
        "a.example/",
        "a.example/path",
        # port
        "a.example:4002",
        # uppercase
        "A.example",
        "a.Example",
        # IP addresses
        "127.0.0.1",
        "192.168.0.1",
        "127.1",
        "::1",
        "2001:db8::1",
        "999.999.999.999",
        # single label
        "localhost",
        "example",
        # empty / leading / trailing dot
        ".a.example",
        "a.example.",
        "a..example",
        # leading / trailing hyphen
        "-a.example",
        "a-.example",
        "a.-example",
        "a.example-",
        # label > 63 bytes
        "#{String.duplicate("a", 64)}.example",
        # total > 253 bytes
        over_253,
        # invalid characters
        "a_b.example",
        "a b.example",
        " a.example",
        "例.example"
      ]

      for bad_domain <- invalid_domains do
        assert {:error, :invalid_handle_domain} ==
                 Operator.parse(%{
                   operator_id: @valid_id,
                   display_name: @valid_name,
                   handle_domain: bad_domain
                 }),
               "expected #{inspect(bad_domain)} to be rejected"
      end
    end
  end

  describe "from_env/1" do
    test "reads the three OPERATOR_* environment variables" do
      env = %{
        "OPERATOR_ID" => @valid_id,
        "OPERATOR_DISPLAY_NAME" => @valid_name,
        "OPERATOR_HANDLE_DOMAIN" => @valid_domain
      }

      assert {:ok,
              %{
                operator_id: @valid_id,
                display_name: @valid_name,
                handle_domain: @valid_domain
              }} == Operator.from_env(&Map.get(env, &1))

      assert {:ok, nil} == Operator.from_env(fn _ -> nil end)
    end
  end

  describe "validate_config!/0" do
    test "allows nil configuration and leaves operator unset" do
      Application.put_env(:auth, :operator, nil)
      assert :ok == Operator.validate_config!()
      assert Operator.info() == nil
      refute Operator.configured?()
    end

    test "normalizes and stores valid configuration" do
      Application.put_env(:auth, :operator, %{
        operator_id: String.upcase(@valid_id),
        display_name: "  #{@valid_name} ",
        handle_domain: @valid_domain
      })

      assert :ok == Operator.validate_config!()
      assert Operator.configured?()

      assert Operator.info() == %{
               operator_id: @valid_id,
               display_name: @valid_name,
               handle_domain: @valid_domain
             }
    end

    test "raises ArgumentError (fail-fast) on invalid or partial configuration" do
      invalid_configs = [
        %{operator_id: @valid_id, display_name: nil, handle_domain: nil},
        %{operator_id: "bad-uuid", display_name: @valid_name, handle_domain: @valid_domain},
        %{operator_id: @valid_id, display_name: "   ", handle_domain: @valid_domain},
        %{operator_id: @valid_id, display_name: @valid_name, handle_domain: "A.example"},
        %{operator_id: @valid_id, display_name: @valid_name, handle_domain: "https://a.example"},
        %{operator_id: @valid_id, display_name: @valid_name, handle_domain: "a.example:4002"},
        %{operator_id: @valid_id, display_name: @valid_name, handle_domain: "a.example/"},
        %{operator_id: @valid_id, display_name: @valid_name, handle_domain: "127.0.0.1"},
        %{operator_id: @valid_id, display_name: @valid_name, handle_domain: "auth.example"},
        :invalid_term
      ]

      for config <- invalid_configs do
        Application.put_env(:auth, :operator, config)

        assert_raise ArgumentError, fn ->
          Operator.validate_config!()
        end
      end
    end
  end

  describe "config/runtime.exs operator loading" do
    test "leaves :operator unset when all OPERATOR_* env vars are unset" do
      Enum.each(@env_keys, &System.delete_env/1)

      runtime = Config.Reader.read!("config/runtime.exs", env: :dev)
      refute Keyword.has_key?(Keyword.get(runtime, :auth, []), :operator)
    end

    test "loads all three OPERATOR_* env vars in non-test env" do
      System.put_env("OPERATOR_ID", @valid_id)
      System.put_env("OPERATOR_DISPLAY_NAME", @valid_name)
      System.put_env("OPERATOR_HANDLE_DOMAIN", @valid_domain)

      runtime = Config.Reader.read!("config/runtime.exs", env: :dev)
      raw = runtime |> Keyword.fetch!(:auth) |> Keyword.fetch!(:operator)

      assert {:ok,
              %{
                operator_id: @valid_id,
                display_name: @valid_name,
                handle_domain: @valid_domain
              }} == Operator.parse(raw)
    end

    test "surfaces partial OPERATOR_* env vars so startup fails fast" do
      System.put_env("OPERATOR_ID", @valid_id)
      System.delete_env("OPERATOR_DISPLAY_NAME")
      System.delete_env("OPERATOR_HANDLE_DOMAIN")

      runtime = Config.Reader.read!("config/runtime.exs", env: :dev)
      raw = runtime |> Keyword.fetch!(:auth) |> Keyword.fetch!(:operator)

      assert {:error, :incomplete_operator_config} == Operator.parse(raw)
    end
  end
end
