defmodule ClaudetteRelay.Pages do
  @moduledoc """
  Pages (PROTOCOL.md 22): device-signed publish, republish and unpublish,
  the account's listing, what the content host serves, reports, takedown
  and expiry.

  Page ids, page content and report text are secrets or publisher data:
  nothing here logs them, and errors never carry them.

  Every operation on a page runs under the account row, locked
  `FOR NO KEY UPDATE`, so the per-account caps are exact and a revocation in
  progress (an append holds the row `FOR UPDATE`) finishes first. Lock order:
  account, then page.
  """

  import Ecto.Query

  alias ClaudetteRelay.{Config, Repo}
  alias ClaudetteRelay.Pages.ContentHost
  alias ClaudetteRelay.Protocol.{Encoding, Keys, Layouts, PageOp}
  alias ClaudetteRelay.Schemas.{Account, Device, Page, PageReport, Token}

  @reasons %{
    "spam" => :reports_spam,
    "phishing" => :reports_phishing,
    "malware" => :reports_malware,
    "illegal" => :reports_illegal,
    "abuse" => :reports_abuse,
    "other" => :reports_other
  }
  @reason_names ~w(spam phishing malware illegal abuse other)

  # Reports stored per page: the first and the newest (22.6).
  @kept_reports 50
  @max_details 2_000
  @zero_hash <<0::256>>

  @doc "The report reasons, in the order the form shows them."
  def reasons, do: @reason_names

  @doc "The longest report `details`, in bytes."
  def max_details, do: @max_details

  ## Signed operations (22.5)

  @doc """
  Applies one `page_upload` for the caller's token. `received_ms` is when the
  request's headers arrived, for the `issued_at` check. Returns
  `{:ok, response_map}` or `{:error, code}`.
  """
  def apply_upload(token, body, received_ms, now \\ DateTime.utc_now())

  def apply_upload(%Token{device_id: nil}, _body, _received_ms, _now),
    do: {:error, :pre_enrolment_only}

  def apply_upload(%Token{} = token, body, received_ms, now) do
    with {:ok, op_bytes, f, sig, content} <- parse(body),
         :ok <- check(f.relay_origin == Config.origin(), :invalid_request),
         {:ok, account_bin} <- Encoding.uuid_to_bin(token.account_id),
         :ok <- check(f.account_id == account_bin, :invalid_request),
         :ok <- check(f.device_id == token.device_id, :invalid_request) do
      Repo.transaction(fn ->
        lock_account(token.account_id)

        with :ok <- active(token.account_id, f.device_id),
             :ok <- clock(f.issued_at, received_ms),
             {:ok, result} <- run(f.op, op_bytes, f, sig, content, token.account_id, now) do
          result
        else
          {:error, code} -> Repo.rollback(code)
        end
      end)
    end
  end

  defp parse(body) do
    case PageOp.parse_upload(body) do
      {:ok, op_bytes, f, sig, content} -> {:ok, op_bytes, f, sig, content}
      :error -> {:error, :invalid_request}
    end
  end

  defp lock_account(account_id) do
    Repo.one(
      from a in Account, where: a.id == ^account_id, lock: "FOR NO KEY UPDATE", select: a.id
    )
  end

  defp active(account_id, device_id) do
    case ClaudetteRelay.Devices.active_device(device_id) do
      %{account_id: ^account_id} -> :ok
      _ -> {:error, :device_revoked}
    end
  end

  defp clock(issued_at, received_ms) do
    skew_ms = Config.timeout(:clock_skew_s) * 1_000
    check(abs(issued_at - received_ms) <= skew_ms, :clock_skew)
  end

  defp run(:publish, op_bytes, f, sig, content, account_id, now) do
    case get_locked(f.page_id) do
      %Page{} = page ->
        if after?(page.expires_at, now) do
          retry(page, op_bytes, f, sig, content, account_id)
        else
          # Its last signed expiry has passed: the id is free again (22.5).
          Repo.delete_all(from p in Page, where: p.page_id == ^page.page_id)
          publish(op_bytes, f, sig, content, account_id, now)
        end

      nil ->
        publish(op_bytes, f, sig, content, account_id, now)
    end
  end

  defp run(:republish, op_bytes, f, sig, content, account_id, now) do
    with {:ok, page} <- owned(f, account_id, now),
         :ok <- check(page.state != "taken_down", :page_taken_down),
         :ok <- check(f.revision == page.revision + 1, :revision_conflict),
         :ok <- expiry(f),
         :ok <- content_rules(f, content),
         :ok <- bytes_cap(account_id, now, f.content_size, page.page_id),
         :ok <- signature(op_bytes, sig, f) do
      expires_at = from_ms(f.expires_at)

      {1, _} =
        Repo.update_all(
          from(p in Page, where: p.page_id == ^page.page_id),
          set: [
            content: content,
            content_size: f.content_size,
            revision: f.revision,
            expires_at: expires_at,
            device_id: f.device_id,
            updated_at: now
          ]
        )

      {:ok, response(f.mode, f.page_id, f.revision, f.expires_at)}
    end
  end

  defp run(:unpublish, op_bytes, f, sig, content, account_id, now) do
    with {:ok, page} <- owned(f, account_id, now),
         :ok <- check(f.revision == page.revision, :revision_conflict),
         :ok <-
           check(
             f.expires_at == 0 and f.content_size == 0 and f.content_hash == @zero_hash and
               content == "",
             :invalid_request
           ),
         :ok <- signature(op_bytes, sig, f) do
      # A taken-down page keeps its state (and keeps answering 410); its
      # content is already gone. The stored expiry is the last signed one,
      # and the row lives until then.
      if page.state == "live" do
        Repo.update_all(from(p in Page, where: p.page_id == ^page.page_id),
          set: [state: "unpublished", content: nil, content_size: 0, updated_at: now]
        )
      end

      {:ok, %{}}
    end
  end

  # A page of this account, in this mode, not unpublished or expired.
  defp owned(f, account_id, now) do
    case get_locked(f.page_id) do
      %Page{account_id: ^account_id, state: state} = page
      when state in ["live", "taken_down"] ->
        if after?(page.expires_at, now) and PageOp.mode_name(page.mode) == f.mode,
          do: {:ok, page},
          else: {:error, :not_found}

      _ ->
        {:error, :not_found}
    end
  end

  # The identical publish of a page still live returns the same answer and
  # changes nothing; anything else on a stored id is refused.
  defp retry(page, op_bytes, f, sig, content, account_id) do
    with :ok <-
           check(
             page.state == "live" and page.account_id == account_id and
               page.publish_op_hash == Keys.sha256(op_bytes),
             :invalid_request
           ),
         :ok <- content_rules(f, content),
         :ok <- signature(op_bytes, sig, f) do
      {:ok, response(f.mode, f.page_id, f.revision, f.expires_at)}
    end
  end

  defp publish(op_bytes, f, sig, content, account_id, now) do
    with :ok <- check(f.revision == 1, :invalid_request),
         :ok <- expiry(f),
         :ok <- content_rules(f, content),
         :ok <- caps(account_id, now, f.content_size),
         :ok <- signature(op_bytes, sig, f) do
      page = %{
        page_id: f.page_id,
        account_id: account_id,
        mode: PageOp.mode_byte(f.mode),
        state: "live",
        revision: 1,
        expires_at: from_ms(f.expires_at),
        device_id: f.device_id,
        content: content,
        content_size: f.content_size,
        publish_op_hash: Keys.sha256(op_bytes),
        inserted_at: now,
        updated_at: now
      }

      # Another account publishing the same random id at the same moment
      # would be a conflict; never let the unique violation (which names the
      # key) reach a log.
      case Repo.insert_all(Page, [page], on_conflict: :nothing) do
        {1, _} -> {:ok, response(f.mode, f.page_id, 1, f.expires_at)}
        {0, _} -> {:error, :invalid_request}
      end
    end
  end

  defp get_locked(page_id),
    do: Repo.one(from p in Page, where: p.page_id == ^page_id, lock: "FOR UPDATE")

  defp expiry(f) do
    max_ms = Config.limit(:page_max_expiry_seconds) * 1_000

    check(
      f.expires_at > f.issued_at and f.expires_at - f.issued_at <= max_ms,
      :invalid_request
    )
  end

  defp content_rules(f, content) do
    max = Config.limit(:page_max_bytes)

    cond do
      f.content_size == 0 -> {:error, :invalid_request}
      f.content_size > max -> {:error, :page_too_large}
      byte_size(content) != f.content_size -> {:error, :invalid_request}
      Keys.sha256(content) != f.content_hash -> {:error, :invalid_request}
      true -> mode_content(f.mode, content)
    end
  end

  defp mode_content(:public, content), do: check(String.valid?(content), :invalid_request)

  defp mode_content(:private_link, content),
    do: check(match?(<<1, _::binary>>, content) and byte_size(content) >= 29, :invalid_request)

  defp caps(account_id, now, size) do
    {count, bytes} = usage(account_id, now, nil)

    check(
      count < Config.limit(:account_live_pages) and
        bytes + size <= Config.limit(:account_page_bytes),
      :too_many_pages
    )
  end

  defp bytes_cap(account_id, now, size, page_id) do
    {_count, bytes} = usage(account_id, now, page_id)
    check(bytes + size <= Config.limit(:account_page_bytes), :too_many_pages)
  end

  # Live and taken-down pages count toward the page cap until their last
  # signed expiry; taken-down ones hold no bytes (22.5).
  defp usage(account_id, now, except_page_id) do
    query =
      from p in Page,
        where:
          p.account_id == ^account_id and p.expires_at > ^now and
            p.state in ["live", "taken_down"],
        select: {count(p.page_id), coalesce(sum(p.content_size), 0)}

    query = if except_page_id, do: where(query, [p], p.page_id != ^except_page_id), else: query
    {count, bytes} = Repo.one(query)
    {count, to_integer(bytes)}
  end

  defp to_integer(%Decimal{} = d), do: Decimal.to_integer(d)
  defp to_integer(n) when is_integer(n), do: n

  # Checked last (22.5), under the operation's own device.
  defp signature(op_bytes, sig, f),
    do: check(Keys.verify(op_bytes, sig, f.device_id), :signature_invalid)

  defp response(mode, page_id, revision, expires_at_ms),
    do: %{url: url(mode, page_id), revision: revision, expires_at: expires_at_ms}

  @doc "The page's URL on the content host, without a fragment."
  def url(mode, page_id), do: ContentHost.origin() <> path(mode, page_id)

  defp path(:public, page_id), do: "/p/" <> Encoding.b64(page_id)
  defp path(:private_link, page_id), do: "/l/" <> Encoding.b64(page_id)

  ## Listing (22.5)

  @doc "The account's unexpired pages that are live or taken down, at most `account_live_pages`."
  def list(account_id, now \\ DateTime.utc_now()) do
    from(p in Page,
      where:
        p.account_id == ^account_id and p.expires_at > ^now and
          p.state in ["live", "taken_down"],
      order_by: [asc: p.inserted_at, asc: p.page_id],
      limit: ^Config.limit(:account_live_pages),
      select: %{
        page_id: p.page_id,
        mode: p.mode,
        revision: p.revision,
        expires_at: p.expires_at,
        state: p.state,
        device_id: p.device_id
      }
    )
    |> Repo.all()
    |> Enum.map(fn p ->
      %{
        page_id: Encoding.b64(p.page_id),
        mode: Atom.to_string(PageOp.mode_name(p.mode)),
        revision: p.revision,
        expires_at: DateTime.to_unix(p.expires_at, :millisecond),
        state: p.state,
        device_id: Encoding.b64(p.device_id)
      }
    end)
  end

  ## The content host (22.2 to 22.4)

  @doc """
  The page a content-host path names: `{:live, page}`, `:taken_down` or
  `:not_found` (unknown, expired, unpublished, or another mode).
  """
  def lookup(page_id, mode, now \\ DateTime.utc_now()) do
    case Repo.one(from p in Page, where: p.page_id == ^page_id and p.expires_at > ^now) do
      %Page{mode: m, state: state} = page ->
        cond do
          PageOp.mode_name(m) != mode -> :not_found
          state == "live" -> {:live, page}
          state == "taken_down" -> :taken_down
          true -> :not_found
        end

      nil ->
        :not_found
    end
  end

  @doc "A live page's content, or nil."
  def content(%Page{page_id: page_id}, now \\ DateTime.utc_now()) do
    Repo.one(
      from p in Page,
        where: p.page_id == ^page_id and p.state == "live" and p.expires_at > ^now,
        select: p.content
    )
  end

  @doc """
  The publisher bar's facts (22.3): the account's self-chosen
  `display_name`, and the fingerprint (4.3) of the root of its current log.
  """
  def publisher(%Page{account_id: account_id}) do
    name = Repo.one(from a in Account, where: a.id == ^account_id, select: a.display_name)

    root =
      Repo.one(
        from d in Device,
          join: a in Account,
          on: a.id == d.account_id and a.log_epoch == d.epoch,
          where: d.account_id == ^account_id and d.added_seq == 0,
          select: d.device_id
      )

    %{display_name: name, fingerprint: root && Layouts.fingerprint(root)}
  end

  ## Reports and takedown (22.6)

  @doc """
  Records a report about a live page. Returns `:ok`, `:taken_down`,
  `:not_found` or `{:error, :invalid}` for a bad reason or details.
  """
  def report(page_id, mode, reason, details, now \\ DateTime.utc_now())

  def report(page_id, mode, reason, details, now)
      when is_map_key(@reasons, reason) and is_binary(details) do
    if byte_size(details) <= @max_details and String.valid?(details) do
      do_report(page_id, mode, reason, details, now)
    else
      {:error, :invalid}
    end
  end

  def report(_page_id, _mode, _reason, _details, _now), do: {:error, :invalid}

  defp do_report(page_id, mode, reason, details, now) do
    field = Map.fetch!(@reasons, reason)
    mode_byte = PageOp.mode_byte(mode)

    Repo.transaction(fn ->
      # One statement: the row lock orders concurrent reports, and `seq` is
      # this report's number among every report the page received.
      incs = [{:reports_total, 1}, {field, 1}]

      {count, rows} =
        Repo.update_all(
          from(p in Page,
            where:
              p.page_id == ^page_id and p.mode == ^mode_byte and p.state == "live" and
                p.expires_at > ^now,
            select: p.reports_total,
            update: [
              inc: ^incs,
              set: [
                reports_capped: fragment("(? + 1) > ?", p.reports_total, ^(2 * @kept_reports))
              ]
            ]
          ),
          []
        )

      case {count, rows} do
        {1, [seq]} ->
          Repo.insert_all(PageReport, [
            %{page_id: page_id, seq: seq, reason: reason, details: details, inserted_at: now}
          ])

          # Keep the first 50 and the newest 50.
          Repo.delete_all(
            from r in PageReport,
              where:
                r.page_id == ^page_id and r.seq > ^@kept_reports and
                  r.seq <= ^(seq - @kept_reports)
          )

          :ok

        {0, _} ->
          case lookup(page_id, mode, now) do
            :taken_down -> :taken_down
            _ -> :not_found
          end
      end
    end)
    |> elem(1)
  end

  @doc """
  Takes a page down by id (22.6): deletes its content and keeps the row,
  state `taken_down`, until its last signed expiry. Returns `:ok`,
  `{:error, :not_found}` or `{:error, :not_live}` (unpublished).
  """
  def takedown(page_id, now \\ DateTime.utc_now()) do
    {count, _} =
      Repo.update_all(
        from(p in Page,
          where:
            p.page_id == ^page_id and p.expires_at > ^now and p.state in ["live", "taken_down"]
        ),
        set: [state: "taken_down", content: nil, content_size: 0, updated_at: now]
      )

    cond do
      count == 1 ->
        :ok

      Repo.exists?(from p in Page, where: p.page_id == ^page_id and p.expires_at > ^now) ->
        {:error, :not_live}

      true ->
        {:error, :not_found}
    end
  end

  @doc """
  Every unexpired page with reports, for the operator: counts, the capped
  flag and the stored reports, most reported first.
  """
  def reports(now \\ DateTime.utc_now()) do
    pages =
      Repo.all(
        from p in Page,
          where: p.reports_total > 0 and p.expires_at > ^now,
          order_by: [desc: p.reports_total, asc: p.page_id]
      )

    ids = Enum.map(pages, & &1.page_id)

    stored =
      from(r in PageReport, where: r.page_id in ^ids, order_by: [asc: r.seq])
      |> Repo.all()
      |> Enum.group_by(& &1.page_id)

    Enum.map(pages, fn p ->
      %{
        page_id: Encoding.b64(p.page_id),
        mode: PageOp.mode_name(p.mode),
        state: p.state,
        expires_at: p.expires_at,
        total: p.reports_total,
        counts: Map.new(@reasons, fn {name, field} -> {name, Map.fetch!(p, field)} end),
        capped: p.reports_capped,
        reports: Map.get(stored, p.page_id, [])
      }
    end)
  end

  ## Expiry (22.6)

  @doc "Deletes pages (and their reports) past their last signed expiry. Returns the count."
  def sweep(now \\ DateTime.utc_now()) do
    {count, _} = Repo.delete_all(from p in Page, where: p.expires_at <= ^now)
    count
  end

  ## Helpers

  defp check(true, _code), do: :ok
  defp check(false, code), do: {:error, code}

  defp after?(%DateTime{} = expires_at, now), do: DateTime.compare(expires_at, now) == :gt

  defp from_ms(ms), do: DateTime.from_unix!(ms, :millisecond) |> DateTime.add(0, :microsecond)
end
