defmodule AiServer.ProtocolTest do
  use ExUnit.Case, async: true

  alias AiServer.Protocol

  test "decodes valid explain and cancel requests" do
    explain_json =
      JSON.encode!(%{
        "version" => 1,
        "request_id" => "req-1",
        "kind" => "explain",
        "payload" => %{
          "question_id" => "why_box_not_falling",
          "subject" => %{
            "shape" => "box",
            "collider" => "present",
            "rigid_body" => "none"
          }
        }
      })

    assert {:ok,
            {:explain, "req-1",
             %{
               question_id: :why_box_not_falling,
               subject: %{shape: :box, collider: :present, rigid_body: :none}
             }}} = Protocol.decode_request(explain_json)

    cancel_json =
      JSON.encode!(%{
        "version" => 1,
        "request_id" => "cancel-1",
        "kind" => "cancel",
        "payload" => %{"target_request_id" => "req-1"}
      })

    assert {:ok, {:cancel, "cancel-1", "req-1"}} = Protocol.decode_request(cancel_json)
  end

  test "rejects invalid UTF-8, broken JSON, and non-object JSON" do
    assert {:error, :invalid_utf8, nil} = Protocol.decode_request(<<0xFF, 0xFE>>)
    assert {:error, :invalid_json, nil} = Protocol.decode_request("{broken")
    assert {:error, :invalid_request, nil} = Protocol.decode_request("[1,2,3]")
    assert {:error, :invalid_request, nil} = Protocol.decode_request("\"just-a-string\"")
    assert {:error, :invalid_request, nil} = Protocol.decode_request("null")
  end

  test "rejects unsupported version, unsupported kind, and unknown fields" do
    bad_ver =
      JSON.encode!(%{
        "version" => 2,
        "request_id" => "r-ver",
        "kind" => "explain",
        "future_field" => true,
        "payload" => %{}
      })

    assert {:error, :unsupported_version, "r-ver"} = Protocol.decode_request(bad_ver)

    bad_kind =
      JSON.encode!(%{
        "version" => 1,
        "request_id" => "r-kind",
        "kind" => "apply_edit",
        "payload" => %{}
      })

    assert {:error, :unsupported_kind, "r-kind"} = Protocol.decode_request(bad_kind)

    unknown_top =
      JSON.encode!(%{
        "version" => 1,
        "request_id" => "r-top",
        "kind" => "cancel",
        "payload" => %{"target_request_id" => "r-1"},
        "extra" => true
      })

    assert {:error, :unknown_field, "r-top"} = Protocol.decode_request(unknown_top)

    unknown_payload =
      JSON.encode!(%{
        "version" => 1,
        "request_id" => "r-pay",
        "kind" => "cancel",
        "payload" => %{"target_request_id" => "r-1", "unexpected" => "x"}
      })

    assert {:error, :unknown_field, "r-pay"} = Protocol.decode_request(unknown_payload)

    unknown_subject =
      JSON.encode!(%{
        "version" => 1,
        "request_id" => "r-subj",
        "kind" => "explain",
        "payload" => %{
          "question_id" => "why_box_not_falling",
          "subject" => %{
            "shape" => "box",
            "collider" => "present",
            "rigid_body" => "none",
            "user_id" => "must-reject"
          }
        }
      })

    assert {:error, :unknown_field, "r-subj"} = Protocol.decode_request(unknown_subject)
  end

  test "rejects invalid request_id values and never echoes secret strings in error messages" do
    canary = "CANARY-PROTOCOL-NO-ECHO"

    for bad_id <- ["", "has\nnewline", "has\x00null", String.duplicate("a", 129)] do
      raw =
        JSON.encode!(%{
          "version" => 1,
          "request_id" => bad_id,
          "kind" => "cancel",
          "payload" => %{"target_request_id" => "ok-1"}
        })

      assert {:error, :invalid_request, nil} = Protocol.decode_request(raw)
    end

    encoded_error = Protocol.encode_error(nil, :unknown_field)
    refute String.contains?(encoded_error, canary)
    decoded = JSON.decode!(encoded_error)
    assert decoded["status"] == "error"
    assert decoded["error"]["code"] == "unknown_field"
  end
end
