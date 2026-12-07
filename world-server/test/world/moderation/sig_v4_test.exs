defmodule World.Moderation.SigV4Test do
  @moduledoc """
  x0153: SigV4 signer against the published AWS S3 examples
  (https://docs.aws.amazon.com/AmazonS3/latest/API/sig-v4-header-based-auth.html).
  """
  use ExUnit.Case, async: true

  alias World.Moderation.SigV4

  @creds %{
    access_key_id: "AKIAIOSFODNN7EXAMPLE",
    secret_access_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
    region: "us-east-1"
  }
  @now ~U[2013-05-24 00:00:00Z]

  defp auth(headers), do: headers |> List.keyfind("authorization", 0) |> elem(1)

  test "GET Object with a Range header (AWS example)" do
    headers =
      SigV4.sign(
        "GET",
        URI.parse("https://examplebucket.s3.amazonaws.com/test.txt"),
        [{"Range", "bytes=0-9"}],
        "",
        @creds,
        @now
      )

    assert auth(headers) ==
             "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, " <>
               "SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, " <>
               "Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"

    assert {"x-amz-date", "20130524T000000Z"} in headers

    assert {"x-amz-content-sha256",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"} in headers
  end

  test "PUT Object with an encoded path and extra signed headers (AWS example)" do
    headers =
      SigV4.sign(
        "PUT",
        URI.parse("https://examplebucket.s3.amazonaws.com/test$file.text"),
        [
          {"date", "Fri, 24 May 2013 00:00:00 GMT"},
          {"x-amz-storage-class", "REDUCED_REDUNDANCY"}
        ],
        "Welcome to Amazon S3.",
        @creds,
        @now
      )

    assert auth(headers) =~
             "SignedHeaders=date;host;x-amz-content-sha256;x-amz-date;x-amz-storage-class"

    assert auth(headers) =~
             "Signature=98ad721746da40c64f1a55b78f14c238d841ea1380cd77a1b5971af0ece108bd"
  end

  test "the secret never appears in the returned headers" do
    headers =
      SigV4.sign("DELETE", URI.parse("https://h.example/b/k"), [], "", @creds, @now)

    refute inspect(headers) =~ @creds.secret_access_key
  end

  test "a non-default port is part of the signed host" do
    a = SigV4.sign("GET", URI.parse("https://h.example/b/k"), [], "", @creds, @now)
    b = SigV4.sign("GET", URI.parse("https://h.example:8443/b/k"), [], "", @creds, @now)
    refute auth(a) == auth(b)
  end
end
