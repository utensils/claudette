defmodule Mix.Tasks.Relay.Invite.Create do
  @shortdoc "Creates an invite or recovery code"
  @moduledoc """
  Creates an invite code (PROTOCOL.md 5.2).

      mix relay.invite.create [--uses 1] [--expires-in 7d] [--recover ACCOUNT_ID]

  In a release, use `bin/invite` with the same options.
  """
  use Mix.Task

  @requirements ["app.start"]

  @impl true
  def run(argv) do
    case ClaudetteRelay.InviteCli.run(argv) do
      {:ok, line} -> Mix.shell().info(line)
      {:error, message} -> Mix.raise(message)
    end
  end
end
