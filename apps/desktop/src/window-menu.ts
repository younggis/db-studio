export function mountWindowMenu(): void {
  const menu = window.dbStudio?.windowMenu;
  if (!menu) return;

  const bar = document.createElement("header");
  bar.className = "window-menu";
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
  document.body.prepend(bar);
}
