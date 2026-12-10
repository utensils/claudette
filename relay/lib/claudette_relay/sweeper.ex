defmodule ClaudetteRelay.Sweeper do
  @moduledoc """
  Deletes rows the relay no longer needs, every `sweep_interval_ms`.

  Deleting a row must not change any response, so each table keeps its rows
  as long as a lookup could still tell an expired row from a missing one:

    * Nonces, login requests and enrolments go at `expires_at`. An expired
      row and a missing one already get the same answer.
    * Enrolment tickets stay a day past `expires_at`, so a late redeem still
      gets `ticket_expired` rather than `invalid_ticket` (6.4). Nothing reads a
      ticket after it is redeemed; the enrolment carries its approver.
    * Tokens stay `refresh_ttl_s` past `expires_at`, so a client still gets
      `token_expired` or `token_revoked` (not `token_invalid`) for any token
      it could still hold, and a used refresh token keeps triggering reuse
      detection (5.1) beyond its own lifetime.
    * Team invites stay `team_invite_grace_s` past `expires_at`, so a late
      redeem still gets `invite_expired` rather than `invalid_invite` (12.3).
    * `recent_connects` rows go once both their offer and their acceptance
      are older than the `recent_connect_s` window (6.6).
    * Push registrations of devices that are no longer active go at once
      (13.1). Revocation already deletes them; this catches any left over.
    * Mailbox items go at `expires_at` (21.10), with their bodies. Every
      mailbox read already treats an expired item as gone. Deliveries to
      devices that are no longer active, items whose sender is no longer
      active, and items left with no delivery go too; revocation already
      deletes them, and this catches any left over.
    * Pages go, with their reports, at their last signed `expires_at`
      (22.6). Every lookup already treats an expired page as unknown.
  """
  use GenServer

  import Ecto.Query, only: [from: 2]

  alias ClaudetteRelay.{Config, Repo}

  alias ClaudetteRelay.Schemas.{
    EnrolTicket,
    Enrolment,
    LoginRequest,
    Nonce,
    RecentConnect,
    TeamInvite,
    Token
  }

  require Logger

  @ticket_grace_s 86_400

  @doc "The sweeper's child spec, or none when `sweep_interval_ms` is nil."
  def child_specs do
    case Config.timeout(:sweep_interval_ms) do
      nil -> []
      interval -> [{__MODULE__, interval}]
    end
  end

  def start_link(interval), do: GenServer.start_link(__MODULE__, interval, name: __MODULE__)

  @doc "Deletes every expired row now. Returns the count deleted per table."
  def sweep(now \\ DateTime.utc_now()) do
    expired =
      for {schema, grace_s} <- [
            {Nonce, 0},
            {LoginRequest, 0},
            {Enrolment, 0},
            {EnrolTicket, @ticket_grace_s},
            {Token, Config.timeout(:refresh_ttl_s)},
            {TeamInvite, Config.timeout(:team_invite_grace_s)}
          ] do
        cutoff = DateTime.add(now, -grace_s, :second)
        {count, _} = Repo.delete_all(from r in schema, where: r.expires_at <= ^cutoff)
        {schema.__schema__(:source), count}
      end

    since = DateTime.add(now, -Config.timeout(:recent_connect_s), :second)

    {connects, _} =
      Repo.delete_all(
        from r in RecentConnect,
          where: r.offered_at < ^since and (is_nil(r.accepted_at) or r.accepted_at < ^since)
      )

    Map.new([
      {"recent_connects", connects},
      {"push_registrations", ClaudetteRelay.Push.sweep_inactive()},
      {"mailbox_items", ClaudetteRelay.Mailbox.sweep(now)},
      {"pages", ClaudetteRelay.Pages.sweep(now)} | expired
    ])
  end

  @impl true
  def init(interval) do
    schedule(interval)
    {:ok, interval}
  end

  @impl true
  def handle_info(:sweep, interval) do
    try do
      counts = sweep()
      Logger.debug("sweeper deleted #{inspect(counts)}")
    rescue
      e -> Logger.warning("sweeper failed: #{Exception.format_banner(:error, e)}")
    end

    schedule(interval)
    {:noreply, interval}
  end

  defp schedule(interval), do: Process.send_after(self(), :sweep, interval)
end
