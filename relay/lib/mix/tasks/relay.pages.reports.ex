defmodule Mix.Tasks.Relay.Pages.Reports do
  @shortdoc "Lists reported pages and their reports"
  @moduledoc """
  Lists every unexpired page with reports (PROTOCOL.md 22.6): counts per
  reason, whether reports were dropped (`reports_capped`), and the stored
  reports.

      mix relay.pages.reports

  In a release, use `bin/pages reports`.
  """
  use Mix.Task

  @requirements ["app.start"]

  @impl true
  def run(_argv) do
    case ClaudetteRelay.PagesCli.run(["reports"]) do
      {:ok, text} -> Mix.shell().info(text)
      {:error, message} -> Mix.raise(message)
    end
  end
end
