defmodule Assets.Vcs.Cert.SigningKeyTest do
  @moduledoc """
  s-1203: Origin Cert signing key loading from runtime configuration.
  """
  use Assets.DataCase, async: false, cas: true

  import ExUnit.CaptureLog

  alias Assets.Drive
  alias Assets.Prefab.Payload
  alias Assets.Vcs
  alias Assets.Vcs.Cert
  alias Assets.Vcs.Cert.SigningKey

  @sub "abababab-abab-abab-abab-abababababab"

  @app_keys ~w(cert_signing_private_key_path cert_signing_generate_key_on_startup
               cert_signing_kid cert_signing_priv_key cert_signing_pub_key)a

  @env_keys ~w(ORIGIN_CERT_PRIVATE_KEY_PATH ORIGIN_CERT_GENERATE_KEY ORIGIN_CERT_KID
               SECRET_KEY_BASE DATABASE_PATH SPAWN_TICKET_PRIVATE_KEY_PATH
               SPAWN_TICKET_GENERATE_KEY ASSETS_CAS_BACKEND ASSETS_FEDERATED_WORLDS_JSON)

  setup %{tmp_dir: tmp_dir} do
    saved_app = Enum.map(@app_keys, &{&1, Application.fetch_env(:assets, &1)})
    saved_env = Enum.map(@env_keys, &{&1, System.get_env(&1)})

    on_exit(fn ->
      Enum.each(saved_app, fn
        {k, {:ok, v}} -> Application.put_env(:assets, k, v)
        {k, :error} -> Application.delete_env(:assets, k)
      end)

      Enum.each(saved_env, fn
        {k, nil} -> System.delete_env(k)
        {k, v} -> System.put_env(k, v)
      end)
    end)

    Enum.each(@env_keys, &System.delete_env/1)
    Application.delete_env(:assets, :cert_signing_priv_key)
    Application.delete_env(:assets, :cert_signing_pub_key)
    Application.put_env(:assets, :cert_signing_kid, "default")
    Application.put_env(:assets, :cert_signing_generate_key_on_startup, false)

    key_path = Path.join(Path.expand(tmp_dir), "origin_cert_private.pem")
    Application.put_env(:assets, :cert_signing_private_key_path, key_path)

    %{key_path: key_path}
  end

  describe "config/runtime.exs" do
    test "reads the key path, kid, and generation flag in :prod", %{key_path: key_path} do
      put_prod_env(key_path)
      System.put_env("ORIGIN_CERT_PRIVATE_KEY_PATH", key_path)
      System.put_env("ORIGIN_CERT_KID", "prod-2026")

      cfg = runtime_assets(:prod)
      assert cfg[:cert_signing_private_key_path] == key_path
      assert cfg[:cert_signing_kid] == "prod-2026"
      assert cfg[:cert_signing_generate_key_on_startup] == false

      System.put_env("ORIGIN_CERT_GENERATE_KEY", "true")
      assert runtime_assets(:prod)[:cert_signing_generate_key_on_startup] == true
    end

    test "requires an absolute key path in :prod", %{key_path: key_path} do
      put_prod_env(key_path)

      assert_raise RuntimeError, ~r/ORIGIN_CERT_PRIVATE_KEY_PATH is missing/, fn ->
        runtime_assets(:prod)
      end

      System.put_env("ORIGIN_CERT_PRIVATE_KEY_PATH", "priv/origin_cert_private.pem")

      assert_raise RuntimeError, ~r/ORIGIN_CERT_PRIVATE_KEY_PATH must be an absolute path/, fn ->
        runtime_assets(:prod)
      end
    end

    test "reads the key settings in :dev", %{key_path: key_path} do
      System.put_env("ORIGIN_CERT_PRIVATE_KEY_PATH", key_path)
      System.put_env("ORIGIN_CERT_GENERATE_KEY", "false")
      System.put_env("ORIGIN_CERT_KID", "dev-1")

      cfg = runtime_assets(:dev)
      assert cfg[:cert_signing_private_key_path] == key_path
      assert cfg[:cert_signing_generate_key_on_startup] == false
      assert cfg[:cert_signing_kid] == "dev-1"
    end

    test "ignores the key settings in :test", %{key_path: key_path} do
      System.put_env("ORIGIN_CERT_PRIVATE_KEY_PATH", key_path)
      System.put_env("ORIGIN_CERT_GENERATE_KEY", "false")
      System.put_env("ORIGIN_CERT_KID", "leak")

      cfg = runtime_assets(:test)
      refute Keyword.has_key?(cfg, :cert_signing_private_key_path)
      refute Keyword.has_key?(cfg, :cert_signing_generate_key_on_startup)
      refute Keyword.has_key?(cfg, :cert_signing_kid)
    end

    test "config/prod.exs drops the dev key path and auto-generation" do
      cfg = "config/prod.exs" |> Config.Reader.read!(env: :prod) |> Keyword.fetch!(:assets)
      assert Keyword.fetch!(cfg, :cert_signing_private_key_path) == nil
      assert Keyword.fetch!(cfg, :cert_signing_generate_key_on_startup) == false
    end
  end

  describe "load!/0" do
    test "issues and verifies a Cert with a key configured through runtime.exs", %{
      key_path: key_path
    } do
      %{priv: priv, pub: pub} = write_ed25519_key!(key_path)
      put_prod_env(key_path)
      System.put_env("ORIGIN_CERT_PRIVATE_KEY_PATH", key_path)
      System.put_env("ORIGIN_CERT_KID", "prod-2026")
      Application.put_env(:assets, :cert_signing_private_key_path, nil)

      cfg = runtime_assets(:prod)

      for key <- ~w(cert_signing_private_key_path cert_signing_generate_key_on_startup
                    cert_signing_kid)a do
        Application.put_env(:assets, key, Keyword.fetch!(cfg, key))
      end

      assert :ok = Cert.load_signing_key!()
      assert Application.fetch_env!(:assets, :cert_signing_priv_key) == Base.encode64(priv)
      assert Application.fetch_env!(:assets, :cert_signing_pub_key) == Base.encode64(pub)

      {:ok, mesh, _} = Assets.Blobs.upload(@sub, "origin-cert-key", "application/octet-stream")
      {:ok, payload} = Payload.new(1, [%{local_id: "c0", blake3: mesh.blake3, trs: nil}])
      {:ok, node} = Drive.save_prefab(@sub, "origin-cert-key", payload)
      assert {:ok, %{commit: commit}} = Vcs.promote_prefab(@sub, node.node_id)

      cert = Cert.get_authorship(commit.commit_hash)
      assert cert.kid == "prod-2026"
      assert :ok = Cert.verify(cert.cert_id)

      assert :ok =
               Cert.verify_offline_authorship(
                 commit.commit_hash,
                 @sub,
                 cert.issued_at_ms,
                 cert.kid,
                 cert.signature,
                 Base.encode64(pub)
               )
    end

    test "generates a key only when enabled and reuses it afterwards", %{key_path: key_path} do
      Application.put_env(:assets, :cert_signing_generate_key_on_startup, true)
      assert :ok = SigningKey.load!()
      assert File.exists?(key_path)
      generated = Application.fetch_env!(:assets, :cert_signing_pub_key)

      Application.put_env(:assets, :cert_signing_generate_key_on_startup, false)
      Application.delete_env(:assets, :cert_signing_pub_key)
      assert :ok = SigningKey.load!()
      assert Application.fetch_env!(:assets, :cert_signing_pub_key) == generated
    end

    test "logs the source and kid without key material", %{key_path: key_path} do
      %{priv: priv, pem: pem} = write_ed25519_key!(key_path)
      previous = Logger.level()
      Logger.configure(level: :info)
      on_exit(fn -> Logger.configure(level: previous) end)

      log = capture_log([level: :info], fn -> assert :ok = SigningKey.load!() end)

      assert log =~ "origin_cert_key source=existing"
      assert log =~ "kid=default"
      refute log =~ Base.encode64(priv)
      refute log =~ pem_body(pem)
    end

    test "roots relative paths at the Mix project root" do
      relative = "priv/origin_cert_private.pem"
      expected = Path.expand(relative, Path.dirname(Mix.Project.project_file()))
      assert SigningKey.resolve_key_path!(relative) == expected
    end
  end

  describe "fail-closed startup" do
    test "stops startup when the key path is unset" do
      Application.put_env(:assets, :cert_signing_private_key_path, nil)
      assert_startup_fails(~r/path is not configured/)
    end

    test "stops startup when the key file is missing and generation is off", %{
      key_path: key_path
    } do
      assert_startup_fails(~r/not found/)
      refute File.exists?(key_path)
    end

    test "stops startup on invalid key content without leaking or replacing it", %{
      key_path: key_path
    } do
      Application.put_env(:assets, :cert_signing_generate_key_on_startup, true)
      %{pem: valid} = ed25519_key()

      invalid = [
        "",
        "not-a-pem-secret-marker",
        "-----BEGIN PRIVATE KEY-----\n!!!!\n-----END PRIVATE KEY-----\n",
        jwk_pem(JOSE.JWK.generate_key({:rsa, 1024})),
        jwk_pem(JOSE.JWK.generate_key({:okp, :X25519})),
        jwk_pem(JOSE.JWK.to_public(JOSE.JWK.from_pem(valid))),
        valid <> valid,
        String.duplicate("a", 5_000)
      ]

      for content <- invalid do
        File.write!(key_path, content)
        error = assert_startup_fails(~r/must be a single unencrypted PKCS#8 Ed25519/)
        refute error.message =~ "secret-marker"
        refute error.message =~ pem_body(valid)
        assert File.read!(key_path) == content
      end

      assert Application.get_env(:assets, :cert_signing_priv_key) == nil
      assert Application.get_env(:assets, :cert_signing_pub_key) == nil
    end

    test "stops startup when the key path is a directory", %{key_path: key_path} do
      File.mkdir_p!(key_path)
      assert_startup_fails(~r/must be a single unencrypted PKCS#8 Ed25519/)
    end

    test "stops startup on an invalid kid", %{key_path: key_path} do
      write_ed25519_key!(key_path)

      for kid <- ["", "a|b", "has space", "line\nbreak", String.duplicate("k", 65), nil] do
        Application.put_env(:assets, :cert_signing_kid, kid)
        assert_startup_fails(~r/Origin Cert kid/)
      end
    end
  end

  defp assert_startup_fails(pattern) do
    assert_raise ArgumentError, pattern, fn -> Assets.Application.start(:normal, []) end
  end

  defp put_prod_env(key_path) do
    System.put_env("SECRET_KEY_BASE", String.duplicate("s", 64))
    System.put_env("DATABASE_PATH", Path.join(Path.dirname(key_path), "prod.sqlite3"))
    System.put_env("SPAWN_TICKET_PRIVATE_KEY_PATH", key_path <> ".spawn")
  end

  defp runtime_assets(env) do
    "config/runtime.exs" |> Config.Reader.read!(env: env) |> Keyword.get(:assets, [])
  end

  defp write_ed25519_key!(path) do
    key = ed25519_key()
    File.write!(path, key.pem)
    key
  end

  defp ed25519_key do
    jwk = JOSE.JWK.generate_key({:okp, :Ed25519})
    {_type, %{"d" => d, "x" => x}} = JOSE.JWK.to_map(jwk)

    %{
      pem: jwk_pem(jwk),
      priv: Base.url_decode64!(d, padding: false),
      pub: Base.url_decode64!(x, padding: false)
    }
  end

  defp jwk_pem(jwk) do
    {_type, pem} = JOSE.JWK.to_pem(jwk)
    pem
  end

  defp pem_body(pem), do: pem |> String.split("\n") |> Enum.at(1)
end
