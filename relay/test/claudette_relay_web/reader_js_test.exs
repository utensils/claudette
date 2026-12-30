defmodule ClaudetteRelayWeb.ReaderJsTest do
  @moduledoc """
  Runs the private-link reader (`priv/content/reader.js`) under Node, or
  Bun, against the section 19 private-link vector (`test/js/reader_test.js`):
  strict fragment parsing, the AAD, decryption, and refusal of changed
  blobs. Tagged `:js`; `test_helper.exs` excludes it only when neither
  runtime is installed and `CI` is unset, so CI always runs it.
  """
  use ExUnit.Case, async: true

  @moduletag :js

  test "reader.js decrypts the private-link vector and refuses malformed links" do
    runtime = System.find_executable("node") || System.find_executable("bun")
    assert runtime, "the reader test needs node or bun on PATH"

    {output, status} =
      System.cmd(runtime, ["test/js/reader_test.js", "priv/content/reader.js"],
        stderr_to_stdout: true
      )

    assert status == 0, output
    assert output =~ ~r/^ok \d+/m
  end

  test "the served reader is the tested file" do
    assert ClaudetteRelayWeb.Content.Router.reader_js() == File.read!("priv/content/reader.js")
  end
end
