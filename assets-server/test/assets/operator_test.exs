defmodule Assets.OperatorTest do
  use ExUnit.Case, async: false

  @moduledoc false

  alias Assets.Operator

  @valid_id "11111111-1111-4111-8111-111111111111"
  @valid_name "FRICK Lab A"
  @valid_domain "a.example"

  @env_keys ~w(OPERATOR_ID OPERATOR_DISPLAY_NAME OPERATOR_HANDLE_DOMAIN)

  setup do
    previous_operator = Application.get_env(:assets, :operator)
    previous_env = Map.new(@env_keys, &{&1, System.get_env(&1)})

    on_exit(fn ->
      Application.put_env(:assets, :operator, previous_operator)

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

    test "rejects partial, invalid, or reserved leading label configs" do
      assert {:error, :incomplete_operator_config} ==
               Operator.parse(%{operator_id: @valid_id, display_name: nil, handle_domain: nil})

      assert {:error, :invalid_operator_id} ==
               Operator.parse(%{
                 operator_id: "not-a-uuid",
                 display_name: @valid_name,
                 handle_domain: @valid_domain
               })

      assert {:error, :invalid_display_name} ==
               Operator.parse(%{
                 operator_id: @valid_id,
                 display_name: "   ",
                 handle_domain: @valid_domain
               })

      for label <- ~w(auth world assets relay www) do
        assert {:error, {:reserved_leading_label, ^label}} =
                 Operator.parse(%{
                   operator_id: @valid_id,
                   display_name: @valid_name,
                   handle_domain: "#{label}.example"
                 })
      end

      for bad <- ["https://a.example", "a.example:4004", "a.example/", "A.example", "127.0.0.1"] do
        assert {:error, :invalid_handle_domain} ==
                 Operator.parse(%{
                   operator_id: @valid_id,
                   display_name: @valid_name,
                   handle_domain: bad
                 })
      end
    end
  end

  describe "validate_config!/0" do
    test "allows nil and raises ArgumentError on invalid config" do
      Application.put_env(:assets, :operator, nil)
      assert :ok == Operator.validate_config!()
      refute Operator.configured?()

      Application.put_env(:assets, :operator, %{
        operator_id: @valid_id,
        display_name: nil,
        handle_domain: @valid_domain
      })

      assert_raise ArgumentError, fn ->
        Operator.validate_config!()
      end
    end
  end

  describe "config/runtime.exs operator loading" do
    test "loads all three OPERATOR_* env vars in non-test env" do
      System.put_env("OPERATOR_ID", @valid_id)
      System.put_env("OPERATOR_DISPLAY_NAME", @valid_name)
      System.put_env("OPERATOR_HANDLE_DOMAIN", @valid_domain)

      runtime = Config.Reader.read!("config/runtime.exs", env: :dev)
      raw = runtime |> Keyword.fetch!(:assets) |> Keyword.fetch!(:operator)

      assert {:ok,
              %{
                operator_id: @valid_id,
                display_name: @valid_name,
                handle_domain: @valid_domain
              }} == Operator.parse(raw)
    end
  end
end
