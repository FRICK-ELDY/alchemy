defmodule AiServer.CliTest do
  use ExUnit.Case, async: true

  alias AiServer.CLI

  test "parses valid CLI options" do
    assert {:ok, []} = CLI.parse_args([])

    assert {:ok, opts} =
             CLI.parse_args([
               "--timeout-ms",
               "1000",
               "--max-frame-bytes",
               "4096",
               "--slow-delay-ms",
               "0"
             ])

    assert Keyword.get(opts, :timeout_ms) == 1000
    assert Keyword.get(opts, :max_frame_bytes) == 4096
    assert Keyword.get(opts, :backend_opts) == [slow_delay_ms: 0]
  end

  test "rejects invalid, missing, out-of-range, and unknown CLI options" do
    invalid_cases = [
      ["--timeout-ms", "0"],
      ["--timeout-ms", "-1"],
      ["--timeout-ms", "abc"],
      ["--timeout-ms"],
      ["--max-frame-bytes", "0"],
      ["--max-frame-bytes", "-10"],
      ["--max-frame-bytes", "16kb"],
      ["--max-frame-bytes"],
      ["--slow-delay-ms", "-1"],
      ["--slow-delay-ms", "fast"],
      ["--slow-delay-ms"],
      ["--unknown-flag", "1"]
    ]

    for args <- invalid_cases do
      assert {:error, :invalid_args} = CLI.parse_args(args)
    end
  end

  test "parses rust_port backend options and rejects incomplete rust_port configs" do
    sha = String.duplicate("a", 64)

    assert {:ok, opts} =
             CLI.parse_args([
               "--backend",
               "rust_port",
               "--inference-bin",
               "/opt/alchemy/ai-inference",
               "--model-path",
               "/opt/alchemy/model.gguf",
               "--expected-sha256",
               sha,
               "--max-input-tokens",
               "256",
               "--max-output-tokens",
               "8"
             ])

    assert Keyword.get(opts, :backend) == AiServer.Backend.RustPort
    backend_opts = Keyword.get(opts, :backend_opts)
    assert Keyword.get(backend_opts, :inference_bin) == "/opt/alchemy/ai-inference"
    assert Keyword.get(backend_opts, :model_path) == "/opt/alchemy/model.gguf"
    assert Keyword.get(backend_opts, :expected_sha256) == sha
    assert Keyword.get(backend_opts, :max_input_tokens) == 256
    assert Keyword.get(backend_opts, :max_output_tokens) == 8

    # 必須項目欠落や不正 SHA-256 は起動拒否（Mock へフォールバックしない）
    assert {:error, :invalid_args} = CLI.parse_args(["--backend", "rust_port"])

    assert {:error, :invalid_args} =
             CLI.parse_args([
               "--backend",
               "rust_port",
               "--inference-bin",
               "/opt/alchemy/ai-inference",
               "--model-path",
               "/opt/alchemy/model.gguf",
               "--expected-sha256",
               "not-a-sha256"
             ])
  end
end
