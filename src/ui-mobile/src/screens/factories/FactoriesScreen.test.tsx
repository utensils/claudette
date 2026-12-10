import { screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { BASELINE_FEATURES, FACTORIES_FEATURE } from "../../client";
import { MACHINE, setup } from "../../test/harness";
import { FactoriesScreen } from "./FactoriesScreen";

const ui = () => <FactoriesScreen machine={MACHINE} onPairAgain={vi.fn()} />;

describe("Factories", () => {
  it("says it is connecting while the host's features are unknown", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(ui());
    expect(await screen.findByRole("heading", { name: "Connecting" })).toBeInTheDocument();
  });

  it("asks for a desktop update when the host does not advertise factories", async () => {
    const { renderUi } = await setup({ features: BASELINE_FEATURES.slice() });
    renderUi(ui());
    expect(await screen.findByText("Update Claudette on your desktop")).toBeInTheDocument();
  });

  it("says the phone cannot read factories yet on a host that advertises them, and calls no factory method", async () => {
    const { host, renderUi } = await setup({ features: [...BASELINE_FEATURES, FACTORIES_FEATURE] });
    renderUi(ui());
    expect(await screen.findByText("Factories are not on this phone yet")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /pause|create|edit|approve/i })).not.toBeInTheDocument();
    expect(host.rpcCalls().filter((c) => c.method.startsWith("factory_"))).toHaveLength(0);
  });
});
