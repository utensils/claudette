defmodule ClaudetteRelay.ChannelHelpers do
  @moduledoc "Joining channels as a device in `Phoenix.ChannelTest`."

  import Phoenix.ChannelTest

  alias ClaudetteRelay.Fixtures
  alias ClaudetteRelayWeb.{DeviceChannel, TeamChannel, UserChannel, UserSocket}

  @endpoint ClaudetteRelayWeb.Endpoint

  @doc "Connects as `dev` and joins `device:<id>`. Returns the channel socket."
  def join_device(dev, tokens) do
    socket = socket_for(dev, tokens)
    {:ok, _, channel} = subscribe_and_join(socket, DeviceChannel, "device:" <> dev.device_id, %{})
    channel
  end

  @doc "Connects as `dev` and joins `user:<account_id>`."
  def join_user(dev, tokens, payload \\ %{"app_version" => "0.31.0"}) do
    socket = socket_for(dev, tokens)

    {:ok, _, channel} =
      subscribe_and_join(socket, UserChannel, "user:" <> tokens.account_id, payload)

    channel
  end

  @doc "Connects as `dev` and joins `team:<team_id>`. Returns the join result."
  def join_team(dev, tokens, team_id, payload \\ %{}) do
    socket = socket_for(dev, tokens)
    subscribe_and_join(socket, TeamChannel, "team:" <> team_id, payload)
  end

  @doc "An authenticated socket for `dev`."
  def socket_for(dev, tokens) do
    {:ok, socket} =
      connect(UserSocket, Fixtures.socket_params(dev, tokens),
        connect_info: %{auth_token: tokens.access_token}
      )

    socket
  end
end
