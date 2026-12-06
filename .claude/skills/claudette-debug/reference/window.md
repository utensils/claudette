# Window recipes

`window.__TAURI__` is **not** defined in Claudette: `withGlobalTauri` is off in `src-tauri/tauri.conf.json`. A bare `import("@tauri-apps/api/window")` from eval'd code is also not expected to resolve. Use `window.__CLAUDETTE_INVOKE__` with Tauri's core window-plugin commands instead.

**Unverified:** the `plugin:window|<command>` names and `{ label }` argument below follow Tauri 2's core window plugin, which `@tauri-apps/api/window` wraps. They haven't been run against this app. If a call fails, report the error rather than guessing at another API.

## Permissions

The webview's capability (`main-capability` in `src-tauri/tauri.conf.json`) grants `core:default` plus `core:window:allow-start-dragging`. `core:default` covers the read-only window getters. It does **not** grant `maximize`, `unmaximize` or `toggle_maximize`, so expect a permission error from those.

## `resize-info`: inspect native window and webview layer state

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh <<'JS'
const inv = window.__CLAUDETTE_INVOKE__;
const label = 'main';
const call = async (cmd) => { try { return await inv('plugin:window|' + cmd, { label }); } catch (e) { return 'ERROR: ' + (e?.message ?? String(e)); } };
const root = document.documentElement;
return {
  innerSize: await call('inner_size'),
  innerPosition: await call('inner_position'),
  isMaximized: await call('is_maximized'),
  isFullscreen: await call('is_fullscreen'),
  scaleFactor: await call('scale_factor'),
  innerWidth: window.innerWidth,
  innerHeight: window.innerHeight,
  devicePixelRatio: window.devicePixelRatio,
  rootBackground: getComputedStyle(root).backgroundColor,
  bodyBackground: getComputedStyle(document.body).backgroundColor,
  htmlInlineStyle: root.style.cssText || '(none)',
};
JS
```

The DOM fields (`innerWidth`, `devicePixelRatio`, backgrounds) work regardless of what the invoke calls return.

## `maximize` / `maximize-cycle`: resize-flash testing

**Unverified, and probably denied by the capability above.** Try it once and report the result:

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh <<'JS'
const inv = window.__CLAUDETTE_INVOKE__;
try {
  await inv('plugin:window|maximize', { label: 'main' });
  await new Promise(r => setTimeout(r, 1500));
  await inv('plugin:window|unmaximize', { label: 'main' });
  return 'Maximize cycle complete';
} catch (e) {
  return 'ERROR: ' + (e?.message ?? String(e));
}
JS
```

If it's denied, ask the user to maximize or restore the window by hand (double-click the title bar, or the green button on macOS). Run `resize-info` and `screenshot` before and after. Don't add window permissions to the app just for debugging.
