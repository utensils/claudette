// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanupUi, renderUi } from "../ui/test-render";
import { useAppStore } from "../../stores/useAppStore";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

import { MessageAuthorLabel } from "./MessageAuthorLabel";

const remoteWorkspace = { id: "w-remote", remote_connection_id: "conn" };

async function label(author: Parameters<typeof MessageAuthorLabel>[0]["author"], id = "m-1") {
  const view = await renderUi(
    <MessageAuthorLabel author={author} workspaceId="w-remote" messageId={id} />,
  );
  return view.container.textContent;
}

beforeEach(() => {
  useAppStore.setState({
    workspaces: [remoteWorkspace] as never,
    attributingConnections: {},
    sentHereMessageIds: {},
    relayStatus: null,
  });
});
afterEach(async () => {
  await cleanupUi();
});

describe("MessageAuthorLabel on a remote workspace", () => {
  it("shows this window's own prompt as You, not Host", async () => {
    useAppStore.setState({ attributingConnections: { conn: true } });
    useAppStore.getState().markSentHere("m-mine");
    expect(await label(null, "m-mine")).toBe("you_label");
  });

  it("keeps You for unattributed messages on an older host", async () => {
    expect(await label(null)).toBe("you_label");
  });

  it("shows Host once the host is known to record authors", async () => {
    useAppStore.setState({ attributingConnections: { conn: true } });
    expect(await label(null)).toBe("author_host");
  });

  it("marks a paired device as a device and shows unknown kinds as another device", async () => {
    expect(await label({ kind: "paired_device", device_name: "Host" })).toBe("Host author_device");
    await cleanupUi();
    expect(await label({ kind: "factory" } as never)).toBe("author_other");
  });
});
