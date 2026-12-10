/**
 * The 32px strip above the app: the File/Edit/View/Window menu and, under the
 * Tauri shell, the window buttons.
 *
 * The previous shell drew this strip itself but left the caption buttons to
 * `titleBarOverlay`, so the renderer only renders the menus there. The Tauri
 * window has no decorations at all — the strip has to provide dragging and
 * the minimize/maximize/close buttons as well, or the window cannot be moved
 * or closed.
 */

interface HostWindow {
  minimize(): Promise<void>;
  toggleMaximize(): Promise<void>;
  close(): Promise<void>;
  isMaximized(): Promise<boolean>;
  onResized(handler: () => void): Promise<() => void>;
}

interface TauriWindowApi {
  getCurrentWindow(): HostWindow;
}

function hostWindow(): HostWindow | undefined {
  const api = (window as unknown as { __TAURI__?: { window?: TauriWindowApi } }).__TAURI__;
  try {
    return api?.window?.getCurrentWindow();
  } catch {
    return undefined;
  }
}

const MINIMIZE_ICON = '<svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M0 5.5h10" stroke="currentColor" stroke-width="1"/></svg>';
const MAXIMIZE_ICON = '<svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><rect x="0.5" y="0.5" width="9" height="9" fill="none" stroke="currentColor"/></svg>';
const RESTORE_ICON = '<svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><rect x="0.5" y="2.5" width="7" height="7" fill="none" stroke="currentColor"/><path d="M2.5 2.5V0.5h7v7h-2" fill="none" stroke="currentColor"/></svg>';
const CLOSE_ICON = '<svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M0.5 0.5l9 9M9.5 0.5l-9 9" stroke="currentColor" stroke-width="1"/></svg>';

function windowButton(label: string, className: string, icon: string, activate: () => void): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.className = className;
  button.setAttribute("aria-label", label);
  button.title = label;
  button.innerHTML = icon;
  button.addEventListener("click", activate);
  return button;
}

function mountWindowControls(bar: HTMLElement, current: HostWindow): void {
  const controls = document.createElement("div");
  controls.className = "window-controls";
  controls.setAttribute("aria-label", "窗口控制");

  const minimize = windowButton("最小化", "window-control minimize", MINIMIZE_ICON, () => void current.minimize());
  const maximize = windowButton("最大化", "window-control maximize", MAXIMIZE_ICON, () => void current.toggleMaximize());
  const close = windowButton("关闭", "window-control close", CLOSE_ICON, () => void current.close());

  const syncMaximize = async () => {
    const maximized = await current.isMaximized();
    maximize.innerHTML = maximized ? RESTORE_ICON : MAXIMIZE_ICON;
    maximize.setAttribute("aria-label", maximized ? "还原" : "最大化");
    maximize.title = maximized ? "还原" : "最大化";
  };
  void syncMaximize();
  void current.onResized(() => void syncMaximize());

  controls.append(minimize, maximize, close);
  bar.append(controls);
}

export function mountWindowMenu(): void {
  const menu = window.dbStudio?.windowMenu;
  if (!menu) return;

  const bar = document.createElement("header");
  bar.className = "window-menu";
  const current = hostWindow();
  // Tauri needs its own drag attribute: `-webkit-app-region` is a legacy
  // Chromium feature and does nothing in WebView2.
  if (current) bar.setAttribute("data-tauri-drag-region", "");

  const navigation = document.createElement("nav");
  navigation.setAttribute("aria-label", "应用菜单");
  for (const label of ["File", "Edit", "View", "Window"]) {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = label;
    button.setAttribute("aria-haspopup", "menu");
    button.addEventListener("click", () => {
      const { left, bottom } = button.getBoundingClientRect();
      void menu.popup(label, Math.round(left), Math.round(bottom));
    });
    navigation.append(button);
  }
  bar.append(navigation);

  if (current) mountWindowControls(bar, current);

  document.body.prepend(bar);
}
