defmodule Mix.Tasks.Relay.Pages.Takedown do
  @shortdoc "Takes a page down by id"
  @moduledoc """
  Takes a page down (PROTOCOL.md 22.6): deletes its content and keeps its
  row until its last signed expiry, so every path of it answers 410.

      mix relay.pages.takedown PAGE_ID

  `PAGE_ID` is the 22-character part of the page's URL after `/p/` or `/l/`.
  In a release, use `bin/pages takedown PAGE_ID`.
  """
  use Mix.Task

  @requirements ["app.start"]

  @impl true
  def run(argv) do
    case ClaudetteRelay.PagesCli.run(["takedown" | argv]) do
      {:ok, text} -> Mix.shell().info(text)
      {:error, message} -> Mix.raise(message)
    end
  end
end
