defmodule Assets.SpawnTicket.KeysTest do
  use ExUnit.Case, async: true

  alias Assets.SpawnTicket.Keys

  describe "resolve_key_path!/1" do
    test "leaves absolute paths unchanged" do
      absolute =
        if match?({:win32, _}, :os.type()) do
          "C:/secrets/spawn_ticket_private.pem"
        else
          "/secrets/spawn_ticket_private.pem"
        end

      assert Keys.resolve_key_path!(absolute) == absolute
    end

    test "roots relative paths at Mix project root, not _build" do
      relative = "priv/spawn_ticket_private.pem"
      project_root = Path.dirname(Mix.Project.project_file())
      expected = Path.expand(relative, project_root)

      resolved = Keys.resolve_key_path!(relative)

      assert resolved == expected
      assert Path.type(resolved) == :absolute
      refute resolved =~ ~r{[\\/]_build[\\/]}
    end
  end
end
