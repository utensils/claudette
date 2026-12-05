// @vitest-environment happy-dom

import { afterEach, describe, expect, it, vi } from "vitest";
import { useState } from "react";
import { MenuItem, MenuSection, MenuSurface, useMenuKeyboard } from "./Menu";
import styles from "./Menu.module.css";
import surfaceStyles from "./Surface.module.css";
import { actUi, cleanupUi, renderUi } from "./test-render";

afterEach(cleanupUi);

function key(target: Element, k: string) {
  target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true }));
}

async function renderMenu(onSelect = vi.fn()) {
  const r = await renderUi(
    <MenuSurface aria-label="New chat with">
      <MenuSection title="Agents">
        <MenuItem icon={<svg />} description="Default agent" shortcut="⌘N" onSelect={onSelect}>
          Claude Code
        </MenuItem>
        <MenuItem disabled>Codex</MenuItem>
      </MenuSection>
      <MenuSection title="Open in">
        <MenuItem tone="destructive">Delete workspace</MenuItem>
      </MenuSection>
    </MenuSurface>,
  );
  return { ...r, onSelect };
}

describe("Menu primitives", () => {
  it("exposes menu / group / menuitem roles on an overlay surface", async () => {
    const { container } = await renderMenu();
    const menu = container.querySelector('[role="menu"]')!;
    expect(menu.getAttribute("aria-label")).toBe("New chat with");
    expect(menu.classList.contains(surfaceStyles.overlay)).toBe(true);
    expect(menu.classList.contains(surfaceStyles.shadowMd)).toBe(true);
    const groups = Array.from(menu.querySelectorAll('[role="group"]'));
    expect(groups.map((g) => g.getAttribute("aria-label"))).toEqual(["Agents", "Open in"]);
    const items = Array.from(menu.querySelectorAll('[role="menuitem"]'));
    expect(items).toHaveLength(3);
    expect(items.every((i) => i.getAttribute("tabindex") === "-1")).toBe(true);
  });

  it("renders icon, description and shortcut slots, and the destructive tone", async () => {
    const { container } = await renderMenu();
    const [first, disabled, destructive] = Array.from(container.querySelectorAll('[role="menuitem"]'));
    expect(first.querySelector(`.${styles.label}`)!.textContent).toBe("Claude Code");
    expect(first.querySelector(`.${styles.description}`)!.textContent).toBe("Default agent");
    expect(first.querySelector(`.${styles.shortcut}`)!.textContent).toBe("⌘N");
    expect(first.querySelector(`.${styles.icon}`)!.getAttribute("aria-hidden")).toBe("true");
    expect(disabled.getAttribute("aria-disabled")).toBe("true");
    expect(destructive.classList.contains(styles.destructive)).toBe(true);
  });

  it("calls onSelect on click", async () => {
    const { container, onSelect } = await renderMenu();
    await actUi(() => (container.querySelector('[role="menuitem"]') as HTMLElement).click());
    expect(onSelect).toHaveBeenCalledTimes(1);
  });

  it("moves focus with arrow keys, skipping disabled items and wrapping", async () => {
    const { container } = await renderMenu();
    const menu = container.querySelector('[role="menu"]')!;
    const items = Array.from(menu.querySelectorAll<HTMLElement>('[role="menuitem"]'));
    await actUi(() => key(menu, "ArrowDown"));
    expect(document.activeElement).toBe(items[0]);
    await actUi(() => key(items[0], "ArrowDown"));
    expect(document.activeElement).toBe(items[2]);
    await actUi(() => key(items[2], "ArrowDown"));
    expect(document.activeElement).toBe(items[0]);
    await actUi(() => key(items[0], "End"));
    expect(document.activeElement).toBe(items[2]);
    await actUi(() => key(items[2], "ArrowRight"));
    expect(document.activeElement).toBe(items[2]);
  });

  it("is not auto-focused unless focusOnOpen is set", async () => {
    const { container } = await renderMenu();
    expect(container.contains(document.activeElement)).toBe(false);
  });
});

describe("menu open / close keyboard", () => {
  function Harness({ useSurface }: { useSurface: boolean }) {
    const [open, setOpen] = useState(false);
    return (
      <div>
        <button type="button" data-testid="opener" onClick={() => setOpen(true)}>
          New chat
        </button>
        {open && (useSurface ? (
          <MenuSurface aria-label="New chat with" focusOnOpen onClose={() => setOpen(false)}>
            <MenuItem disabled>Codex</MenuItem>
            <MenuItem>Claude Code</MenuItem>
          </MenuSurface>
        ) : (
          <HookMenu onClose={() => setOpen(false)} />
        ))}
      </div>
    );
  }
  function HookMenu({ onClose }: { onClose: () => void }) {
    const { ref, onKeyDown } = useMenuKeyboard<HTMLDivElement>({ onClose });
    return (
      <div role="menu" ref={ref} onKeyDown={onKeyDown}>
        <MenuItem disabled>Codex</MenuItem>
        <MenuItem>Claude Code</MenuItem>
      </div>
    );
  }

  it.each([["MenuSurface", true], ["useMenuKeyboard", false]] as const)(
    "%s focuses the first enabled item, closes on Escape and restores focus",
    async (_name, useSurface) => {
      const { container } = await renderUi(<Harness useSurface={useSurface} />);
      const opener = container.querySelector<HTMLButtonElement>('[data-testid="opener"]')!;
      opener.focus();
      await actUi(() => opener.click());
      const items = Array.from(container.querySelectorAll<HTMLElement>('[role="menuitem"]'));
      expect(document.activeElement).toBe(items[1]);
      await actUi(() => key(items[1], "Escape"));
      expect(container.querySelector('[role="menu"]')).toBeNull();
      expect(document.activeElement).toBe(opener);
    },
  );
});
