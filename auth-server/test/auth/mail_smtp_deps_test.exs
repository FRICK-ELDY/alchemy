defmodule Auth.MailSmtpDepsTest do
  use ExUnit.Case, async: true

  @moduledoc false

  # Guarantees: prod release can load SMTP adapter deps (issue #352).
  # Non-guarantees: live SMTP reachability or provider credentials.

  test "Swoosh.Adapters.SMTP optional deps (:gen_smtp / :mimemail) are available" do
    assert :ok = Swoosh.Adapters.SMTP.validate_dependency()
  end
end
