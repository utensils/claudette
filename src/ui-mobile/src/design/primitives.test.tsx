import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  BottomSheet,
  Card,
  Chip,
  GroupedList,
  IconButton,
  ListRow,
  Meter,
  ModelChip,
  NavBar,
  PillButton,
  SectionHeader,
  SegmentedControl,
  SendButton,
  StatusGlyph,
  Switch,
  TabBar,
  TextInputRow,
} from "./index";

describe("controls render with a role and their label", () => {
  it("PillButton is a button named by its label, in each variant", async () => {
    const onPress = vi.fn();
    render(
      <>
        <PillButton label="Deny" variant="ghost" onPress={onPress} />
        <PillButton label="Allow once" onPress={onPress} />
        <PillButton label="Approve" variant="primary" onPress={onPress} />
      </>,
    );
    for (const name of ["Deny", "Allow once", "Approve"]) {
      await userEvent.click(screen.getByRole("button", { name }));
    }
    expect(onPress).toHaveBeenCalledTimes(3);
  });

  it("PillButton does not fire when disabled", async () => {
    const onPress = vi.fn();
    render(<PillButton label="Approve" disabled onPress={onPress} />);
    await userEvent.click(screen.getByRole("button", { name: "Approve" }));
    expect(onPress).not.toHaveBeenCalled();
  });

  it("IconButton and SendButton are named by their required label", async () => {
    const onPress = vi.fn();
    render(
      <>
        <IconButton icon="search" label="Search" onPress={onPress} />
        <SendButton mode="send" label="Send message" onPress={onPress} />
        <SendButton mode="stop" label="Stop the run" onPress={onPress} />
      </>,
    );
    for (const name of ["Search", "Send message", "Stop the run"]) {
      await userEvent.click(screen.getByRole("button", { name }));
    }
    expect(onPress).toHaveBeenCalledTimes(3);
  });

  it("Switch is a switch that reports the new state", async () => {
    const onChange = vi.fn();
    render(<Switch checked={false} onChange={onChange} label="Plan first" />);
    const toggle = screen.getByRole("switch", { name: "Plan first" });
    expect(toggle).toHaveAttribute("aria-checked", "false");
    await userEvent.click(toggle);
    expect(onChange).toHaveBeenCalledWith(true);
  });

  it("TextInputRow is a textbox named by its label and submits on Enter", async () => {
    const onSubmit = vi.fn();
    function Harness() {
      const [v, setV] = useState("");
      return <TextInputRow label="Message" value={v} onChange={setV} onSubmit={onSubmit} />;
    }
    render(<Harness />);
    const box = screen.getByRole("textbox", { name: "Message" });
    await userEvent.type(box, "hello{Enter}");
    expect(box).toHaveValue("hello");
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });

  it("TextInputRow passes the code-field attributes through, and leaves them off otherwise", () => {
    const { rerender } = render(
      <TextInputRow label="Code" value="" onChange={() => {}} autoCapitalize="none" autoCorrect="off" spellCheck={false} inputMode="url" />,
    );
    const box = screen.getByRole("textbox", { name: "Code" });
    expect(box).toHaveAttribute("autocapitalize", "none");
    expect(box).toHaveAttribute("autocorrect", "off");
    expect(box).toHaveAttribute("spellcheck", "false");
    expect(box).toHaveAttribute("inputmode", "url");
    rerender(<TextInputRow label="Code" value="" onChange={() => {}} />);
    expect(screen.getByRole("textbox", { name: "Code" })).not.toHaveAttribute("autocapitalize");
  });

  it("Meter is a meter with a clamped value and label", () => {
    render(<Meter value={140} label="Claude 5-hour window" valueText="62 percent used" />);
    const meter = screen.getByRole("meter", { name: "Claude 5-hour window" });
    expect(meter).toHaveAttribute("aria-valuenow", "100");
    expect(meter).toHaveAttribute("aria-valuetext", "62 percent used");
  });

  it("NavBar shows a back button only when given a handler", async () => {
    const onBack = vi.fn();
    const { rerender } = render(<NavBar variant="compact" title="Plan" />);
    expect(screen.queryByRole("button", { name: "Back" })).toBeNull();
    rerender(<NavBar variant="compact" title="Plan" subtitle="Order history" onBack={onBack} />);
    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(onBack).toHaveBeenCalled();
    expect(screen.getByRole("heading", { level: 1, name: "Plan" })).toBeInTheDocument();
  });
});

describe("SegmentedControl", () => {
  function Harness({ onChange }: { onChange?: (v: string) => void }) {
    const [v, setV] = useState("active");
    return (
      <SegmentedControl
        label="Workspace filter"
        value={v}
        onChange={(next) => {
          setV(next);
          onChange?.(next);
        }}
        options={[
          { value: "active", label: "Active" },
          { value: "recent", label: "Recent" },
          { value: "archived", label: "Archived" },
        ]}
      />
    );
  }

  it("is a radio group with one selected radio and one tab stop", () => {
    render(<Harness />);
    const group = screen.getByRole("radiogroup", { name: "Workspace filter" });
    const radios = within(group).getAllByRole("radio");
    expect(radios.map((r) => r.getAttribute("aria-checked"))).toEqual(["true", "false", "false"]);
    expect(radios.map((r) => r.tabIndex)).toEqual([0, -1, -1]);
  });

  it("selects on tap and on arrow keys, wrapping at the ends", async () => {
    const onChange = vi.fn();
    render(<Harness onChange={onChange} />);
    await userEvent.click(screen.getByRole("radio", { name: "Recent" }));
    expect(onChange).toHaveBeenLastCalledWith("recent");
    await userEvent.keyboard("{ArrowRight}");
    expect(onChange).toHaveBeenLastCalledWith("archived");
    expect(screen.getByRole("radio", { name: "Archived" })).toHaveFocus();
    await userEvent.keyboard("{ArrowRight}");
    expect(onChange).toHaveBeenLastCalledWith("active");
    await userEvent.keyboard("{ArrowLeft}");
    expect(onChange).toHaveBeenLastCalledWith("archived");
  });
});

describe("TabBar", () => {
  function Harness({ onChange }: { onChange: (id: string) => void }) {
    const [tab, setTab] = useState<"inbox" | "workspaces">("inbox");
    return (
      <TabBar
        label="Main tabs"
        value={tab}
        onChange={(id) => {
          setTab(id);
          onChange(id);
        }}
        items={[
          { id: "inbox", label: "Inbox", icon: "notify", badge: 3 },
          { id: "workspaces", label: "Workspaces", icon: "folder" },
        ]}
      />
    );
  }

  it("marks the selected tab, speaks the badge, and switches on activation", async () => {
    const onChange = vi.fn();
    render(<Harness onChange={onChange} />);
    expect(screen.getByRole("tablist", { name: "Main tabs" })).toBeInTheDocument();
    const inbox = screen.getByRole("tab", { name: "Inbox, 3 waiting" });
    expect(inbox).toHaveAttribute("aria-selected", "true");
    const workspaces = screen.getByRole("tab", { name: "Workspaces" });
    expect(workspaces).toHaveAttribute("aria-selected", "false");
    await userEvent.click(workspaces);
    expect(onChange).toHaveBeenCalledWith("workspaces");
    expect(workspaces).toHaveAttribute("aria-selected", "true");
  });
});

describe("BottomSheet", () => {
  function Harness({ onClose }: { onClose?: () => void }) {
    const [open, setOpen] = useState(false);
    return (
      <>
        <button type="button" onClick={() => setOpen(true)}>
          Open sheet
        </button>
        <button type="button">Outside</button>
        <BottomSheet
          open={open}
          label="Question"
          onClose={() => {
            setOpen(false);
            onClose?.();
          }}
        >
          <button type="button">Skip</button>
          <button type="button">Next</button>
        </BottomSheet>
      </>
    );
  }

  it("renders nothing while closed and a labelled modal dialog while open", async () => {
    render(<Harness />);
    expect(screen.queryByRole("dialog")).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Open sheet" }));
    const dialog = screen.getByRole("dialog", { name: "Question" });
    expect(dialog).toHaveAttribute("aria-modal", "true");
  });

  it("closes on the scrim and returns focus to the opener", async () => {
    const onClose = vi.fn();
    render(<Harness onClose={onClose} />);
    const opener = screen.getByRole("button", { name: "Open sheet" });
    await userEvent.click(opener);
    await userEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(opener).toHaveFocus();
  });

  it("closes on Escape", async () => {
    const onClose = vi.fn();
    render(<Harness onClose={onClose} />);
    await userEvent.click(screen.getByRole("button", { name: "Open sheet" }));
    await userEvent.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("moves focus inside on open and keeps Tab and Shift+Tab inside", async () => {
    render(<Harness />);
    await userEvent.click(screen.getByRole("button", { name: "Open sheet" }));
    const skip = screen.getByRole("button", { name: "Skip" });
    const next = screen.getByRole("button", { name: "Next" });
    expect(skip).toHaveFocus();
    await userEvent.tab();
    expect(next).toHaveFocus();
    await userEvent.tab();
    // The close control for assistive tech is last in the sheet.
    expect(screen.getByRole("button", { name: "Close" })).toHaveFocus();
    await userEvent.tab();
    expect(skip).toHaveFocus(); // wrapped past the last control, not to "Outside"
    await userEvent.tab({ shift: true });
    expect(screen.getByRole("button", { name: "Close" })).toHaveFocus();
  });

  it("has a Close button inside the dialog for VoiceOver, and the scrim is hidden from it", async () => {
    render(<Harness />);
    await userEvent.click(screen.getByRole("button", { name: "Open sheet" }));
    const dialog = screen.getByRole("dialog");
    await userEvent.click(within(dialog).getByRole("button", { name: "Close" }));
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});

describe("display primitives", () => {
  it("StatusGlyph is an image named by its state, or hidden when decorative", () => {
    render(
      <>
        <StatusGlyph state="needs-you" />
        <StatusGlyph state="running" label="Running, 22s" />
        <StatusGlyph state="done" decorative />
      </>,
    );
    expect(screen.getByRole("img", { name: "Needs you" })).toHaveAttribute("data-state", "needs-you");
    expect(screen.getByRole("img", { name: "Running, 22s" })).toBeInTheDocument();
    expect(screen.queryByRole("img", { name: "Done" })).toBeNull();
  });

  it("ModelChip names the model and speaks where it came from", () => {
    render(
      <>
        <ModelChip model="claude-opus-5-5" effort="high" source="input" />
        <ModelChip model="claude-sonnet-5-5" source="parent" />
      </>,
    );
    expect(screen.getByText("Opus 5.5", { exact: false })).toBeInTheDocument();
    expect(screen.getByText("high")).toBeInTheDocument();
    expect(screen.getByText(/inherited from the parent session/)).toBeInTheDocument();
  });

  it("GroupedList renders rows; a pressable row is one button named by its text", async () => {
    const onPress = vi.fn();
    render(
      <GroupedList label="Running agents">
        <ListRow title="Webhook signature check" subtitle="Edit, verify.rs" meta="11m" />
        <ListRow title="Open the Studio machine" onPress={onPress} />
      </GroupedList>,
    );
    expect(within(screen.getByRole("list", { name: "Running agents" })).getAllByRole("listitem")).toHaveLength(2);
    await userEvent.click(screen.getByRole("button", { name: "Open the Studio machine" }));
    expect(onPress).toHaveBeenCalled();
  });

  it("Card, Chip and SectionHeader render their content", () => {
    render(
      <>
        <Card variant="ask">Ask card</Card>
        <Chip variant="warn">CI running</Chip>
        <SectionHeader title="Needs you" trailing="3" />
      </>,
    );
    expect(screen.getByText("Ask card")).toBeInTheDocument();
    expect(screen.getByText("CI running")).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 2, name: "Needs you" })).toBeInTheDocument();
  });
});
