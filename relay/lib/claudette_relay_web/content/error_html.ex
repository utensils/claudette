defmodule ClaudetteRelayWeb.Content.ErrorHTML do
  @moduledoc """
  What the content host answers if a request crashes: a fixed page with no
  request data. Rendering is not logged (`render_errors: [log: false]`).
  """

  def render(template, _assigns) do
    status = template |> String.split(".") |> hd()
    "<!DOCTYPE html><title>#{status}</title><p>Something went wrong.</p>"
  end
end
