import { act, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { FEATURE } from "./capabilities";
import { MobileClient } from "./client";
import { MobileClientProvider, useCan, useConnectionStatus, useInbox } from "./hooks";
import { MockHost, wireQuestion } from "./mockHost";

function Probe({ id }: { id: string }) {
  const status = useConnectionStatus(id);
  const canApprove = useCan(id, FEATURE.planApproval, "submit_plan_approval");
  const inbox = useInbox(id);
  return (
    <p data-testid="probe">
      {`${status?.state ?? "none"} ${canApprove ? "can" : "cannot"} ${inbox.needsYou.length}`}
    </p>
  );
}

describe("hooks", () => {
  it("re-render as the connection, capabilities and Inbox change", async () => {
    const host = new MockHost();
    host.setInbox({ needs_you: [wireQuestion()], running: [] });
    const client = new MobileClient({ transport: host, foreground: host.foreground });
    await client.start();
    render(
      <MobileClientProvider client={client}>
        <Probe id="c1" />
      </MobileClientProvider>,
    );
    expect(screen.getByTestId("probe")).toHaveTextContent("none cannot 0");
    await act(async () => {
      await client.connect("c1");
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(screen.getByTestId("probe")).toHaveTextContent("connected can 1");
    act(() => host.drop("c1"));
    expect(screen.getByTestId("probe")).toHaveTextContent("reconnecting can 1");
  });
});
