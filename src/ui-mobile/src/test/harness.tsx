import type { ReactElement } from "react";
import { render } from "@testing-library/react";
import { MobileClient, MobileClientProvider } from "../client";
import { MOCK_SAVED, type MockHost } from "../client/mockHost";
import { fixtureHost, type FixtureOptions } from "../dev/fixtures";

/** A client over the fixture host, connected as the saved machine `saved-1` ("Studio"). */
export async function setup(options: FixtureOptions & { connect?: boolean; configure?: (host: MockHost) => void } = {}) {
  const host = fixtureHost(options);
  host.setSaved(MOCK_SAVED);
  options.configure?.(host);
  const client = new MobileClient({ transport: host, foreground: host.foreground, changeDebounceMs: 0 });
  await client.start();
  if (options.connect !== false) await client.connect("saved-1");
  const view = (ui: ReactElement) => <MobileClientProvider client={client}>{ui}</MobileClientProvider>;
  return {
    host,
    client,
    renderUi: (ui: ReactElement) => {
      const result = render(view(ui));
      return { ...result, rerenderUi: (next: ReactElement) => result.rerender(view(next)) };
    },
  };
}

export const MACHINE = { id: "saved-1", name: "Studio" };
