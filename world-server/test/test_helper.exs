# x0039 / x0075 / x008d: prefer protocol / CARGO_TARGET_DIR over PATH (stale
# cargo install may lack `--serve`). Docker/CI still wins via env / runtime.
protocol_dir = Path.expand("../../protocol", Path.dirname(__ENV__.file))
cargo_target = System.get_env("CARGO_TARGET_DIR")

exe_suffix =
  case :os.type() do
    {:win32, _} -> ".exe"
    _ -> ""
  end

# Resolve (building if absent) a protocol binary: env override → CARGO_TARGET_DIR → in-tree
# target → PATH. `cargo build --bin` runs only when nothing is found.
find_or_build = fn bin_name, env_name ->
  exe = bin_name <> exe_suffix

  candidates =
    [
      System.get_env(env_name),
      cargo_target && Path.join([cargo_target, "debug", exe]),
      cargo_target && Path.join([cargo_target, "release", exe]),
      Path.join([protocol_dir, "target", "debug", exe]),
      Path.join([protocol_dir, "target", "release", exe]),
      System.find_executable(bin_name)
    ]
    |> Enum.reject(&is_nil/1)

  case Enum.find(candidates, &File.exists?/1) do
    nil ->
      {_, 0} =
        System.cmd("cargo", ["build", "--bin", bin_name],
          cd: protocol_dir,
          stderr_to_stdout: true
        )

      Enum.find(candidates, &File.exists?/1) ||
        raise "#{bin_name} not found after cargo build (checked #{inspect(candidates)})"

    path ->
      path
  end
end

Application.put_env(
  :world,
  :manifest_seal_hash_bin,
  find_or_build.("manifest-seal-hash", "MANIFEST_SEAL_HASH_BIN")
)

# x0153: bounded VoiceReportClip intake Port.
Application.put_env(
  :world,
  :voice_report_intake_bin,
  find_or_build.("voice-report-intake", "VOICE_REPORT_INTAKE_BIN")
)

# x0153: BLAKE3 one-shot CLI, used only by `World.TestVoiceClip` to build checkpoint digests.
Application.put_env(
  :world,
  :blake3_hash_bin,
  find_or_build.("blake3-hash", "BLAKE3_HASH_BIN")
)

ExUnit.start()
Ecto.Adapters.SQL.Sandbox.mode(World.Repo, :manual)
