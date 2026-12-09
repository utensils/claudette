import React from "react";
import ReactDOM from "react-dom/client";
import { App } from "./App";
import { MobileClientProvider } from "./client";
import "./design/theme.css";
import "./i18n";

const root = ReactDOM.createRoot(document.getElementById("root") as HTMLElement);

async function boot() {
  // `?mock=desktop` runs the app against the mock host in a plain browser, for
  // screen work and screenshots. Dev builds only: the branch is dead code in a
  // production build, so the mock host never ships.
  if (import.meta.env.DEV) {
    const params = new URLSearchParams(window.location.search);
    if (params.has("mock")) {
      const { createDevClient } = await import("./dev/devClient");
      const { startRoute } = await import("./dev/startRoute");
      const client = await createDevClient(params);
      root.render(
        <React.StrictMode>
          <MobileClientProvider client={client}>
            <App initial={startRoute(params.get("route"))} />
          </MobileClientProvider>
        </React.StrictMode>,
      );
      return;
    }
  }
  root.render(
    <React.StrictMode>
      <App />
    </React.StrictMode>,
  );
}

void boot();
