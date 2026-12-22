defmodule ClaudetteRelay.Pipe do
  @moduledoc """
  The blind pipe (PROTOCOL.md section 9): pairs two binary WebSockets and
  forwards opaque frames under byte, time and quota caps. It never decodes,
  inspects, stores or logs a frame.

  Each pipe is a `ClaudetteRelay.Pipe.Server` created when a host accepts a
  connect request. Tickets are single use because the server, a single
  process, removes a ticket as it hands it out. Pipe state, concurrency counts
  and daily quotas are in-process: they hold for one relay node.

  Attribution (9.2): concurrency and bytes are charged to the **initiator's**
  (guest's) account only.
  """

  alias ClaudetteRelay.Config
  alias ClaudetteRelay.Pipe.{Quota, Server}
  alias ClaudetteRelay.Protocol.{Encoding, Keys}

  @index ClaudetteRelay.Pipe.Index

  @doc "Supervision children for pipes."
  def child_specs do
    [
      {Registry, keys: :duplicate, name: @index},
      {DynamicSupervisor, name: ClaudetteRelay.Pipe.Supervisor, strategy: :one_for_one},
      Quota
    ]
  end

  @doc """
  Creates a pipe for an accepted connect request. `info` has `request_id`,
  `guest_device`, `guest_account`, `host_device`, `host_account`. Returns
  `{:ok, %{pipe_id, initiator_ticket, responder_ticket}}` with raw tickets.
  """
  def create(info) do
    pipe_id = Encoding.new_id()
    initiator = Keys.random(32)
    responder = Keys.random(32)

    args =
      Map.merge(info, %{
        pipe_id: pipe_id,
        tickets: %{
          Keys.sha256(initiator) => {:initiator, info.guest_device},
          Keys.sha256(responder) => {:responder, info.host_device}
        }
      })

    {:ok, _pid} = DynamicSupervisor.start_child(ClaudetteRelay.Pipe.Supervisor, {Server, args})
    {:ok, %{pipe_id: pipe_id, initiator_ticket: initiator, responder_ticket: responder}}
  end

  @doc """
  Claims a ticket for the calling WebSocket process. Returns
  `{:ok, :waiting, pipe}` or `{:ok, :paired, pipe}` (with `pipe.peer`), or
  `:error` for an unknown, used or expired ticket.
  """
  def claim(<<_::binary-size(32)>> = ticket) do
    hash = Keys.sha256(ticket)

    case Registry.lookup(@index, {:ticket, hash}) do
      [{pid, _} | _] -> Server.claim(pid, hash, self())
      [] -> :error
    end
  end

  def claim(_), do: :error

  @doc "Live pipes initiated by `account_id` (accepted, waiting or paired)."
  def active_count(account_id), do: length(Registry.lookup(@index, {:account, account_id}))

  @doc "Whether the account's daily pipe bytes are used up."
  def quota_exceeded?(account_id),
    do: Quota.today(account_id) >= Config.limit(:account_daily_pipe_bytes)

  @doc "Closes every pipe a device is in, both ends, with `code` (4010 on revocation)."
  def close_device(device_id, code) do
    for {pid, _} <- Registry.lookup(@index, {:device, device_id}),
        do: Server.close_all(pid, code)

    :ok
  end

  @doc false
  def index, do: @index
end
