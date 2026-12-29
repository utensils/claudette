import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { BASELINE_FEATURES, PHOTO_LIMITS } from "../../client";
import { DESKTOP_FEATURES } from "../../client/mockHost";

import { MACHINE, setup } from "../../test/harness";
import { forgetSessions, recallSession } from "../../chat/sessionSettings";
import { storingHost } from "../../test/storingHost";
import { admit, slugFrom, titleFrom } from "./photos";
import { NewTaskScreen, type NewTaskScreenProps } from "./NewTaskScreen";

function ui(overrides: Partial<NewTaskScreenProps> = {}) {
  return <NewTaskScreen machine={MACHINE} onCancel={vi.fn()} onPairAgain={vi.fn()} onStarted={vi.fn()} {...overrides} />;
}

const describe_ = async (text: string) => userEvent.type(await screen.findByRole("textbox", { name: "Description" }), text);
const start = () => screen.getByRole("button", { name: "Start" });
const file = (name: string, bytes: number, type = "image/png") => new File([new Uint8Array(bytes)], name, { type });
const fileInput = () => screen.getByLabelText("Add photos", { selector: "input" }) as HTMLInputElement;

describe("states", () => {
  it("says it is connecting while the host's features are unknown", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(ui());
    expect(await screen.findByRole("heading", { name: "Connecting" })).toBeInTheDocument();
  });

  it("shows a loading notice while the host has not answered", async () => {
    const { host, renderUi } = await setup();
    host.hold("load_initial_data");
    renderUi(ui());
    expect(await screen.findByText(/Asking .* for the latest/)).toBeInTheDocument();
  });

  it("asks for a desktop update when the host cannot chat", async () => {
    const { renderUi } = await setup({ features: BASELINE_FEATURES.filter((f) => f !== "chat") });
    renderUi(ui());
    expect(await screen.findByText("Update Claudette on your desktop")).toBeInTheDocument();
  });

  it.each(["viewer", "collaborator", "approver"])("tells a %s it needs the Operator role and loads nothing", async (role) => {
    const { host, renderUi } = await setup({ role });
    renderUi(ui());
    expect(await screen.findByText("Starting a task needs more access")).toBeInTheDocument();
    expect(host.rpcCalls("load_initial_data")).toHaveLength(0);
    expect(screen.queryByRole("button", { name: "Start" })).not.toBeInTheDocument();
  });

  it("shows the repository, the default model and plan first", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    expect(await screen.findByRole("button", { name: /Repository/ })).toHaveTextContent("seed-shop · main");
    expect(screen.getByRole("button", { name: /Model/ })).toHaveTextContent("Default model");
    expect(screen.getByRole("switch", { name: "Plan first" })).toHaveAttribute("aria-checked", "false");
  });

  it("says so when the host has no repositories", async () => {
    const { renderUi } = await setup({ configure: (h) => h.reply("load_initial_data", () => ({ repositories: [], workspaces: [], worktree_base_dir: "/tmp" })) });
    renderUi(ui());
    expect(await screen.findByText("No repositories")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Start" })).not.toBeInTheDocument();
  });

  it("shows the reason and a retry when the repositories do not load", async () => {
    let fail = true;
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("load_initial_data", () => {
          if (fail) throw "The host broke";
          return { repositories: [{ id: "r", name: "solo", path: "/tmp" }], workspaces: [], worktree_base_dir: "/tmp" };
        }),
    });
    renderUi(ui());
    expect(await screen.findByText("The host broke")).toBeInTheDocument();
    fail = false;
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("button", { name: /Repository/ })).toHaveTextContent("solo");
  });

  it("keeps the form offline and refetches the repositories after a reconnect", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByRole("button", { name: /Repository/ });
    await describe_("Do the thing");
    act(() => host.drop("saved-1"));
    expect(await screen.findByText(/Last updated/)).toBeInTheDocument();
    expect(start()).toBeDisabled();
    host.reply("load_initial_data", () => ({ repositories: [{ id: "r9", name: "brand-new", path: "/tmp" }], workspaces: [], worktree_base_dir: "/tmp" }));
    act(() => host.reconnect("saved-1"));
    expect(await screen.findByText("brand-new")).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Description" })).toHaveValue("Do the thing");
  });

  it("Cancel leaves", async () => {
    const onCancel = vi.fn();
    const { renderUi } = await setup();
    renderUi(ui({ onCancel }));
    await userEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    expect(onCancel).toHaveBeenCalledOnce();
  });
});

describe("validation", () => {
  it("will not start without a description", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await screen.findByRole("button", { name: /Repository/ });
    expect(start()).toBeDisabled();
    await describe_("   ");
    expect(start()).toBeDisabled();
    await describe_("Real words");
    expect(start()).toBeEnabled();
  });
});

describe("model and repository", () => {
  it("lists the curated Claude Code models and the host's other backends, and sends the choice", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await userEvent.click(await screen.findByRole("button", { name: /Model/ }));
    const list = within(screen.getByRole("dialog")).getByRole("list", { name: "Models" });
    expect(within(list).getByText("Opus 5.6 · Claude Code")).toBeInTheDocument();
    await userEvent.click(within(list).getByText("GPT-6.2 Sol · Codex"));
    expect(screen.getByRole("button", { name: /Model/ })).toHaveTextContent("GPT-6.2 Sol · Codex");
    await describe_("Add a picker");
    await userEvent.click(start());
    await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(1));
    expect(host.rpcCalls("send_chat_message")[0].params).toMatchObject({ backend_id: "codex", model: "gpt-6.2-sol" });
  });

  it("lists the models in the order the chat's model sheet lists them", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await userEvent.click(await screen.findByRole("button", { name: /Model/ }));
    const list = within(screen.getByRole("dialog")).getByRole("list", { name: "Models" });
    expect(within(list).getAllByRole("listitem").slice(1, 5).map((li) => li.textContent)).toEqual([
      "Opus 5.6 · Claude Code",
      "Sonnet 5.6 · Claude Code",
      "Haiku 5.5 · Claude Code",
      "Fable 5.2 · Claude Code",
    ]);
  });

  it("remembers the plan mode and model it started the session with, for the chat", async () => {
    forgetSessions();
    const onStarted = vi.fn();
    const { host, renderUi } = await setup();
    renderUi(ui({ onStarted }));
    await userEvent.click(await screen.findByRole("switch", { name: "Plan first" }));
    await userEvent.click(await screen.findByRole("button", { name: /Model/ }));
    await userEvent.click(within(screen.getByRole("dialog")).getByText("Haiku 5.5 · Claude Code"));
    await describe_("Go");
    await userEvent.click(start());
    await waitFor(() => expect(onStarted).toHaveBeenCalledOnce());
    const chatId = String(host.rpcCalls("send_chat_message")[0].params.chat_session_id);
    expect(recallSession(MACHINE.id, chatId)).toEqual({
      plan: true,
      model: { backend_id: "anthropic", model: "haiku", label: "Haiku 5.5 · Claude Code" },
    });
  });

  it("sends no model when the default is kept, and hides the picker on a host without a model list", async () => {
    const { host, renderUi } = await setup({ features: BASELINE_FEATURES.slice() });
    renderUi(ui());
    await screen.findByRole("button", { name: /Repository/ });
    expect(screen.queryByRole("button", { name: /Model/ })).not.toBeInTheDocument();
    await describe_("Go");
    await userEvent.click(start());
    await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(1));
    expect(host.rpcCalls("send_chat_message")[0].params).not.toHaveProperty("model");
    expect(host.rpcCalls("list_models")).toHaveLength(0);
  });

  it("starts in the chosen repository", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await userEvent.click(await screen.findByRole("button", { name: /Repository/ }));
    await userEvent.click(within(screen.getByRole("dialog")).getByText("claudette"));
    await describe_("Go");
    await userEvent.click(start());
    await waitFor(() => expect(host.rpcCalls("create_workspace")).toHaveLength(1));
    expect(host.rpcCalls("create_workspace")[0].params.repo_id).toBe("repo-2");
  });

  it("carries on with the default model when the model list fails", async () => {
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("list_models", () => {
          throw "no list";
        }),
    });
    renderUi(ui());
    expect(await screen.findByText(/no list/)).toBeInTheDocument();
    await describe_("Go");
    expect(start()).toBeEnabled();
  });
});

describe("start", () => {
  it("a second tap while the first is in flight does not create a second workspace", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await describe_("Add a refund reason picker");
    const held = host.hold("create_workspace");
    const button = start();
    act(() => {
      button.click();
      button.click();
    });
    await waitFor(() => expect(held).toHaveLength(1));
    expect(host.rpcCalls("create_workspace")).toHaveLength(1);
  });

  it("a second tap while the message is in flight does not send it twice", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await describe_("Add a refund reason picker");
    const held = host.hold("send_chat_message");
    const button = start();
    act(() => {
      button.click();
      button.click();
    });
    await waitFor(() => expect(held).toHaveLength(1));
    expect(host.rpcCalls("send_chat_message")).toHaveLength(1);
    expect(host.rpcCalls("create_workspace")).toHaveLength(1);
  });

  it("creates the workspace, sends the first message to its session once, and opens the chat", async () => {
    const onStarted = vi.fn();
    const { host, renderUi } = await setup();
    renderUi(ui({ onStarted }));
    await userEvent.click(await screen.findByRole("switch", { name: "Plan first" }));
    await describe_("Add a refund reason picker to the admin order page");
    await userEvent.click(start());
    await waitFor(() => expect(onStarted).toHaveBeenCalledOnce());
    expect(host.rpcCalls("create_workspace")).toHaveLength(1);
    expect(host.rpcCalls("create_workspace")[0].params).toEqual({ repo_id: "repo-1", name: "add-a-refund-reason-picker-to" });
    const sends = host.rpcCalls("send_chat_message");
    expect(sends).toHaveLength(1);
    expect(sends[0].params).toMatchObject({ content: "Add a refund reason picker to the admin order page", plan_mode: true });
    expect(String(sends[0].params.chat_session_id)).toMatch(/^chat-new-ws-/);
    expect(sends[0].params.message_id).toEqual(expect.any(String));
    expect(onStarted).toHaveBeenCalledWith({ chatSessionId: sends[0].params.chat_session_id, workspaceId: expect.stringMatching(/^ws-/), title: "Add a refund reason picker to" });
  });

  it("creates a chat when the host sends no default session", async () => {
    const { host, renderUi } = await setup({
      configure: (h) => h.reply("create_workspace", () => ({ workspace: { id: "ws-z", name: "Z", repository_id: "repo-1", branch_name: "z", status: "Active" }, default_session_id: null })),
    });
    renderUi(ui());
    await describe_("Go");
    await userEvent.click(await waitFor(() => start()));
    await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(1));
    expect(host.rpcCalls("create_chat_session")[0].params).toEqual({ workspace_id: "ws-z" });
    expect(host.rpcCalls("send_chat_message")[0].params.chat_session_id).toBe("chat-new");
  });

  it("creates nothing and says why when the workspace cannot be created, then creates it on the next try", async () => {
    let fail = true;
    const { host, renderUi } = await setup({
      configure: (h) =>
        h.reply("create_workspace", (p) => {
          if (fail) throw "The base branch is missing";
          return { workspace: { id: "ws-ok", name: String(p.name), repository_id: "repo-1", branch_name: "b", status: "Active" }, default_session_id: "chat-ok" };
        }),
    });
    const onStarted = vi.fn();
    renderUi(ui({ onStarted }));
    await describe_("Go");
    await userEvent.click(await waitFor(() => start()));
    expect(await screen.findByText("The base branch is missing")).toBeInTheDocument();
    expect(screen.getByText("Workspace not created")).toBeInTheDocument();
    expect(host.rpcCalls("send_chat_message")).toHaveLength(0);
    expect(screen.queryByText(/was created/)).not.toBeInTheDocument();
    fail = false;
    await userEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(onStarted).toHaveBeenCalledOnce());
  });

  it("keeps the workspace when the host refuses the message, and Send again uses a NEW message id", async () => {
    const onStarted = vi.fn();
    const store = storingHost(["host_error", "ok"]);
    const { host, renderUi } = await setup({ configure: (h) => h.reply("send_chat_message", store.handler) });
    renderUi(ui({ onStarted }));
    await describe_("Go");
    await userEvent.click(await waitFor(() => start()));
    expect(await screen.findByText("The agent could not start")).toBeInTheDocument();
    expect(screen.getByText("Message not sent")).toBeInTheDocument();
    expect(screen.getByText(/was created/)).toBeInTheDocument();
    expect(onStarted).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Send again" }));
    await waitFor(() => expect(onStarted).toHaveBeenCalledOnce());
    expect(host.rpcCalls("create_workspace")).toHaveLength(1);
    const [a, b] = host.rpcCalls("send_chat_message");
    expect(a.params.message_id).not.toBe(b.params.message_id);
  });

  it("a host error is never read as 'already sent', even if the host answers with the key error", async () => {
    const onStarted = vi.fn();
    let n = 0;
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("send_chat_message", () => {
          throw n++ === 0 ? "The agent could not start" : "UNIQUE constraint failed: chat_messages.id";
        }),
    });
    renderUi(ui({ onStarted }));
    await describe_("Go");
    await userEvent.click(await waitFor(() => start()));
    await screen.findByText("The agent could not start");
    await userEvent.click(screen.getByRole("button", { name: "Send again" }));
    expect(await screen.findByText("UNIQUE constraint failed: chat_messages.id")).toBeInTheDocument();
    expect(onStarted).not.toHaveBeenCalled();
  });

  it("after a lost reply, Send again repeats the id and the host's key error counts as sent", async () => {
    const onStarted = vi.fn();
    const store = storingHost(["lost_reply"]);
    const { host, renderUi } = await setup({ configure: (h) => h.reply("send_chat_message", store.handler) });
    renderUi(ui({ onStarted }));
    await describe_("Go");
    await userEvent.click(await waitFor(() => start()));
    await screen.findByText("The connection dropped");
    await userEvent.click(screen.getByRole("button", { name: "Send again" }));
    await waitFor(() => expect(onStarted).toHaveBeenCalledOnce());
    const [a, b] = host.rpcCalls("send_chat_message");
    expect(a.params.message_id).toBe(b.params.message_id);
  });

  it("really sends again when the unanswered first send was still running and then failed", async () => {
    const onStarted = vi.fn();
    // The host's answers in order: no reply; the first send still runs; it failed, so this one is stored.
    const answers: unknown[] = [
      { kind: "offline", connection_id: "saved-1", message: "The connection dropped" },
      "A send with this message_id is still in progress; retry in a moment",
    ];
    const stored: unknown[] = [];
    const { host, renderUi } = await setup({
      configure: (h) =>
        h.reply("send_chat_message", (p) => {
          if (answers.length > 0) throw answers.shift();
          stored.push(p.message_id);
          return { ok: true };
        }),
    });
    renderUi(ui({ onStarted }));
    await describe_("Go");
    await userEvent.click(await waitFor(() => start()));
    await screen.findByText("The connection dropped");
    await userEvent.click(screen.getByRole("button", { name: "Send again" }));
    await screen.findByText(/still in progress/);
    expect(onStarted).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Send again" }));
    await waitFor(() => expect(onStarted).toHaveBeenCalledOnce());
    const ids = host.rpcCalls("send_chat_message").map((c) => c.params.message_id);
    expect(ids).toEqual([ids[0], ids[0], ids[0]]);
    expect(stored).toEqual([ids[0]]);
  });

  it("does not take a refused id for a sent message", async () => {
    const onStarted = vi.fn();
    const answers: unknown[] = [
      { kind: "offline", connection_id: "saved-1", message: "The connection dropped" },
      "That message id is already in use",
    ];
    const { host, renderUi } = await setup({
      configure: (h) =>
        h.reply("send_chat_message", () => {
          if (answers.length > 0) throw answers.shift();
          return { ok: true };
        }),
    });
    renderUi(ui({ onStarted }));
    await describe_("Go");
    await userEvent.click(await waitFor(() => start()));
    await screen.findByText("The connection dropped");
    await userEvent.click(screen.getByRole("button", { name: "Send again" }));
    await screen.findByText("That message id is already in use");
    expect(onStarted).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Send again" }));
    await waitFor(() => expect(onStarted).toHaveBeenCalledOnce());
    const [a, b, c] = host.rpcCalls("send_chat_message").map((call) => call.params.message_id);
    expect(b).toBe(a);
    expect(c).not.toBe(a);
  });

  it("locks the repository once the workspace exists, and edited text is a new message", async () => {
    const store = storingHost(["lost_reply", "ok"]);
    const { host, renderUi } = await setup({ configure: (h) => h.reply("send_chat_message", store.handler) });
    renderUi(ui());
    await describe_("Go");
    await userEvent.click(await waitFor(() => start()));
    await screen.findByText("The connection dropped");
    expect(screen.queryByRole("button", { name: /^Repository/ })).not.toBeInTheDocument();
    await userEvent.type(screen.getByRole("textbox", { name: "Description" }), " now");
    await userEvent.click(screen.getByRole("button", { name: "Send again" }));
    await waitFor(() => expect(host.rpcCalls("send_chat_message")).toHaveLength(2));
    const [a, b] = host.rpcCalls("send_chat_message");
    expect(a.params.message_id).not.toBe(b.params.message_id);
    expect(host.rpcCalls("create_workspace")).toHaveLength(1);
  });

  it("offers to open the workspace after a failed send", async () => {
    const onStarted = vi.fn();
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("send_chat_message", () => {
          throw "nope";
        }),
    });
    renderUi(ui({ onStarted }));
    await describe_("Go");
    await userEvent.click(await waitFor(() => start()));
    await userEvent.click(await screen.findByRole("button", { name: "Open workspace" }));
    expect(onStarted).toHaveBeenCalledWith(expect.objectContaining({ workspaceId: expect.stringMatching(/^ws-/) }));
  });
});

describe("photos", () => {
  it("shows a small photo in KB, not 0 MB", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await userEvent.upload(await waitFor(() => fileInput()), [file("tiny.png", 2048)]);
    expect(await screen.findByText("2 KB")).toBeInTheDocument();
    expect(screen.queryByText(/^0(\.0+)? MB$/)).not.toBeInTheDocument();
  });

  it("attaches photos, lists them, removes one, and sends them with the first message once", async () => {
    const onStarted = vi.fn();
    const { host, renderUi } = await setup();
    renderUi(ui({ onStarted }));
    await describe_("Match this design");
    await userEvent.upload(fileInput(), [file("a.png", 10), file("b.jpg", 20, "image/jpeg")]);
    expect(await screen.findByText("a.png")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Remove b.jpg" }));
    expect(screen.queryByText("b.jpg")).not.toBeInTheDocument();
    await userEvent.click(start());
    await waitFor(() => expect(onStarted).toHaveBeenCalledOnce());
    expect(host.rpcCalls("send_chat_message")).toHaveLength(0);
    const sends = host.rpcCalls("send_chat_photos");
    expect(sends).toHaveLength(1);
    expect(sends[0].params.photos).toEqual([{ data_base64: expect.any(String) }]);
    expect(sends[0].params.message_id).toEqual(expect.any(String));
  });

  it("says photos are sent with their metadata, beside the Add control", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    expect(await screen.findByText("Photos are sent with their metadata, including location if the photo has it.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Add photos" })).toBeInTheDocument();
  });

  it("refuses a photo that is too large, a file that is not an image, and a fifth photo, with the reason", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await screen.findByRole("button", { name: "Add photos" });
    await userEvent.upload(fileInput(), [file("big.png", PHOTO_LIMITS.maxBytesPerPhoto + 1)]);
    expect(await screen.findByText("big.png is larger than 3.75 MB.")).toBeInTheDocument();
    await userEvent.setup({ applyAccept: false }).upload(fileInput(), [new File(["x"], "notes.pdf", { type: "application/pdf" })]);
    expect(await screen.findByText("notes.pdf is not a PNG, JPEG, GIF or WebP image.")).toBeInTheDocument();
    await userEvent.upload(fileInput(), [1, 2, 3, 4, 5].map((n) => file(`p${n}.png`, 5)));
    expect(await screen.findByText("Only 4 photos fit in one message.")).toBeInTheDocument();
    expect(screen.getByRole("list", { name: "Attached photos" }).children).toHaveLength(4);
    expect(screen.getByRole("button", { name: "Add photos" })).toBeDisabled();
  });

  it("is absent on a host that does not take photos", async () => {
    const { renderUi } = await setup({ features: DESKTOP_FEATURES.filter((f) => f !== "photo_attachments") });
    renderUi(ui());
    await screen.findByRole("button", { name: /Repository/ });
    expect(screen.queryByRole("button", { name: "Add photos" })).not.toBeInTheDocument();
  });

  it("the sheet in one failing send keeps the photos for the retry", async () => {
    let fail = true;
    const { host, renderUi } = await setup({
      configure: (h) =>
        h.reply("send_chat_photos", () => {
          if (fail) throw "too big for the relay";
          return { ok: true };
        }),
    });
    renderUi(ui());
    await describe_("Go");
    await userEvent.upload(fileInput(), [file("a.png", 10)]);
    await screen.findByText("a.png");
    await userEvent.click(start());
    expect(await screen.findByText("too big for the relay")).toBeInTheDocument();
    fail = false;
    await userEvent.click(screen.getByRole("button", { name: "Send again" }));
    await waitFor(() => expect(host.rpcCalls("send_chat_photos")).toHaveLength(2));
    expect(host.rpcCalls("send_chat_photos")[1].params.photos).toHaveLength(1);
  });
});

describe("helpers", () => {
  it("admits photos up to the host's limits and names what it refused", () => {
    const kept = [{ id: "1", name: "k", size: PHOTO_LIMITS.maxTotalBytes - 10, data: "" }];
    const { accepted, problems } = admit(kept, [file("fits.png", 5), file("over.png", 20)]);
    expect(accepted.map((f) => f.name)).toEqual(["fits.png"]);
    expect(problems).toEqual([{ kind: "total" }]);
  });

  it("derives a short workspace name from the description", () => {
    expect(titleFrom("  one two three four five six seven eight  ")).toBe("one two three four five six");
    expect(titleFrom("x".repeat(100)).length).toBeLessThanOrEqual(40);
    expect(titleFrom("   ")).toBe("");
    expect(slugFrom("Fix: the  login -- bug!")).toBe("fix-the-login-bug");
    expect(slugFrom("日本語")).toBe("new-task");
    expect(slugFrom("a".repeat(39) + " b c")).toMatch(/^[a-z0-9]([a-z0-9-]*[a-z0-9])?$/);
    expect(slugFrom("x".repeat(100)).length).toBe(40);
  });
});
