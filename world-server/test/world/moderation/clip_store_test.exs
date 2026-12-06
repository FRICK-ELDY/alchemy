defmodule World.Moderation.ClipStoreTest do
  @moduledoc "x0153: quarantine store facade, Local backend and R2 (SigV4) backend."
  use ExUnit.Case, async: false

  alias World.Moderation.ClipStore
  alias World.Moderation.ClipStore.{Local, R2}

  @id "0a1b2c3d-0000-4000-8000-000000000001"

  @keys [:voice_report_clip_store, :voice_report_r2, :voice_report_clip_dir]

  setup do
    previous = Enum.map(@keys, &{&1, Application.fetch_env(:world, &1)})

    on_exit(fn ->
      for {key, prev} <- previous do
        case prev do
          {:ok, value} -> Application.put_env(:world, key, value)
          :error -> Application.delete_env(:world, key)
        end
      end
    end)

    :ok
  end

  describe "facade" do
    test "keys are closed-form" do
      assert ClipStore.key_for(@id) == "voice_reports/#{@id}.bin"
      assert ClipStore.valid_key?(ClipStore.key_for(@id))

      for bad <- [
            "../voice_reports/#{@id}.bin",
            "voice_reports/../x.bin",
            "voice_reports/#{@id}.bin/..",
            "voice_reports/NOT-A-UUID.bin",
            "other/#{@id}.bin",
            nil,
            :atom
          ] do
        refute ClipStore.valid_key?(bad)
      end

      assert {:error, :invalid_key} = ClipStore.put("../escape", "x")
      assert {:error, :invalid_key} = ClipStore.get("../escape")
      assert {:error, :invalid_key} = ClipStore.delete("../escape")
    end
  end

  describe "Local" do
    setup do
      dir = Path.join(System.tmp_dir!(), "clip-local-#{System.unique_integer([:positive])}")
      Application.put_env(:world, :voice_report_clip_dir, dir)
      Application.put_env(:world, :voice_report_clip_store, Local)
      on_exit(fn -> File.rm_rf(dir) end)
      %{dir: dir}
    end

    test "put / get / delete round-trip; delete is idempotent; no .part left", %{dir: dir} do
      key = ClipStore.key_for(@id)
      assert {:error, :not_found} = ClipStore.get(key)
      assert :ok = ClipStore.put(key, "clip-bytes")
      assert {:ok, "clip-bytes"} = ClipStore.get(key)
      assert File.ls!(dir) == ["#{@id}.bin"]
      assert :ok = ClipStore.delete(key)
      assert :ok = ClipStore.delete(key)
      assert {:error, :not_found} = ClipStore.get(key)
      assert File.ls!(dir) == []
    end

    test "files are owner-only and concurrent puts of one key never clobber each other",
         %{dir: dir} do
      key = ClipStore.key_for(@id)
      payloads = for n <- 1..8, do: :binary.copy(<<n>>, 4_096)

      payloads
      |> Task.async_stream(&ClipStore.put(key, &1), max_concurrency: 8)
      |> Enum.each(fn {:ok, result} -> assert result == :ok end)

      # Exactly one complete payload won; no part files remain.
      assert {:ok, stored} = ClipStore.get(key)
      assert stored in payloads
      assert File.ls!(dir) == ["#{@id}.bin"]

      case :os.type() do
        {:win32, _} ->
          :ok

        _ ->
          assert Bitwise.band(File.stat!(Path.join(dir, "#{@id}.bin")).mode, 0o077) == 0
          assert Bitwise.band(File.stat!(dir).mode, 0o077) == 0
      end
    end

    test "delete also removes leftover part files", %{dir: dir} do
      key = ClipStore.key_for(@id)
      File.mkdir_p!(dir)
      File.write!(Path.join(dir, "#{@id}.bin.part-123"), "stale")
      assert :ok = ClipStore.delete(key)
      assert File.ls!(dir) == []
    end

    test "a failed write reports an error and leaves nothing", %{dir: dir} do
      # `dir` is a regular file → mkdir_p / write cannot succeed.
      File.mkdir_p!(Path.dirname(dir))
      File.write!(dir, "not a directory")
      assert {:error, {:backend, _}} = ClipStore.put(ClipStore.key_for(@id), "x")
    end
  end

  describe "R2" do
    setup do
      test_pid = self()
      {:ok, reply} = Agent.start_link(fn -> %{status: 200, body: ""} end)

      plug = fn conn ->
        {:ok, body, conn} = Plug.Conn.read_body(conn)
        send(test_pid, {:r2_request, conn.method, conn.request_path, conn.req_headers, body})
        %{status: status, body: resp} = Agent.get(reply, & &1)
        Plug.Conn.send_resp(conn, status, resp)
      end

      Application.put_env(:world, :voice_report_clip_store, R2)

      Application.put_env(:world, :voice_report_r2,
        endpoint: "https://r2.example.test",
        bucket: "quarantine",
        access_key_id: "AKIDEXAMPLE",
        secret_access_key: "SECRETEXAMPLE",
        req_options: [plug: plug]
      )

      %{reply: reply}
    end

    test "put signs the request (SigV4, payload hash) and sends the exact bytes" do
      key = ClipStore.key_for(@id)
      assert :ok = ClipStore.put(key, "payload")
      assert_receive {:r2_request, "PUT", path, headers, "payload"}
      assert path == "/quarantine/#{key}"
      h = Map.new(headers)

      assert h["x-amz-content-sha256"] ==
               Base.encode16(:crypto.hash(:sha256, "payload"), case: :lower)

      assert h["authorization"] =~ "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/"
      assert h["authorization"] =~ "/auto/s3/aws4_request"
      refute inspect(headers) =~ "SECRETEXAMPLE"
    end

    test "get / delete status mapping", %{reply: reply} do
      key = ClipStore.key_for(@id)
      set = fn status -> Agent.update(reply, &%{&1 | status: status}) end

      Agent.update(reply, &%{&1 | body: "stored"})
      assert {:ok, "stored"} = ClipStore.get(key)

      set.(404)
      assert {:error, :not_found} = ClipStore.get(key)
      # Delete of an absent object is success (idempotent).
      assert :ok = ClipStore.delete(key)

      set.(403)
      assert {:error, {:backend, {:status, 403}}} = ClipStore.get(key)
      assert {:error, {:backend, {:status, 403}}} = ClipStore.delete(key)
      assert {:error, {:backend, {:status, 403}}} = ClipStore.put(key, "x")

      set.(500)
      assert {:error, {:backend, {:status, 500}}} = ClipStore.put(key, "x")
    end

    test "malformed endpoints / bucket names fail closed (no request is sent)" do
      key = ClipStore.key_for(@id)
      base = Application.get_env(:world, :voice_report_r2)

      for override <- [
            [endpoint: "https://"],
            [endpoint: "https://r2.example.test/extra/path"],
            [endpoint: "https://r2.example.test?x=1"],
            [endpoint: "https://user:pw@r2.example.test"],
            [bucket: "bad/bucket"],
            [bucket: "Upper"],
            [bucket: "ab"]
          ] do
        Application.put_env(:world, :voice_report_r2, Keyword.merge(base, override))
        assert {:error, :not_configured} = ClipStore.put(key, "x"), inspect(override)
      end

      refute_received {:r2_request, _, _, _, _}
    end

    test "refuses http:// unless explicitly allowed; incomplete config fails closed" do
      key = ClipStore.key_for(@id)
      base = Application.get_env(:world, :voice_report_r2)

      Application.put_env(:world, :voice_report_r2, Keyword.put(base, :endpoint, "http://x.test"))
      assert {:error, :not_configured} = ClipStore.put(key, "x")
      refute_received {:r2_request, _, _, _, _}

      Application.put_env(:world, :voice_report_r2, Keyword.delete(base, :secret_access_key))
      assert {:error, :not_configured} = ClipStore.put(key, "x")

      Application.delete_env(:world, :voice_report_r2)
      assert {:error, :not_configured} = ClipStore.get(key)
    end
  end
end
