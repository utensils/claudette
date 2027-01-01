import { act, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MOCK_SAVED } from "../client/mockHost";
import { setScannerLoader, type ScannerLoader } from "../services/scanner";
import { setup } from "../test/harness";
import { PairScreen } from "./PairScreen";

type Mod = Awaited<ReturnType<ScannerLoader>>;
const plugin = (over: Partial<Mod> = {}): Mod => ({
  scan: vi.fn(async () => ({ content: "claudette://192.168.1.20:7683/token" })),
  cancel: vi.fn(async () => undefined),
  checkPermissions: vi.fn(async () => "granted" as const),
  requestPermissions: vi.fn(async () => "granted" as const),
  openAppSettings: vi.fn(async () => undefined),
  Format: { QRCode: "QR_CODE" },
  ...over,
});

afterEach(() => setScannerLoader(null));

const ui = (props: Partial<Parameters<typeof PairScreen>[0]> = {}) => (
  <PairScreen onOpen={vi.fn()} onOpenRelay={vi.fn()} {...props} />
);

describe("PairScreen", () => {
  it("shows saved machines with live counts, or last seen when unreachable", async () => {
    const { host, renderUi } = await setup({ connect: false });
    host.setSaved([...MOCK_SAVED, { ...MOCK_SAVED[0], id: "saved-2", name: "MacBook" }]);
    host.setState("saved-2", { state: "offline", since: Date.now() - 3 * 3_600_000, attempt: 2, next_retry_at: Date.now() }, Date.now() - 3 * 3_600_000);
    renderUi(ui());
    expect(await screen.findByText("2 running · 3 need you")).toBeInTheDocument();
    expect(screen.getByText("Asleep · last seen 3 hours ago")).toBeInTheDocument();
  });

  it("opens a saved machine", async () => {
    const onOpen = vi.fn();
    const { renderUi } = await setup({ connect: false });
    renderUi(ui({ onOpen }));
    await userEvent.click(await screen.findByRole("button", { name: /Studio/ }));
    expect(onOpen).toHaveBeenCalledWith({ id: "saved-1", name: "Studio" });
  });

  it("tells the user where the pairing code is on the desktop: Share this machine in the sidebar", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(ui());
    expect(await screen.findByText("On your computer, tap the share icon at the bottom of the sidebar (Share this machine) and show the pairing code.")).toBeInTheDocument();
    expect(screen.queryByText(/Settings › Remote/)).not.toBeInTheDocument();
  });

  it("scans first: a scanned pairing code pairs and opens the new machine", async () => {
    setScannerLoader(async () => plugin());
    const onOpen = vi.fn();
    const { host, renderUi } = await setup({ connect: false });
    renderUi(ui({ onOpen }));
    const scan = await screen.findByRole("button", { name: "Scan QR code" });
    await waitFor(() => expect(scan).toBeEnabled());
    await userEvent.click(scan);
    await waitFor(() => expect(onOpen).toHaveBeenCalled());
    expect(host.calls.find((c) => c.command === "pair_with_connection_string")?.args).toEqual({
      connectionString: "claudette://192.168.1.20:7683/token",
    });
    expect(onOpen.mock.calls[0][0].name).toBe("Paired desktop");
  });

  it("sends a scanned relay enrolment link to the relay screen instead of pairing", async () => {
    setScannerLoader(async () => plugin({ scan: vi.fn(async () => ({ content: "https://relay.example/enrol/abc" })) }));
    const onOpenRelay = vi.fn();
    const { host, renderUi } = await setup({ connect: false });
    renderUi(ui({ onOpenRelay }));
    const scan = await screen.findByRole("button", { name: "Scan QR code" });
    await waitFor(() => expect(scan).toBeEnabled());
    await userEvent.click(scan);
    await waitFor(() => expect(onOpenRelay).toHaveBeenCalledWith("https://relay.example/enrol/abc"));
    expect(host.calls.some((c) => c.command === "pair_with_connection_string")).toBe(false);
  });

  it("explains a refused camera and offers Settings", async () => {
    const mod = plugin({ checkPermissions: vi.fn(async () => "denied" as const) });
    setScannerLoader(async () => mod);
    const { renderUi } = await setup({ connect: false });
    renderUi(ui());
    const scan = await screen.findByRole("button", { name: "Scan QR code" });
    await waitFor(() => expect(scan).toBeEnabled());
    await userEvent.click(scan);
    expect(await screen.findByText(/cannot use the camera/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Open Settings" }));
    expect(mod.openAppSettings).toHaveBeenCalled();
  });

  it("keeps the code field as the way in when scanning is not available", async () => {
    setScannerLoader(async () => {
      throw new Error("no plugin");
    });
    const onOpen = vi.fn();
    const { renderUi } = await setup({ connect: false });
    renderUi(ui({ onOpen }));
    expect(await screen.findByText(/Scanning needs the phone app/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Scan QR code" })).toBeDisabled();
    await userEvent.click(screen.getByRole("button", { name: "Enter a code instead" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Pairing code" }), "claudette://10.0.0.2:7683/x");
    await userEvent.click(screen.getByRole("button", { name: "Pair" }));
    await waitFor(() => expect(onOpen).toHaveBeenCalled());
  });

  it("keeps iOS from capitalising or correcting the code: claudette:// must stay lower case", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(ui());
    await userEvent.click(await screen.findByRole("button", { name: "Enter a code instead" }));
    const field = screen.getByRole("textbox", { name: "Pairing code" });
    expect(field).toHaveAttribute("autocapitalize", "none");
    expect(field).toHaveAttribute("autocorrect", "off");
    expect(field).toHaveAttribute("spellcheck", "false");
    expect(field).toHaveAttribute("inputmode", "url");
  });

  it("orders camera, saved machines, then the code link, with Relay below it", async () => {
    const { host, renderUi } = await setup({ connect: false });
    host.relay = { ...(host.relay as object), supported: true };
    renderUi(ui());
    const scan = await screen.findByRole("button", { name: "Scan QR code" });
    const saved = await screen.findByRole("heading", { name: "Saved machines" });
    const code = screen.getByRole("button", { name: "Enter a code instead" });
    const relay = await screen.findByRole("heading", { name: "Relay" });
    const before = (a: Element, b: Element) => !!(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
    expect(before(scan, saved)).toBe(true);
    expect(before(saved, code)).toBe(true);
    expect(before(code, relay)).toBe(true);
  });

  it("offers a way back when the saved sign-ins are lost: clear them, then pair", async () => {
    const { host, renderUi } = await setup({ connect: false });
    host.secretStorage = { state: "lost", machines: ["Studio"], relay_url: "https://relay.example" };
    renderUi(ui());
    expect(await screen.findByRole("heading", { name: "Your saved sign-ins can't be read" })).toBeInTheDocument();
    expect(screen.getByText("Pair again with: Studio")).toBeInTheDocument();
    expect(screen.getByText(/relay account at https:\/\/relay\.example/)).toBeInTheDocument();
    // Pairing would spend the code's one use and then fail to save.
    expect(screen.queryByRole("button", { name: "Scan QR code" })).not.toBeInTheDocument();

    const start = screen.getByRole("button", { name: "Clear and start again" });
    await userEvent.click(start);
    expect(host.calls.some((c) => c.command === "secret_storage_reset")).toBe(false);
    // Nothing is left to protect, so clearing stays the prominent button.
    const clear = await screen.findByRole("button", { name: "Clear" });
    expect(clear.className).toBe(start.className);
    expect(screen.getByRole("button", { name: "Cancel" }).className).not.toBe(clear.className);
    await userEvent.click(clear);
    expect(await screen.findByRole("button", { name: "Scan QR code" })).toBeInTheDocument();
    const resets = host.calls.filter((c) => c.command === "secret_storage_reset");
    expect(resets.map((c) => c.args)).toEqual([{ maybeReadable: false }]);
    await waitFor(() => expect(screen.queryByRole("button", { name: /Studio/ })).not.toBeInTheDocument());
  });

  it("says why the saved sign-ins could not be cleared", async () => {
    const { host, renderUi } = await setup({ connect: false });
    host.secretStorage = { state: "lost", machines: [], relay_url: null };
    host.secretStorageResetError = "unfinished";
    renderUi(ui());
    await userEvent.click(await screen.findByRole("button", { name: "Clear and start again" }));
    await userEvent.click(await screen.findByRole("button", { name: "Clear" }));
    expect(await screen.findByText(/Clear again to finish/)).toBeInTheDocument();
  });

  it("offers another try first, and clearing only after a warning, when the sign-ins may be recoverable", async () => {
    const { host, renderUi } = await setup({ connect: false });
    host.secretStorage = { state: "unavailable", reason: "reopen" };
    renderUi(ui());
    expect(await screen.findByText(/Close Claudette and open it again.*restart the phone/)).toBeInTheDocument();
    const [retry, clear] = ["Try again", "Clear and start again"].map((name) => screen.getByRole("button", { name }));
    expect(retry.compareDocumentPosition(clear) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(clear.className).not.toBe(retry.className);

    await userEvent.click(clear);
    expect(await screen.findByText(/might still be recoverable.*deletes them for good/)).toBeInTheDocument();
    expect(host.calls.some((c) => c.command === "secret_storage_reset")).toBe(false);
    // Cancel is the prominent one, as "Try again" was.
    expect(screen.getByRole("button", { name: "Cancel" }).className).toBe(retry.className);
    expect(screen.getByRole("button", { name: "Clear" }).className).toBe(clear.className);
    await userEvent.click(screen.getByRole("button", { name: "Clear" }));
    expect(await screen.findByRole("button", { name: "Scan QR code" })).toBeInTheDocument();
    const resets = host.calls.filter((c) => c.command === "secret_storage_reset");
    expect(resets.map((c) => c.args)).toEqual([{ maybeReadable: true }]);
  });

  it("goes back to the machines when another try reads the store", async () => {
    const { host, renderUi } = await setup({ connect: false });
    host.secretStorage = { state: "unavailable", reason: "no_answer" };
    renderUi(ui());
    const retry = await screen.findByRole("button", { name: "Try again" });
    host.secretStorage = { state: "ready" };
    await userEvent.click(retry);
    expect(await screen.findByRole("button", { name: /Studio/ })).toBeInTheDocument();
  });

  it("keeps the notice when asking about the store fails", async () => {
    const { host, renderUi } = await setup({ connect: false });
    host.secretStorage = { state: "lost", machines: ["Studio"], relay_url: null };
    host.secretStorageResetError = "not_deleted";
    renderUi(ui());
    await userEvent.click(await screen.findByRole("button", { name: "Clear and start again" }));
    host.secretStorageStatusError = "storage task failed";
    await userEvent.click(await screen.findByRole("button", { name: "Clear" }));
    expect(await screen.findByText(/Restart the phone, then try again/)).toBeInTheDocument();
    expect(screen.getByText("Pair again with: Studio")).toBeInTheDocument();
  });

  it("shows a problem, not the machines, when the first look at the store fails", async () => {
    const { host, renderUi } = await setup({ connect: false });
    host.secretStorageStatusError = "storage task failed";
    renderUi(ui());
    expect(await screen.findByRole("heading", { name: "Secure storage didn't open" })).toBeInTheDocument();
  });

  it("shows why a code was refused", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(ui());
    await userEvent.click(await screen.findByRole("button", { name: "Enter a code instead" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Pairing code" }), "nonsense");
    await userEvent.click(screen.getByRole("button", { name: "Pair" }));
    expect(await screen.findByText("That is not a Claudette pairing code.")).toBeInTheDocument();
  });

  it("forgets a saved machine from the manage sheet", async () => {
    const { host, renderUi } = await setup({ connect: false });
    renderUi(ui());
    await screen.findByRole("button", { name: /Studio/ });
    await userEvent.click(screen.getByRole("button", { name: "Manage saved machines" }));
    await userEvent.click(await screen.findByRole("button", { name: "Forget Studio" }));
    await waitFor(() => expect(host.calls.some((c) => c.command === "forget_connection")).toBe(true));
    await act(async () => undefined);
    expect(screen.queryByRole("button", { name: /Studio/ })).not.toBeInTheDocument();
  });
});
