// @vitest-environment happy-dom

import { afterEach, describe, expect, it, vi } from "vitest";
import { Button, type ButtonVariant } from "./Button";
import styles from "./Button.module.css";
import { actUi, cleanupUi, renderUi } from "./test-render";

afterEach(cleanupUi);

describe("Button", () => {
  it("defaults to a secondary md button of type=button", async () => {
    const { container } = await renderUi(<Button>Save</Button>);
    const b = container.querySelector("button")!;
    expect(b.type).toBe("button");
    expect(b.classList.contains(styles.button)).toBe(true);
    expect(b.classList.contains(styles.secondary)).toBe(true);
    expect(b.classList.contains(styles.md)).toBe(true);
    expect(b.textContent).toBe("Save");
  });

  it.each<ButtonVariant>(["primary", "secondary", "ghost", "destructive"])(
    "maps variant %s to its class",
    async (variant) => {
      const { container } = await renderUi(<Button variant={variant}>Go</Button>);
      const b = container.querySelector("button")!;
      expect(b.classList.contains(styles[variant])).toBe(true);
      expect(b.getAttribute("data-variant")).toBe(variant);
    },
  );

  it("supports sm size, a leading icon, extra classes and native props", async () => {
    const onClick = vi.fn();
    const { container } = await renderUi(
      <Button size="sm" icon={<svg data-testid="icon" />} className="extra" type="submit" onClick={onClick} aria-label="Start">
        Start agent
      </Button>,
    );
    const b = container.querySelector("button")!;
    expect(b.classList.contains(styles.sm)).toBe(true);
    expect(b.classList.contains("extra")).toBe(true);
    expect(b.type).toBe("submit");
    expect(b.getAttribute("aria-label")).toBe("Start");
    const icon = b.querySelector(`.${styles.icon}`)!;
    expect(icon.getAttribute("aria-hidden")).toBe("true");
    expect(icon.querySelector('[data-testid="icon"]')).not.toBeNull();
    await actUi(() => b.click());
    expect(onClick).toHaveBeenCalledTimes(1);
  });

  it("does not fire onClick when disabled", async () => {
    const onClick = vi.fn();
    const { container } = await renderUi(<Button disabled onClick={onClick}>Nope</Button>);
    const b = container.querySelector("button")!;
    expect(b.disabled).toBe(true);
    await actUi(() => b.click());
    expect(onClick).not.toHaveBeenCalled();
  });
});
