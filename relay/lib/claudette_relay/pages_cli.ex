defmodule ClaudetteRelay.PagesCli do
  @moduledoc """
  The operator's page commands (PROTOCOL.md 22.6), shared by the mix tasks
  `relay.pages.reports` and `relay.pages.takedown` and the release script
  `bin/pages`. There is no admin surface yet (D83).

      reports              every unexpired page with reports: counts per
                           reason, whether reports were dropped
                           (reports_capped), and the stored reports
      takedown PAGE_ID     delete the page's content; every path of it
                           answers 410 until its last signed expiry

  Output goes to the operator's terminal, never to the relay's log.
  """

  alias ClaudetteRelay.Pages
  alias ClaudetteRelay.Protocol.Encoding

  @usage "usage: reports | takedown PAGE_ID"

  @doc "Runs a command. Returns `{:ok, text}` or `{:error, message}`."
  def run(["reports"]), do: {:ok, format(Pages.reports())}

  def run(["takedown", id]) do
    with {:ok, page_id} <- decode(id) do
      case Pages.takedown(page_id) do
        :ok ->
          {:ok, "Taken down. Every path of the page now answers 410 until it expires."}

        {:error, :not_found} ->
          {:error, "no live page with that id (unknown or expired)"}

        {:error, :not_live} ->
          {:error, "the page was already unpublished; its content is gone"}
      end
    end
  end

  def run(_argv), do: {:error, @usage}

  @doc """
  Entry point for the release script `bin/pages` (no Mix in a release). The
  arguments come from `RELAY_PAGES_ARGS`. Starts only the repo, not the server.
  """
  def release_main do
    Application.ensure_all_started(:ssl)
    Application.ensure_loaded(:claudette_relay)
    argv = OptionParser.split(System.get_env("RELAY_PAGES_ARGS", ""))

    {:ok, result, _} = Ecto.Migrator.with_repo(ClaudetteRelay.Repo, fn _repo -> run(argv) end)

    case result do
      {:ok, text} ->
        IO.puts(text)

      {:error, message} ->
        IO.puts(:stderr, message)
        System.halt(1)
    end
  end

  defp decode(id) do
    case Encoding.decode_b64(id, 16) do
      {:ok, bin} -> {:ok, bin}
      :error -> {:error, "a page id is 22 characters of base64url (the part after /p/ or /l/)"}
    end
  end

  defp format([]), do: "No reported pages."

  defp format(pages) do
    Enum.map_join(pages, "\n\n", fn p ->
      counts =
        Pages.reasons()
        |> Enum.filter(&(p.counts[&1] > 0))
        |> Enum.map_join(", ", &"#{&1}: #{p.counts[&1]}")

      capped =
        if p.capped,
          do: "\n  reports_capped: only the first 50 and the newest 50 are stored",
          else: ""

      reports =
        Enum.map_join(p.reports, "", fn r ->
          "\n  ##{r.seq} #{DateTime.to_iso8601(r.inserted_at)} #{r.reason}: #{inspect(r.details)}"
        end)

      "#{p.page_id} (#{p.mode}, #{p.state}, expires #{DateTime.to_iso8601(p.expires_at)})" <>
        "\n  #{p.total} reports: #{counts}" <> capped <> reports
    end)
  end
end
