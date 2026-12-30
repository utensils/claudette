defmodule ClaudetteRelayWeb.Content.HTML do
  @moduledoc """
  The fixed pages of the content host (PROTOCOL.md 22.3, 22.4, 22.6) and
  their policies. Every value placed in a page is HTML-escaped; none comes
  from a page's content.
  """

  alias ClaudetteRelay.Pages
  alias ClaudetteRelay.Pages.ContentHost

  @doc "22.3: the publisher frame's policy, also used by the report form and fixed pages."
  def frame_policy,
    do:
      "default-src 'none'; style-src 'self'; img-src 'self'; frame-src 'self'; " <>
        "form-action 'self'; base-uri 'none'; frame-ancestors 'none'"

  @doc "22.4: the reader page's policy."
  def reader_policy,
    do:
      "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; " <>
        "frame-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'"

  @doc "22.3: the publisher frame of a public page."
  def frame(page_path, publisher, expires_at) do
    name =
      case display_name(publisher.display_name) do
        "" -> "(no name)"
        name -> h(name)
      end

    fingerprint = if publisher.fingerprint, do: h(publisher.fingerprint), else: "unknown"

    layout("Published page", "frame", """
    <header class="bar">
    <p class="who">Published by <strong class="name"><bdi>#{name}</bdi></strong> <span class="label">(a name the publisher chose; not verified)</span> <span class="fp">account fingerprint <code><bdi dir="ltr">#{fingerprint}</bdi></code></span></p>
    <p class="what">Published through this relay, which did not check this page. It expires on #{date(expires_at)}. <a href="#{page_path}/report" rel="noreferrer">Report</a></p>
    </header>
    <iframe class="doc" title="Published page" sandbox="#{ContentHost.sandbox()}" referrerpolicy="no-referrer" src="#{page_path}/doc"></iframe>
    """)
  end

  @doc """
  22.4: the reader page, the same bytes for every link. It names no page:
  `reader.js` reads the id from the path and the key from the fragment.
  """
  def reader do
    layout(
      "Private link",
      "reader",
      """
      <header class="bar">
      <p class="what">A private link published through this relay. This page decrypts it in your browser; the relay cannot read it while it serves this page honestly. <a id="report" hidden rel="noreferrer">Report</a></p>
      <p id="status" class="status" role="status">Opening the link…</p>
      </header>
      <main id="doc" class="docwrap"></main>
      <noscript><p class="status">This private link needs JavaScript to decrypt it.</p></noscript>
      """,
      ~s(<script src="/_/reader.js" defer></script>)
    )
  end

  @doc """
  22.4: the sandbox shell. Its inline script accepts the first message from
  the parent whose `type` is `claudette-page`, then replaces itself with the
  HTML. Every other message is ignored.
  """
  def shell do
    """
    <!DOCTYPE html>
    <html><head><meta charset="utf-8"><script>
    (function () {
      var done = false;
      window.addEventListener("message", function (e) {
        if (done || e.source !== window.parent) return;
        var d = e.data;
        if (!d || typeof d !== "object" || d.type !== "claudette-page" || typeof d.html !== "string") return;
        done = true;
        document.open();
        document.write(d.html);
        document.close();
      });
    })();
    </script></head><body></body></html>
    """
  end

  @doc "22.6: the report form."
  def report_form(error \\ nil) do
    options =
      Enum.map_join(Pages.reasons(), "\n", fn reason ->
        ~s(<option value="#{reason}">#{reason_label(reason)}</option>)
      end)

    error = if error, do: ~s(<p class="error">#{h(error)}</p>), else: ""

    layout("Report this page", "report", """
    <main class="form">
    <h1>Report this page</h1>
    <p>Tell the operator of this relay what is wrong with this page. You do not need to sign in, and nothing about you is stored.</p>
    #{error}
    <form method="post">
    <label for="reason">Reason</label>
    <select id="reason" name="reason" required>
    #{options}
    </select>
    <label for="details">Details (optional, at most #{Pages.max_details()} bytes)</label>
    <textarea id="details" name="details" rows="6" maxlength="#{Pages.max_details()}"></textarea>
    <button type="submit">Send report</button>
    </form>
    </main>
    """)
  end

  @doc "22.6: after a report."
  def report_thanks,
    do:
      message(
        "Thank you",
        "Your report was sent to the operator of this relay."
      )

  @doc "22.6: a taken-down page, on every path."
  def gone,
    do:
      message(
        "Page removed",
        "The operator of this relay removed this page."
      )

  def not_found,
    do: message("Not found", "There is no page here. It may have expired or been unpublished.")

  def feature_disabled,
    do: message("Not available", "This relay does not offer pages (feature_disabled).")

  def rate_limited, do: message("Too many requests", "Too many requests. Try again later.")

  def bad_report,
    do: report_form("That report is not valid. Choose a reason and keep the details short.")

  @doc "A fixed message page under the frame policy."
  def message(title, text),
    do:
      layout(
        title,
        "message",
        ~s(<main class="form"><h1>#{h(title)}</h1><p>#{h(text)}</p></main>)
      )

  defp layout(title, class, body, head_extra \\ "") do
    """
    <!DOCTYPE html>
    <html lang="en"><head><meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <meta name="robots" content="noindex, nofollow, noarchive">
    <meta name="referrer" content="no-referrer">
    <title>#{h(title)}</title>
    <link rel="stylesheet" href="/_/page.css">#{head_extra}
    </head><body class="#{class}">
    #{body}</body></html>
    """
  end

  @doc """
  A display name as the publisher bar shows it: without Unicode format
  characters (category Cf: bidi embeddings, overrides and isolates,
  zero-width characters) or control characters, so a name cannot reorder or
  hide the text around it. The bar also isolates it in `<bdi>`.
  """
  def display_name(name) when is_binary(name) do
    if String.valid?(name),
      do: name |> String.replace(~r/[\p{Cf}\p{Cc}]/u, "") |> String.trim(),
      else: ""
  end

  def display_name(_), do: ""

  defp reason_label("spam"), do: "Spam"
  defp reason_label("phishing"), do: "Phishing or a fake sign-in"
  defp reason_label("malware"), do: "Malware"
  defp reason_label("illegal"), do: "Illegal content"
  defp reason_label("abuse"), do: "Abuse or harassment"
  defp reason_label("other"), do: "Something else"

  defp date(%DateTime{} = dt), do: Calendar.strftime(dt, "%Y-%m-%d %H:%M UTC")

  defp h(value), do: value |> to_string() |> Plug.HTML.html_escape()
end
