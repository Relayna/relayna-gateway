// Keep the first action in the row. The native popover lives in the top layer,
// outside the table's scroll clipping, while the original buttons keep their
// handlers, disabled states and confirmation flows.
export function bindRowActions(root: Element) {
  for (const group of root.querySelectorAll<HTMLElement>("[data-row-actions]")) {
    const [, ...commands] = group.querySelectorAll<HTMLButtonElement>(":scope > button");
    if (!commands.length || group.querySelector(".row-more") || !group.showPopover) continue;

    const more = document.createElement("button");
    more.type = "button";
    more.className = "row-more";
    more.setAttribute("aria-label", `More actions for ${group.dataset.rowActions}`);
    more.innerHTML = 'More <i class="ti ti-chevron-down" aria-hidden="true"></i>';

    const list = document.createElement("div");
    list.className = "row-commands";
    list.popover = "auto";
    list.setAttribute("role", "group");
    list.setAttribute("aria-label", `Actions for ${group.dataset.rowActions}`);
    list.append(...commands);
    group.append(more, list);
    more.popoverTargetElement = list;

    // Native light dismissal and Escape return focus to the invoker. Restore
    // it before a command opens a confirmation or transfers focus elsewhere.
    list.addEventListener("click", event => {
      if (!(event.target instanceof Element) || !event.target.closest("button:enabled")) return;
      list.hidePopover();
      more.focus({ preventScroll: true });
    }, true);

    let active: AbortController | undefined;
    list.addEventListener("toggle", () => {
      active?.abort();
      if (!list.matches(":popover-open")) return;
      active = new AbortController();
      const { signal } = active;
      const rect = more.getBoundingClientRect();
      const below = window.innerHeight - rect.bottom;
      const above = rect.top;
      const openAbove = below < list.scrollHeight + 14 && above > below;
      list.style.maxHeight = `${Math.max(0, (openAbove ? above : below) - 14)}px`;
      list.style.top = `${openAbove ? rect.top - list.offsetHeight - 6 : rect.bottom + 6}px`;
      list.style.left = `${Math.max(8, Math.min(rect.right - list.offsetWidth, window.innerWidth - list.offsetWidth - 8))}px`;
      list.querySelector<HTMLButtonElement>("button:enabled")?.focus({ preventScroll: true });
      window.addEventListener("resize", () => list.hidePopover(), { signal });
      document.addEventListener("scroll", event => {
        if (event.target !== list) list.hidePopover();
      }, { capture: true, signal });
    });
  }
}
