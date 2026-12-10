defmodule ClaudetteRelay.Push.LogRedaction do
  @moduledoc """
  Keeps push credentials out of the logs (relay/AGENTS.md "No secrets in
  logs").

  Pigeon and Goth hold the APNs key and the FCM service account in their
  start arguments and process state, which OTP prints in supervisor and
  crash reports. This primary `:logger` filter, installed at boot when push
  is configured, withholds:

    * any log entry whose message or crash reason contains a fragment of a
      configured credential (`Push.Config.secret_fragments/1`), and
    * any crash or supervisor report that names a Pigeon or Goth module or
      process, or one of the relay's own push modules, since those may print
      a decoded key that no fragment matches. JOSE alone is not enough:
      OIDC sign-in (oidcc) uses it too, and its crash reports must stay
      visible.

  The entry is replaced by a fixed line, so the operator still sees that
  something failed.
  """

  @filter_id :claudette_relay_push_credentials
  @withheld "[log entry withheld: it may contain push credentials]"
  # Module and process names as they print: `Pigeon.APNS.Token`,
  # `{Goth, :init, 1}`, `ClaudetteRelay.Push.FCM`.
  @suspects ~r/\b(?:Pigeon|Goth)\b|ClaudetteRelay\.Push\./

  @doc "Installs the filter for `fragments` (replacing earlier ones). No fragments: removes it."
  def install([]), do: uninstall()

  def install(fragments) when is_list(fragments) do
    :persistent_term.put({__MODULE__, :fragments}, fragments)

    case :logger.add_primary_filter(@filter_id, {&__MODULE__.filter/2, nil}) do
      :ok -> :ok
      {:error, {:already_exist, _}} -> :ok
    end
  end

  @doc "Removes the filter."
  def uninstall do
    _ = :logger.remove_primary_filter(@filter_id)
    :persistent_term.erase({__MODULE__, :fragments})
    :ok
  end

  @doc "The text the filter puts in place of a withheld entry."
  def withheld, do: @withheld

  @doc false
  def filter(%{msg: msg, meta: meta} = event, _extra) do
    text = render(msg) <> render_meta(meta)

    if leaks?(text, fragments()) or suspect_report?(msg, meta, text) do
      %{event | msg: {:string, @withheld}, meta: Map.drop(meta, [:crash_reason, :report_cb])}
    else
      :ignore
    end
  end

  def filter(_event, _extra), do: :ignore

  defp fragments, do: :persistent_term.get({__MODULE__, :fragments}, [])

  defp leaks?(text, fragments), do: Enum.any?(fragments, &String.contains?(text, &1))

  defp suspect_report?(msg, meta, text) do
    report? = Map.has_key?(meta, :crash_reason) or match?({:report, %{label: _}}, msg)
    report? and Regex.match?(@suspects, text)
  end

  defp render({:string, chardata}) do
    IO.chardata_to_string(chardata)
  rescue
    _ -> full_inspect(chardata)
  end

  defp render({:report, report}), do: full_inspect(report)
  defp render({format, args}), do: full_inspect(format) <> full_inspect(args)
  defp render(other), do: full_inspect(other)

  defp render_meta(meta), do: full_inspect(Map.get(meta, :crash_reason))

  defp full_inspect(term), do: inspect(term, limit: :infinity, printable_limit: :infinity)
end
