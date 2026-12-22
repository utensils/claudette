defmodule ClaudetteRelay.Realtime.Notify do
  @moduledoc """
  Pushes from the relay to connected devices. Broadcasts reach every socket
  joined to the topic and carry `null` refs (PROTOCOL.md 7.1).
  """

  alias ClaudetteRelay.Protocol.Encoding
  alias ClaudetteRelayWeb.Endpoint

  @doc "The topic of one device."
  def device_topic(<<_::binary-size(32)>> = device_id), do: "device:" <> Encoding.b64(device_id)

  @doc "The topic of one account."
  def user_topic(account_id), do: "user:" <> account_id

  @doc "The socket id of a token family; broadcasting `token_revoked` closes its sockets with 4010."
  def family_socket_id(family_id), do: "socket_family:" <> family_id

  @doc "Pushes `event` to every socket of a device."
  def device(device_id, event, payload),
    do: Endpoint.broadcast(device_topic(device_id), event, payload)

  @doc "Pushes `event` to every socket of an account."
  def user(account_id, event, payload),
    do: Endpoint.broadcast(user_topic(account_id), event, payload)

  @doc "Closes every control socket authenticated with a token of these families."
  def disconnect_families(family_ids) do
    Enum.each(family_ids, &Endpoint.broadcast(family_socket_id(&1), "token_revoked", %{}))
  end
end
