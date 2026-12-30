defmodule ClaudetteRelayWeb.Errors do
  @moduledoc """
  Error bodies and codes (PROTOCOL.md section 16).

  HTTP: `{"error": {"code", "message", "retry_after"?}}` with the status
  below. Channels: `{"code", "message", "retry_after"?}` as the error reply.
  Messages never echo request data.
  """

  import Plug.Conn

  @status %{
    unsupported_version: 404,
    not_found: 404,
    feature_disabled: 404,
    invalid_request: 400,
    invalid_invite: 400,
    invite_expired: 410,
    login_expired: 410,
    slow_down: 429,
    token_invalid: 401,
    token_expired: 401,
    token_revoked: 401,
    refresh_reused: 401,
    pre_enrolment_only: 403,
    log_not_empty: 409,
    invalid_ticket: 400,
    ticket_expired: 410,
    device_known: 409,
    enrolment_expired: 410,
    enrolment_closed: 410,
    device_revoked: 403,
    nonce_invalid: 403,
    signature_invalid: 403,
    clock_skew: 400,
    seq_conflict: 409,
    device_log_invalid: 400,
    rate_limited: 429,
    # Mailbox (21.6). not_reachable and quota_exceeded are Channels errors
    # elsewhere; these statuses apply only where they are sent over HTTP.
    not_reachable: 403,
    quota_exceeded: 403,
    mailbox_full: 409,
    fetch_limit: 429,
    item_too_large: 413,
    page_too_large: 413,
    revision_conflict: 409,
    too_many_pages: 409,
    page_taken_down: 410
  }

  @messages %{
    unsupported_version: "This protocol version is not served here",
    not_found: "Not found",
    feature_disabled: "This relay does not offer this feature",
    invalid_request: "The request is malformed",
    invalid_invite: "The invite code is not valid",
    invite_expired: "The invite code has expired",
    login_expired: "The sign-in request has expired",
    slow_down: "Polling too fast",
    token_invalid: "The access token is not valid",
    token_expired: "The access token has expired",
    token_revoked: "The token was revoked",
    refresh_reused: "The refresh token was already used",
    pre_enrolment_only: "This needs a device-bound token",
    log_not_empty: "The account already has a device log",
    invalid_ticket: "The enrolment code is not valid",
    ticket_expired: "The enrolment code has expired",
    device_known: "This device key is already known",
    enrolment_mismatch: "The entry does not match the enrolment",
    enrolment_expired: "The enrolment has expired",
    enrolment_closed: "The enrolment was already decided",
    seq_conflict: "The log changed; read it again and retry",
    device_log_invalid: "The device log entry is invalid",
    device_revoked: "This device is not active",
    nonce_invalid: "The nonce is unknown, expired or used",
    signature_invalid: "The signature does not verify",
    clock_skew: "The device clock is too far off",
    unauthorized: "Not allowed",
    unauthorized_topic: "Not allowed to join this topic",
    device_offline: "The device is not online",
    not_reachable: "The device is not reachable from this account",
    too_many_pending: "Too many pending connect requests",
    too_many_pipes: "Too many open pipes for this account",
    too_many_tickets: "Too many open enrolment tickets",
    quota_exceeded: "The daily pipe quota is used up",
    rate_limited: "Too many requests",
    already_member: "Already a member of this team",
    too_many_teams: "Too many teams for this account",
    team_full: "The team has too many members",
    too_many_push_registrations: "Too many devices in this account have wake-ups on",
    mailbox_full: "A recipient has too many pending items",
    fetch_limit: "This item was fetched as often as allowed",
    item_too_large: "The item is too large",
    page_too_large: "The page is too large",
    revision_conflict: "The page changed; read its revision and retry",
    too_many_pages: "Too many pages, or too many page bytes, for this account",
    page_taken_down: "The relay operator took this page down"
  }

  # too_many_invites covers three caps (12.2); the message says which.
  @too_many_invites %{
    team: "Too many open invites for this team",
    team_target: "The invited account already has an open invite to this team",
    target: "Too many open invites for the invited account"
  }

  @doc "A human-readable message for a code."
  def message(code), do: Map.get(@messages, code, "Request failed")

  @doc """
  The Channels error reply for `code`, `{:rate_limited, retry_after}` or
  `{:too_many_invites, cap}`, where `cap` is `:team`, `:team_target` or
  `:target`.
  """
  def channel({:rate_limited, retry_after}),
    do: %{code: "rate_limited", message: message(:rate_limited), retry_after: retry_after}

  def channel({:too_many_invites, cap}),
    do: %{code: "too_many_invites", message: Map.fetch!(@too_many_invites, cap)}

  def channel(code) when is_atom(code), do: %{code: Atom.to_string(code), message: message(code)}

  @doc "Sends the HTTP error for `code`, `{:rate_limited, retry_after}` or `{:fetch_limit, retry_after}`."
  def send_error(conn, {:rate_limited, retry_after}) do
    conn
    |> put_resp_header("retry-after", Integer.to_string(retry_after))
    |> send_json(429, %{
      code: "rate_limited",
      message: message(:rate_limited),
      retry_after: retry_after
    })
  end

  # The per-item fetch cap (21.6): its retry_after is the time until the
  # item expires, not a backoff.
  def send_error(conn, {:fetch_limit, retry_after}) do
    conn
    |> put_resp_header("retry-after", Integer.to_string(retry_after))
    |> send_json(429, %{
      code: "fetch_limit",
      message: message(:fetch_limit),
      retry_after: retry_after
    })
  end

  def send_error(conn, :slow_down) do
    send_json(conn, 429, %{code: "slow_down", message: message(:slow_down), retry_after: 5})
  end

  def send_error(conn, code) when is_atom(code),
    do: send_error(conn, code, Map.get(@status, code, 400))

  @doc "Sends the HTTP error for `code` with an explicit status (where a section says so)."
  def send_error(conn, code, status) when is_atom(code) do
    send_json(conn, status, %{code: Atom.to_string(code), message: message(code)})
  end

  @doc """
  Sends the HTTP error for `code` with extra fields in the error object, for
  example `device_ids` on `not_reachable` and `mailbox_full` (21.6), or a
  `message` that replaces the default.
  """
  def send_error_fields(conn, code, fields) when is_atom(code) and is_map(fields) do
    error = Map.merge(%{code: Atom.to_string(code), message: message(code)}, fields)
    send_json(conn, Map.get(@status, code, 400), error)
  end

  defp send_json(conn, status, error) do
    conn
    |> put_resp_content_type("application/json")
    |> send_resp(status, Jason.encode!(%{error: error}))
    |> halt()
  end
end
