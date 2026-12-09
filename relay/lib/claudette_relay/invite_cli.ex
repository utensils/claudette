defmodule ClaudetteRelay.InviteCli do
  @moduledoc """
  The operator's invite command (PROTOCOL.md 5.2), shared by
  `mix relay.invite.create` and the release script `bin/invite`.

      --uses N             how many accounts the code can create (default 1)
      --expires-in 7d      lifetime: seconds, or a number with s, m, h or d (default 7d)
      --recover ACCOUNT_ID a recovery code for an existing account (5.2)
  """

  alias ClaudetteRelay.Accounts

  @switches [uses: :integer, expires_in: :string, recover: :string]

  @doc "Parses `argv` and creates the invite. Returns `{:ok, line}` or `{:error, message}`."
  def run(argv) do
    with {:ok, opts} <- parse(argv),
         {:ok, code} <- create(opts) do
      kind =
        if opts[:recover], do: "Recovery code for account #{opts[:recover]}", else: "Invite code"

      {:ok, "#{kind}: #{code} (uses: #{opts[:uses]}, expires in #{opts[:expires_in]} s)"}
    end
  end

  @doc """
  Entry point for the release script `bin/invite` (no Mix in a release). The
  options come from `RELAY_INVITE_ARGS`. Starts only the repo, not the server.
  """
  def release_main do
    Application.ensure_all_started(:ssl)
    Application.ensure_loaded(:claudette_relay)
    argv = OptionParser.split(System.get_env("RELAY_INVITE_ARGS", ""))

    {:ok, result, _} = Ecto.Migrator.with_repo(ClaudetteRelay.Repo, fn _repo -> run(argv) end)

    case result do
      {:ok, line} ->
        IO.puts(line)

      {:error, message} ->
        IO.puts(:stderr, message)
        System.halt(1)
    end
  end

  @doc false
  def parse(argv) do
    case OptionParser.parse(argv, strict: @switches) do
      {parsed, [], []} ->
        with {:ok, expires_in} <- duration(Keyword.get(parsed, :expires_in, "7d")),
             {:ok, recover} <- recover(parsed[:recover]) do
          {:ok, [uses: Keyword.get(parsed, :uses, 1), expires_in: expires_in, recover: recover]}
        end

      {_, rest, invalid} ->
        {:error, "unexpected arguments: #{inspect(rest ++ Enum.map(invalid, &elem(&1, 0)))}"}
    end
  end

  defp create(opts) do
    case Accounts.create_invite(opts) do
      {:ok, code} -> {:ok, code}
      {:error, :invalid_uses} -> {:error, "--uses must be a positive integer"}
      {:error, :invalid_expiry} -> {:error, "--expires-in must be positive"}
      {:error, :unknown_account} -> {:error, "no account with id #{opts[:recover]}"}
    end
  end

  @doc false
  def duration(value) do
    case Integer.parse(value) do
      {n, ""} -> {:ok, n}
      {n, "s"} -> {:ok, n}
      {n, "m"} -> {:ok, n * 60}
      {n, "h"} -> {:ok, n * 3600}
      {n, "d"} -> {:ok, n * 86_400}
      _ -> {:error, "--expires-in must look like 3600, 30m, 12h or 7d"}
    end
  end

  defp recover(nil), do: {:ok, nil}

  defp recover(id) do
    case Ecto.UUID.cast(id) do
      {:ok, uuid} -> {:ok, uuid}
      :error -> {:error, "--recover must be an account id (a UUID)"}
    end
  end
end
