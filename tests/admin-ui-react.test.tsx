import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { renderToString } from "react-dom/server";
import { describe, it, expect, vi } from "vitest";
import {
  KeyPicker,
  matchingKeys,
  type KeyOption,
  type KeyCatalog,
} from "../crates/gateway-api/admin-ui/src/react/key-picker";
import {
  IdentityEditor,
  type IdentityDraft,
} from "../crates/gateway-api/admin-ui/src/react/identity-editor";
import {
  mountIdentityEditor,
  readIdentityDraft,
} from "../crates/gateway-api/admin-ui/src/react/mount-identity-editor";
import { ConsoleShell } from "../crates/gateway-api/admin-ui/src/react/shell";
import {
  initializeThemePreference,
  THEME_CHANGE_EVENT,
  THEME_STORAGE_KEY,
} from "../crates/gateway-api/admin-ui/src/theme-preference";
import { UserTokenForwarding, mountUserTokenForwarding } from "../crates/gateway-api/admin-ui/src/react/user-token-forwarding";
import { CustomerUsage, mountCustomerUsage } from "../crates/gateway-api/admin-ui/src/react/customer-usage";
import { LiteLlmCustomerSpend, customerSpendDates, mountLiteLlmCustomerSpend } from "../crates/gateway-api/admin-ui/src/react/litellm-customer-spend";
import {
  Button,
  Dialog,
  Field,
  Help,
  Input,
  NativeSelect,
  cn,
} from "../crates/gateway-api/admin-ui/src/components/ui";

const key = (
  id: string,
  name = `key-${id}`,
  owner = "Research",
): KeyOption => ({
  id,
  name,
  owner,
  status: "Active",
  searchable: `${name} ${id} ${owner} service-ocr`.toLowerCase(),
});
const catalog: KeyCatalog = {
  all: [key("a"), key("b"), key("c")],
  eligible: [key("a"), key("b")],
};
const policy = () => ({
  audience: "api://employees",
  required_scopes: ["read"],
  required_roles: [],
  allowed_groups: [],
  allow_apigee: false,
});
const draft = (): IdentityDraft => ({
  mode: "profiles",
  entra: policy(),
  revision: 5,
  profiles: [
    {
      slot: "employee",
      id: "employees",
      name: "Employees",
      type: "entra_and_relayna_key",
      enabled: true,
      entra: policy(),
      keys: ["a"],
    },
    {
      slot: "automation",
      id: "automation",
      name: "Automation",
      type: "relayna_key_only",
      enabled: false,
      entra: policy(),
      keys: [],
    },
  ],
});
const search = () => screen.getByRole("searchbox", { name: "Search keys" });
async function popup(
  options: Partial<React.ComponentProps<typeof KeyPicker>> = {},
) {
  const props = {
    initial: [],
    load: vi.fn(async () => catalog),
    elsewhere: () => new Set<string>(),
    onApply: vi.fn(),
    onClose: vi.fn(),
    ...options,
  };
  const result = render(<KeyPicker {...props} />);
  await waitFor(() =>
    expect(
      screen
        .getByRole("button", { name: "Apply selection" })
        .hasAttribute("disabled"),
    ).toBe(false),
  );
  return { ...result, props };
}
describe("key selection behavior", () => {
  it("requires a nonblank query; searches all terms without case sensitivity and excludes unavailable keys", () => {
    expect(matchingKeys(catalog, "  ", [], new Set())).toEqual([]);
    expect(
      matchingKeys(catalog, "RESEARCH key-a", [], new Set()).map((x) => x.id),
    ).toEqual(["a"]);
    expect(matchingKeys(catalog, "service-ocr", ["a"], new Set(["b"]))).toEqual(
      [],
    );
    expect(matchingKeys(catalog, "key-c", [], new Set())).toEqual([]);
  });
  it("clears results on manual clear, whitespace and Add while retaining selected keys", async () => {
    const { props } = await popup();
    expect(screen.getByText("Type to search keys.")).toBeTruthy();
    expect(screen.queryByRole("list", { name: "Search results" })).toBeNull();
    fireEvent.change(search(), { target: { value: "Research" } });
    expect(screen.getAllByRole("button", { name: /^Add key/ })).toHaveLength(2);
    fireEvent.change(search(), { target: { value: "" } });
    expect(screen.queryByRole("list", { name: "Search results" })).toBeNull();
    fireEvent.change(search(), { target: { value: "  " } });
    expect(screen.getByText("Type to search keys.")).toBeTruthy();
    fireEvent.change(search(), { target: { value: "key-b" } });
    fireEvent.click(screen.getByRole("button", { name: "Add key-b (b)" }));
    expect((search() as HTMLInputElement).value).toBe("");
    expect(screen.queryByRole("list", { name: "Search results" })).toBeNull();
    expect(screen.getByText("Selected keys (1)")).toBeTruthy();
    expect(props.onApply).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Apply selection" }));
    expect(props.onApply).toHaveBeenCalledWith(["b"]);
    expect(props.onClose).toHaveBeenCalledOnce();
  });
  it("stages removals and Cancel does not update parent", async () => {
    const { props } = await popup({ initial: ["a"] });
    fireEvent.click(screen.getByRole("button", { name: "Remove key-a (a)" }));
    expect(screen.getByText("No keys selected.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(props.onApply).not.toHaveBeenCalled();
    expect(props.onClose).toHaveBeenCalledOnce();
  });
  it("prevents Enter submitting, closes on Escape, and restores originating focus", async () => {
    const trigger = document.createElement("button");
    document.body.append(trigger);
    trigger.focus();
    const { props, unmount } = await popup({ restoreFocus: trigger });
    expect(fireEvent.keyDown(search(), { key: "Enter" })).toBe(false);
    expect(fireEvent.keyDown(search(), { key: "a" })).toBe(true);
    fireEvent.keyDown(search(), { key: "Escape" });
    expect(props.onClose).toHaveBeenCalledOnce();
    unmount();
    await waitFor(() => expect(document.activeElement).toBe(trigger));
    trigger.remove();
  });
  it("shows no-match, applies unknown saved IDs, and treats labels as text", async () => {
    const hostile = key("a", "<img src=x onerror=alert(1)>");
    const { props } = await popup({
      initial: ["unknown", "a"],
      load: async () => ({ all: [hostile], eligible: [hostile] }),
    });
    expect(screen.getByText("Key details unavailable")).toBeTruthy();
    expect(document.querySelector("img")).toBeNull();
    fireEvent.change(search(), { target: { value: "nothing" } });
    expect(
      screen.getByText(/No available keys match your search.*Try a different name/),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Apply selection" }));
    expect(props.onApply).toHaveBeenCalledWith(["unknown", "a"]);
  });
  it("limits long lists and preserves the full selection across queries", async () => {
    const all = Array.from({ length: 35 }, (_, i) => key(String(i)));
    await popup({ load: async () => ({ all, eligible: all }) });
    fireEvent.change(search(), { target: { value: "key" } });
    expect(screen.getByText(/35 matching keys.*first 30/)).toBeTruthy();
    expect(screen.getAllByRole("button", { name: /^Add key/ })).toHaveLength(
      30,
    );
  });
  it("rejects an assignment conflict detected at Apply", async () => {
    const taken = new Set<string>();
    const { props } = await popup({ elsewhere: () => taken });
    fireEvent.change(search(), { target: { value: "key-a" } });
    fireEvent.click(screen.getByRole("button", { name: "Add key-a (a)" }));
    taken.add("a");
    fireEvent.click(screen.getByRole("button", { name: "Apply selection" }));
    expect(screen.getByRole("alert").textContent).toMatch(/key-a \(a\) is assigned to another profile.*Remove it here/);
    expect(props.onApply).not.toHaveBeenCalled();
    fireEvent.change(search(), { target: { value: "another search" } });
    expect(screen.getByRole("alert").textContent).toMatch(/key-a/);
    fireEvent.click(screen.getByRole("button", { name: "Remove key-a (a)" }));
    expect(screen.queryByRole("alert")).toBeNull();
  });
  it("identifies a key that becomes unavailable before Apply", async () => {
    const changing = { all: [key("a")], eligible: [key("a")] };
    const { props } = await popup({ load: async () => changing });
    fireEvent.change(search(), { target: { value: "key-a" } });
    fireEvent.click(screen.getByRole("button", { name: "Add key-a (a)" }));
    changing.eligible = []; changing.all = [];
    fireEvent.click(screen.getByRole("button", { name: "Apply selection" }));
    expect(screen.getByRole("alert").textContent).toMatch(/a is no longer available.*reopen Select keys/);
    expect(props.onApply).not.toHaveBeenCalled();
  });
  it("keeps selections during failure, disables Apply and supports retry", async () => {
    const load = vi
      .fn()
      .mockRejectedValueOnce(new Error("offline"))
      .mockResolvedValueOnce(catalog);
    render(
      <KeyPicker
        initial={["a"]}
        load={load}
        elsewhere={() => new Set()}
        onApply={vi.fn()}
        onClose={vi.fn()}
      />,
    );
    expect(screen.getByText("Loading keys…")).toBeTruthy();
    await screen.findByRole("button", { name: "Retry loading keys" });
    expect(
      screen
        .getByRole("button", { name: "Apply selection" })
        .hasAttribute("disabled"),
    ).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Retry loading keys" }));
    await screen.findByText("key-a");
    expect(screen.getByText("Selected keys (1)")).toBeTruthy();
  });
  it("ignores late loads after close", async () => {
    let resolve!: (value: KeyCatalog) => void;
    const onApply = vi.fn();
    const { unmount } = render(
      <KeyPicker
        initial={[]}
        load={() =>
          new Promise((r) => {
            resolve = r;
          })
        }
        elsewhere={() => new Set()}
        onApply={onApply}
        onClose={vi.fn()}
      />,
    );
    unmount();
    await act(async () => resolve(catalog));
    expect(onApply).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});
describe("identity editor", () => {
  async function editor(
    initial = draft(),
    loadCatalog = vi.fn(async () => catalog),
  ) {
    const onDirty = vi.fn();
    const result = render(
      <form>
        <IdentityEditor
          initial={initial}
          loadCatalog={loadCatalog}
          onDirty={onDirty}
        />
      </form>,
    );
    await waitFor(() => expect(loadCatalog).toHaveBeenCalled());
    return {
      ...result,
      onDirty,
      form: result.container.querySelector("form")!,
    };
  }
  it("serializes enabled profile fields and omits inactive modes while preserving their drafts", async () => {
    const initial = draft();
    initial.revision = 0;
    const { form } = await editor(initial);
    let data = new FormData(form);
    expect(data.get("profiles_revision")).toBe("0");
    expect(data.getAll("profile_slot")).toEqual(["employee", "automation"]);
    expect(data.has("automation.audience")).toBe(false);
    expect(data.has("endpoint_audience")).toBe(false);
    fireEvent.change(
      screen.getByRole("combobox", { name: "Route authentication mode" }),
      { target: { value: "required" } },
    );
    data = new FormData(form);
    expect(data.get("endpoint_audience")).toBe("api://employees");
    expect(data.getAll("profile_slot")).toEqual([]);
    for (const mode of ["disabled", "inherit"]) {
      fireEvent.change(
        screen.getByRole("combobox", { name: "Route authentication mode" }),
        { target: { value: mode } },
      );
      data = new FormData(form);
      expect(data.has("endpoint_audience")).toBe(false);
      expect(data.has("employee.audience")).toBe(false);
    }
    fireEvent.change(
      screen.getByRole("combobox", { name: "Route authentication mode" }),
      { target: { value: "profiles" } },
    );
    expect(new FormData(form).get("employee.audience")).toBe("api://employees");
  });
  it("explains saved-profile restrictions and preserves assignments through mode and preset attempts", async () => {
    const { form, onDirty } = await editor();
    const mode = screen.getByRole("combobox", { name: "Route authentication mode" });
    expect(document.getElementById(mode.getAttribute("aria-describedby")!)?.textContent?.replace(/\s+/g, " ")).toContain("To use Relayna key only, change Profile authentication below.");
    const before = [...new FormData(form).entries()];
    expect(new FormData(form).get("profiles_saved")).toBe("true");
    for (const value of ["inherit", "required", "disabled"]) {
      expect((mode.querySelector(`[value="${value}"]`) as HTMLOptionElement).disabled).toBe(true);
      fireEvent.change(mode, { target: { value } });
      fireEvent(mode, new CustomEvent("identity-preset", { bubbles: true, detail: value }));
      expect([...new FormData(form).entries()]).toEqual(before);
    }
    expect(onDirty).not.toHaveBeenCalled();
    const stale = "Authentication configuration changed. Reload before saving.";
    fireEvent(mode, new CustomEvent("profile-error", { bubbles: true, detail: stale }));
    expect(screen.getByText(stale)).toBeTruthy();
    expect(within(mode).getByRole("option", { name: "Use authentication profiles" })).toBeTruthy();
    const profileAuth = screen.getAllByRole("combobox", { name: "Profile authentication" })[0];
    expect((profileAuth as HTMLSelectElement).disabled).toBe(false);
    fireEvent.change(profileAuth, { target: { value: "relayna_key_only" } });
    expect(new FormData(form).get("employee.type")).toBe("relayna_key_only");
    expect(new FormData(form).has("employee.audience")).toBe(false);
    expect(new FormData(form).get("endpoint_entra_mode")).toBe("profiles");
  });
  it("guides operators through an empty profile draft and clears the prompt after Add", async () => {
    const initial = draft();
    initial.revision = 0;
    initial.profiles = [];
    await editor(initial);
    expect(screen.getByText(/No authentication profiles\. Use Add profile/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Add profile" }));
    expect(screen.queryByText(/No authentication profiles\. Use Add profile/)).toBeNull();
    expect(screen.getByRole("group", { name: "New authentication profile" })).toBeTruthy();
  });
  it("updates all claim and identity fields and changes key-only mode dynamically", async () => {
    const { form, onDirty } = await editor();
    const group = screen.getByRole("group", { name: "Employees" });
    const fields = [
      ["Stable profile ID (optional)", "staff"],
      ["Profile name (required)", "Staff"],
      ["Profile audience (optional)", "api://staff"],
      ["Scopes (optional)", "read,write"],
      ["Roles (optional)", "Invoke"],
      ["Groups (optional)", "team"],
    ];
    for (const [name, value] of fields)
      fireEvent.change(within(group).getByRole("textbox", { name }), {
        target: { value },
      });
    fireEvent.click(within(group).getByRole("checkbox", { name: /Enabled/ }));
    fireEvent.click(
      within(group).getByRole("checkbox", { name: /Accept signed/ }),
    );
    let data = new FormData(form);
    expect(data.get("employee.required_scopes")).toBe("read,write");
    expect(data.has("employee.enabled")).toBe(false);
    expect(data.has("employee.allow_apigee")).toBe(true);
    fireEvent.change(
      within(group).getByRole("combobox", { name: "Profile authentication" }),
      { target: { value: "relayna_key_only" } },
    );
    expect(new FormData(form).has("employee.audience")).toBe(false);
    fireEvent.change(
      within(group).getByRole("combobox", { name: "Profile authentication" }),
      { target: { value: "entra_and_relayna_key" } },
    );
    expect(new FormData(form).get("employee.audience")).toBe("api://staff");
    expect(onDirty).toHaveBeenCalled();
  });
  it("makes profile IDs optional while retaining saved IDs through name edits", async () => {
    const { form } = await editor();
    const group = screen.getByRole("group", { name: "Employees" });
    const id = within(group).getByRole("textbox", { name: "Stable profile ID (optional)" }) as HTMLInputElement;
    expect(id.required).toBe(false);
    fireEvent.change(id, {target:{value:""}});
    fireEvent.change(within(group).getByRole("textbox", {name:"Profile name (required)"}), {target:{value:"Renamed employees"}});
    const data = new FormData(form);
    expect(data.get("employee.original_id")).toBe("employees");
    expect(data.get("employee.id")).toBe("");
    fireEvent.click(screen.getByRole("button", {name:"Add profile"}));
    const fresh = screen.getByRole("group", {name:"New authentication profile"});
    const freshId = within(fresh).getByRole("textbox", {name:"Stable profile ID (optional)"}) as HTMLInputElement;
    expect(freshId.required).toBe(false);
    expect(freshId.placeholder).toMatch(/Generated from profile name/);
    const freshSlot = new FormData(form).getAll("profile_slot").at(-1);
    expect(new FormData(form).get(`${freshSlot}.original_id`)).toBe("");
  });
  it("adds and removes unbound profiles but protects bound profiles", async () => {
    const { form } = await editor();
    const employees = within(screen.getByRole("group", { name: "Employees" }));
    expect(employees.getByRole("button", { name: "Remove profile" }).hasAttribute("disabled")).toBe(true);
    expect(employees.getByText(/This profile has 1 assigned key.*Remove its Assigned keys first/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Add profile" }));
    expect(new FormData(form).getAll("profile_slot")).toHaveLength(3);
    expect(document.activeElement).toBe(
      within(
        screen.getByRole("group", { name: "New authentication profile" }),
      ).getByRole("textbox", { name: "Stable profile ID (optional)" }),
    );
    fireEvent.click(
      within(
        screen.getByRole("group", { name: "New authentication profile" }),
      ).getByRole("button", { name: "Remove profile" }),
    );
    expect(new FormData(form).getAll("profile_slot")).toHaveLength(2);
    fireEvent.click(
      within(screen.getByRole("group", { name: "Employees" })).getByRole(
        "button",
        { name: /Remove key-a/ },
      ),
    );
    expect(new FormData(form).get("employee.keys")).toBe("");
  });
  it("prevents removing the last saved profile and allows Undo of draft removal", async () => {
    const initial = draft(); initial.profiles[0].keys = [];
    const { form } = await editor(initial);
    const removeEmployee = within(screen.getByRole("group", { name: "Employees" })).getByRole("button", { name: "Remove profile" });
    fireEvent.click(removeEmployee);
    expect(new FormData(form).getAll("profile_slot")).toEqual(["automation"]);
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Undo removal" }));
    expect(screen.getByRole("button", { name: "Remove profile" }).hasAttribute("disabled")).toBe(true);
    expect(screen.getByText(/Keep at least one profile.*Add a replacement/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Undo removal" }));
    expect(new FormData(form).getAll("profile_slot")).toEqual(["employee", "automation"]);
    expect(new FormData(form).get("employee.audience")).toBe("api://employees");
    expect(document.activeElement).toBe(within(screen.getByRole("group", { name: "Employees" })).getByRole("textbox", { name: "Stable profile ID (optional)" }));
    expect(screen.queryByRole("button", { name: "Undo removal" })).toBeNull();
  });
  it("keeps removal reversible for new drafts and explains the profile limit", async () => {
    const initial = draft(); initial.revision = 0; initial.profiles = [];
    const { form, unmount } = await editor(initial);
    fireEvent.click(screen.getByRole("button", { name: "Add profile" }));
    fireEvent.click(screen.getByRole("button", { name: "Remove profile" }));
    expect(new FormData(form).getAll("profile_slot")).toHaveLength(0);
    expect(screen.getByText(/“New authentication profile” removed/)).toBeTruthy();
    unmount();
    initial.profiles = Array.from({ length: 31 }, (_, i) => ({ ...draft().profiles[1], slot: `slot-${i}`, id: `profile-${i}`, name: `Profile ${i}` }));
    initial.profiles[0].keys = ["a", "b"];
    await editor(initial);
    expect(screen.getByText(/This profile has 2 assigned keys/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Add profile" }));
    fireEvent.click(within(screen.getByRole("group", { name: "New authentication profile" })).getByRole("button", { name: "Remove profile" }));
    fireEvent.click(screen.getByRole("button", { name: "Add profile" }));
    expect(screen.getByRole("button", { name: "Add profile" }).hasAttribute("disabled")).toBe(true);
    expect(screen.getByRole("button", { name: "Undo removal" }).hasAttribute("disabled")).toBe(true);
    expect(screen.getByText(/32-profile limit reached.*Cancel to discard/)).toBeTruthy();
  });
  it("integrates popup drafts, excludes keys assigned elsewhere and updates hidden bindings on Apply", async () => {
    const { form } = await editor();
    const group = screen.getByRole("group", { name: "Automation" });
    fireEvent.click(within(group).getByRole("button", { name: "Select keys" }));
    await screen.findByText("Type to search keys.");
    fireEvent.change(search(), { target: { value: "key" } });
    expect(screen.queryByRole("button", { name: "Add key-a (a)" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Add key-b (b)" }));
    expect(new FormData(form).get("automation.keys")).toBe("");
    fireEvent.click(screen.getByRole("button", { name: "Apply selection" }));
    expect(new FormData(form).get("automation.keys")).toBe("b");
  });
  it("retains unknown assignments and handles a catalog failure", async () => {
    const initial = draft();
    initial.profiles[0].keys = ["missing"];
    await editor(
      initial,
      vi.fn(async () => {
        throw new Error("offline");
      }),
    );
    expect(screen.getByText("Key details unavailable")).toBeTruthy();
    expect(screen.getByText("Saved assignment")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Remove missing" }));
    expect(screen.queryByText("Saved assignment")).toBeNull();
  });
  it("applies service preset resets to React state without restoring old claims", async () => {
    const initial = draft();
    initial.mode = "required";
    const { form } = await editor(initial);
    fireEvent.change(
      screen.getByRole("textbox", { name: "Entra audience (optional)" }),
      { target: { value: "api://old" } },
    );
    const mode = screen.getByRole("combobox", { name: "Route authentication mode" });
    fireEvent(
      mode,
      new CustomEvent("identity-preset", { bubbles: true, detail: "disabled" }),
    );
    expect(new FormData(form).get("endpoint_entra_mode")).toBe("disabled");
    fireEvent.change(mode, { target: { value: "required" } });
    expect(new FormData(form).get("endpoint_audience")).toBe("");
  });
  it("updates the single Entra policy", async () => {
    const initial = draft();
    initial.mode = "required";
    const { form } = await editor(initial);
    const audience = screen.getByRole<HTMLInputElement>("textbox", {
      name: "Entra audience (optional)",
    });
    expect(audience.required).toBe(false);
    fireEvent.change(audience, { target: { value: "api://route" } });
    expect(new FormData(form).get("endpoint_audience")).toBe("api://route");
    fireEvent.change(audience, { target: { value: "" } });
    expect(form.checkValidity()).toBe(true);
    expect(new FormData(form).get("endpoint_audience")).toBe("");
  });
});
describe("shared console and accessibility", () => {
  it("renders the static shell with a system theme before browser initialization", () => {
    const html = renderToString(<ConsoleShell />);
    const host = document.createElement("div");
    host.innerHTML = html;
    const choices = host.querySelectorAll<HTMLSelectElement>(".theme-switcher");
    expect(choices).toHaveLength(2);
    expect([...choices].every((choice) => choice.value === "system")).toBe(true);
    expect(host.querySelector("#content")).toBeTruthy();
  });
  it("renders all Admin and Owner destinations, login and fixed asset links", () => {
    const { container } = render(<ConsoleShell />);
    expect(container.querySelectorAll("[data-view]")).toHaveLength(19);
    expect(container.querySelector('[data-view="request-log"]')?.textContent).toBe("Request log");
    expect(screen.getByLabelText("Operator token")).toBeTruthy();
    expect(screen.getAllByText("Route intelligence. Keep control.")).toHaveLength(2);
    expect(screen.getByText("Connected work. Clear direction.")).toBeTruthy();
    const logos = container.querySelectorAll("svg.relayna-logo");
    expect(logos).toHaveLength(2);
    expect(logos[0].innerHTML).toBe(logos[1].innerHTML);
    expect([...logos].every((logo) => logo.getAttribute("role") === "img" && logo.getAttribute("aria-label") === "relayna Gateway" && logo.getAttribute("focusable") === "false")).toBe(true);
    expect(container.querySelector(".gateway-signal-artwork")?.getAttribute("aria-hidden")).toBe("true");
    expect(
      container.querySelector("#entra-sign-in")?.getAttribute("href"),
    ).toBe("/admin-ui/auth/login");
    expect(container.querySelector("#content")).toBeTruthy();
  });
  it("synchronizes accessible theme controls without replacing controller hosts or form drafts", async () => {
    localStorage.removeItem(THEME_STORAGE_KEY);
    const disposeTheme = initializeThemePreference();
    const events: unknown[] = [];
    const onThemeChange = (event: Event) =>
      events.push((event as CustomEvent).detail);
    document.addEventListener(THEME_CHANGE_EVENT, onThemeChange);
    const { container, unmount } = render(<ConsoleShell />);
    try {
      const user = userEvent.setup();
      const loginTheme = within(container.querySelector("#login")!).getByRole(
        "combobox", { name: "Theme" },
      ) as HTMLSelectElement;
      const appTheme = within(container.querySelector(".sidebar-actions")!).getByRole(
        "combobox", { name: "Theme" },
      ) as HTMLSelectElement;
      expect(container.querySelector(".global-toolbar .theme-control")).toBeNull();
      expect(loginTheme.value).toBe("system");
      expect(appTheme.value).toBe("system");
      const token = screen.getByLabelText("Operator token") as HTMLInputElement;
      fireEvent.change(token, { target: { value: "unsaved-token" } });
      const content = container.querySelector("#content")!;
      const controllerChild = document.createElement("input");
      controllerChild.value = "unsaved-controller-draft";
      content.append(controllerChild);
      const scope = container.querySelector("#project-scope")!;
      const onScopeChange = vi.fn();
      scope.addEventListener("change", onScopeChange);
      const onSubmit = vi.fn((event: Event) => event.preventDefault());
      container.querySelector("#login-form")!.addEventListener("submit", onSubmit);

      await user.selectOptions(loginTheme, "dark");
      expect(document.documentElement.dataset.theme).toBe("dark");
      expect(appTheme.value).toBe("dark");
      expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe("dark");
      expect(events).toEqual([{ theme: "dark", preference: "dark" }]);
      await user.selectOptions(appTheme, "light");
      expect(loginTheme.value).toBe("light");
      expect(document.documentElement.dataset.theme).toBe("light");
      await user.selectOptions(loginTheme, "system");
      expect(appTheme.value).toBe("system");
      expect(events).toHaveLength(3);
      expect(token.value).toBe("unsaved-token");
      expect(container.querySelector("#content")).toBe(content);
      expect(content.firstChild).toBe(controllerChild);
      expect(controllerChild.value).toBe("unsaved-controller-draft");
      expect(container.querySelector("#project-scope")).toBe(scope);
      expect(onScopeChange).not.toHaveBeenCalled();
      expect(onSubmit).not.toHaveBeenCalled();

      act(() => window.dispatchEvent(new StorageEvent("storage", {
        key: THEME_STORAGE_KEY, newValue: "dark", storageArea: localStorage,
      })));
      expect(loginTheme.value).toBe("dark");
      expect(appTheme.value).toBe("dark");
      const removeListener = vi.spyOn(document, "removeEventListener");
      unmount();
      expect(removeListener.mock.calls.filter(([type]) => type === THEME_CHANGE_EVENT)).toHaveLength(2);
      removeListener.mockRestore();
    } finally {
      unmount();
      disposeTheme();
      document.removeEventListener(THEME_CHANGE_EVENT, onThemeChange);
      localStorage.removeItem(THEME_STORAGE_KEY);
      delete document.documentElement.dataset.theme;
    }
  });
  it("composes variant buttons, slots, labeled fields and tap-accessible help", async () => {
    const user = userEvent.setup();
    render(
      <>
        <Button asChild variant="destructive">
          <a href="#test">Delete</a>
        </Button>
        <Field label="Example">
          <Input />
        </Field>
        <NativeSelect aria-label="Choice">
          <option>A</option>
        </NativeSelect>
        <Help label="Example">Explanation</Help>
      </>,
    );
    expect(screen.getByRole("link", { name: "Delete" })).toBeTruthy();
    expect(screen.getByRole("textbox", { name: "Example" })).toBeTruthy();
    expect(cn("p-2", "p-4")).toBe("p-4");
    await user.click(screen.getByRole("button", { name: "About Example" }));
    await waitFor(() =>
      expect(screen.getByRole("tooltip").textContent).toBe("Explanation"),
    );
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("tooltip")).toBeNull();
  });
  it("closes a described dialog with its close control", () => {
    const close = vi.fn();
    render(
      <Dialog title="Confirm" description="Review this change" onClose={close}>
        Content
      </Dialog>,
    );
    expect(screen.getByRole("dialog").getAttribute("aria-describedby")).toBe(
      screen.getByText("Review this change").id,
    );
    fireEvent.click(screen.getByRole("button", { name: "Close dialog" }));
    expect(close).toHaveBeenCalledOnce();
  });
  it("reads legacy form contracts before transferring field ownership and cleans up on removal", async () => {
    const form = document.createElement("form");
    const host = document.createElement("div");
    form.append(host);
    document.body.append(form);
    host.innerHTML =
      '<select name="endpoint_entra_mode"><option selected value="required">Required</option></select><input name="endpoint_audience" value="api://route"><input name="profiles_revision" value="3"><input name="profile_slot" value="x"><input name="x.id" value="employee"><input name="x.name" value="Employee"><input name="x.type" value="relayna_key_only"><input name="x.enabled" type="checkbox" checked><input name="x.keys" value="a,b">';
    expect(readIdentityDraft(host).profiles[0].keys).toEqual(["a", "b"]);
    let cleanup!: () => void;
    await act(async () => {
      cleanup = mountIdentityEditor(host, async () => catalog);
    });
    fireEvent.change(
      screen.getByRole("textbox", { name: "Entra audience (optional)" }),
      { target: { value: "api://new" } },
    );
    expect(form.dataset.dirty).toBe("true");
    expect(new FormData(form).get("endpoint_audience")).toBe("api://new");
    await act(async () => {
      form.remove();
    });
    cleanup();
  });
});

describe("lifecycle and server error regressions", () => {
  it("shows server profile errors through React state and clears them on edit", async () => {
    const result = render(
      <IdentityEditor
        initial={draft()}
        loadCatalog={async () => catalog}
        onDirty={vi.fn()}
      />,
    );
    await act(async () => {});
    const notice = result.container.querySelector("[data-profile-notice]")!;
    const scrolledText: string[] = [];
    const scroll = vi.spyOn(notice, "scrollIntoView").mockImplementation(() => {
      scrolledText.push(notice.textContent || "");
    });
    act(() =>
      notice.dispatchEvent(
        new CustomEvent("profile-error", {
          bubbles: true,
          detail: "Revision conflict. Reload and try again.",
        }),
      ),
    );
    expect(screen.getByRole("alert").textContent).toMatch(/Revision conflict/);
    expect(document.activeElement).toBe(notice);
    expect(scrolledText).toEqual(["Revision conflict. Reload and try again."]);
    scroll.mockRestore();
    fireEvent.change(
      screen.getAllByRole("textbox", { name: "Profile name (required)" })[0],
      { target: { value: "Changed" } },
    );
    expect(screen.queryByRole("alert")).toBeNull();
  });
  it("ignores identity metadata resolving after unmount", async () => {
    let resolve!: (catalog: KeyCatalog) => void;
    const result = render(
      <IdentityEditor
        initial={draft()}
        loadCatalog={() =>
          new Promise((r) => {
            resolve = r;
          })
        }
        onDirty={vi.fn()}
      />,
    );
    result.unmount();
    await act(async () => resolve(catalog));
    expect(screen.queryByText("Employees")).toBeNull();
  });
  it("ignores failed key lookup after unmount", async () => {
    let reject!: (error: Error) => void;
    const result = render(
      <KeyPicker
        initial={[]}
        load={() =>
          new Promise((_, r) => {
            reject = r;
          })
        }
        elsewhere={() => new Set()}
        onApply={vi.fn()}
        onClose={vi.fn()}
      />,
    );
    result.unmount();
    await act(async () => reject(new Error("offline")));
    expect(screen.queryByRole("dialog")).toBeNull();
  });
  it("supports a standalone field host without assuming a parent form", async () => {
    const host = document.createElement("div");
    document.body.append(host);
    host.innerHTML =
      '<select name="endpoint_entra_mode"><option value="required">Required</option></select>';
    let dispose!: () => void;
    await act(async () => {
      dispose = mountIdentityEditor(host, async () => catalog);
    });
    fireEvent.change(
      screen.getByRole("textbox", { name: "Entra audience (optional)" }),
      { target: { value: "api://standalone" } },
    );
    expect(
      (
        screen.getByRole("textbox", {
          name: "Entra audience (optional)",
        }) as HTMLInputElement
      ).value,
    ).toBe("api://standalone");
    await act(async () => dispose());
    host.remove();
  });
});

describe("route configuration drawer", () => {
  it("moves the original bound form and preserves drafts and submit handlers", async () => {
    const { mountRouteConfiguration } =
      await import("../crates/gateway-api/admin-ui/src/react/route-configuration");
    const table = document.createElement("table");
    document.body.append(table);
    table.innerHTML =
      '<tbody><tr><td><code>/v1/responses</code></td><td><form><select name="mode"><option value="managed_by_gateway">managed_by_gateway</option></select><input name="timeout_ms" value="120000"><button>Save</button></form></td></tr></tbody>';
    const form = table.querySelector("form")!;
    const submit = vi.fn((event) => event.preventDefault());
    form.addEventListener("submit", submit);
    const drawer = document.createElement("div");
    document.body.append(drawer);
    let close!: () => void;
    let dispose!: () => void;
    await act(async () => {
      dispose = mountRouteConfiguration(form, (_title, node, onClose) => {
        drawer.append(node);
        close = onClose;
      });
    });
    fireEvent.click(
      screen.getByRole("button", { name: "Configure /v1/responses" }),
    );
    expect(drawer.firstChild).toBe(form);
    fireEvent.change(form.querySelector("input")!, {
      target: { value: "80000" },
    });
    fireEvent.submit(form);
    expect(submit).toHaveBeenCalledOnce();
    close();
    expect(form.parentElement?.hidden).toBe(true);
    fireEvent.click(
      screen.getByRole("button", { name: "Configure /v1/responses" }),
    );
    expect(new FormData(form).get("timeout_ms")).toBe("80000");
    await act(async () => {
      table.remove();
    });
    dispose();
    drawer.remove();
  });
  it("supports service and unnamed route forms without modes", async () => {
    const { mountRouteConfiguration } =
      await import("../crates/gateway-api/admin-ui/src/react/route-configuration");
    for (const attr of [
      'data-service-name="ocr"',
      'data-route-id="models"',
      "",
    ]) {
      const host = document.createElement("div");
      document.body.append(host);
      host.innerHTML = `<form ${attr}></form>`;
      let dispose!: () => void;
      await act(async () => {
        dispose = mountRouteConfiguration(host.querySelector("form")!, vi.fn());
      });
      expect(host.querySelector("button")?.textContent).toBe("Configure");
      await act(async () => dispose());
      host.remove();
    }
  });
});

// Per-key route assignment workflow: actual profile wire shape and revision state.
import { KeyRouteBindings, mountKeyRouteBindings, type BindingEntry } from "../crates/gateway-api/admin-ui/src/react/key-route-bindings";
const bindingEntries = (): BindingEntry[] => [
  { route: "/v1/responses", url: "/routes", method: "PUT", access: { other_policy: "preserved", authentication_profiles: { revision: 3,
    profiles: [
      { id: "employees", name: "Employees", enabled: true, type: "entra_and_relayna_key" },
      { id: "automation", name: "Automation", enabled: true, type: "relayna_key_only" },
      { id: "disabled", name: "Disabled profile", enabled: false, type: "relayna_key_only" },
    ], bindings: [{ key_id: "other", profile_id: "employees" }] } } },
  { route: "/services/test", url: "/services/test", method: "PATCH", access: { authentication_profiles: { revision: 2,
    profiles: [{ id: "service", name: "Service profile", enabled: true, type: "relayna_key_only" }], bindings: [{ key_id: "this-key", profile_id: "service" }] } } },
  { route: "/v1/embeddings", url: "/routes", method: "PUT", access: {} },
];
function bindingsProps() {
  return { keyId: "this-key", keyName: "Production automation", entries: bindingEntries(), trigger: document.createElement("button"),
    onClose: vi.fn(), save: vi.fn(async (_entry, access) => ({ ...access, authentication_profiles: { ...access.authentication_profiles, revision: access.authentication_profiles.revision + 1 } })) };
}
describe("key route assignment dialog", () => {
  it("groups routes, searches paths, explains types and saves only the changed key with fresh revisions", async () => {
    const props = bindingsProps(); const user = userEvent.setup(); render(<KeyRouteBindings {...props} />);
    expect(screen.getByText("Production automation")).toBeTruthy();
    const row = within(screen.getByRole("group", { name: "/v1/responses" }));
    expect(row.getByRole("button", { name: "Save" }).disabled).toBe(true);
    expect(screen.getByText("Routes using existing settings (1)").parentElement.open).toBe(false);
    await user.click(screen.getByText("Routes using existing settings (1)"));
    await user.type(screen.getByLabelText("Find a route"), " NO MATCH ");
    expect(screen.getByText("No profile routes match your search.")).toBeTruthy();
    expect(screen.getByText("No routes match your search.")).toBeTruthy();
    await user.clear(screen.getByLabelText("Find a route"));
    const select = screen.getAllByLabelText("Authentication profile")[0];
    await user.selectOptions(select, "employees");
    expect(screen.getByText("After saving: Requires this Relayna key and a verified Entra identity.")).toBeTruthy();
    await user.selectOptions(select, "disabled");
    expect(screen.getByText(/After saving: This profile is disabled/)).toBeTruthy();
    await user.click(screen.getAllByRole("button", { name: "Save" })[0]);
    expect(screen.getByText("Profile disabled")).toBeTruthy();
    await user.selectOptions(select, "automation");
    await user.click(screen.getAllByRole("button", { name: "Save" })[0]);
    expect(props.save.mock.calls[1][1].authentication_profiles.revision).toBe(4);
    expect(props.save.mock.calls[1][1].other_policy).toBe("preserved");
    expect(props.save.mock.calls[1][1].authentication_profiles.bindings).toEqual([{key_id:"other",profile_id:"employees"},{key_id:"this-key",profile_id:"automation"}]);
    expect(screen.getAllByText("Requires this Relayna key only.")).toHaveLength(2);
    await user.selectOptions(select, "");
    expect(screen.getByText("After saving: This key cannot call this route.")).toBeTruthy();
    await user.click(screen.getAllByRole("button", { name: "Save" })[0]);
    expect(props.save.mock.calls[2][1].authentication_profiles.bindings).toEqual([{key_id:"other",profile_id:"employees"}]);
    expect(screen.getByRole("status").textContent).toBe("Saved");
    await user.click(screen.getByRole("button", { name: "Done" })); expect(props.onClose).toHaveBeenCalledOnce();
  });
  it("keeps failed drafts, explains conflicts, guards pending saves and supports retry", async () => {
    const props = bindingsProps(); let reject;
    props.save.mockImplementationOnce(() => new Promise((_resolve, fail) => { reject = fail; }));
    const user = userEvent.setup(); render(<KeyRouteBindings {...props} />);
    await user.selectOptions(screen.getAllByLabelText("Authentication profile")[0], "employees");
    await user.click(screen.getAllByRole("button", { name: "Save" })[0]);
    expect(screen.getByRole("button", { name: "Done" }).disabled).toBe(true);
    expect(screen.getAllByLabelText("Authentication profile").every(control => control.disabled)).toBe(true);
    await user.click(screen.getByRole("button", { name: "Close dialog" })); expect(props.onClose).not.toHaveBeenCalled();
    await act(async () => reject(new Error("authentication_profile_conflict: stale")));
    expect(screen.getByRole("alert").textContent).toContain("Close and reopen");
    expect(screen.getAllByLabelText("Authentication profile")[0].value).toBe("employees");
    props.save.mockRejectedValueOnce(new Error("Network unavailable"));
    await user.click(screen.getAllByRole("button", { name: "Save" })[0]);
    expect(screen.getByRole("alert").textContent).toContain("Network unavailable");
    await user.click(screen.getAllByRole("button", { name: "Save" })[0]);
    expect(screen.getByRole("status").textContent).toBe("Saved");
  });
  it("confirms discarding unsaved changes and keeps saved routes independent", async () => {
    const props = bindingsProps(); const user = userEvent.setup(); render(<KeyRouteBindings {...props} />);
    await user.selectOptions(screen.getAllByLabelText("Authentication profile")[1], "");
    await user.click(screen.getByRole("button", { name: "Done" }));
    expect(screen.getByRole("alert").textContent).toContain("Assignments already saved will stay");
    await user.click(screen.getByRole("button", { name: "Keep editing" }));
    expect(screen.getAllByLabelText("Authentication profile")[1].value).toBe("");
    await user.keyboard("{Escape}");
    await user.click(screen.getByRole("button", { name: "Discard changes" }));
    expect(props.onClose).toHaveBeenCalledOnce(); expect(props.save).not.toHaveBeenCalled();
  });
  it("shows setup guidance with no profile routes and mounts/cleans up the dialog", async () => {
    const props = bindingsProps(); props.entries = [props.entries[2]];
    let close;
    await act(async () => { close = mountKeyRouteBindings(props); });
    expect(screen.getByText(/No routes use profiles yet/)).toBeTruthy();
    await userEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    props.entries = [];
    await act(async () => { close = mountKeyRouteBindings(props); });
    expect(screen.queryByText(/Routes using existing settings/)).toBeNull();
    await act(async () => close());
  });
});

import { FoundryEditor, mountFoundryEditor } from "../crates/gateway-api/admin-ui/src/react/foundry-editor";
describe("Foundry connection and service editors", () => {
  const props = () => ({kind:"provider" as const,providers:[],projects:[],onSave:vi.fn().mockResolvedValue(undefined),onClose:vi.fn()});
  const fill = (label, value) => fireEvent.change(screen.getByLabelText(label), {target:{value}});
  const submit = () => fireEvent.submit(screen.getByRole("button",{name:"Save"}).closest("form"));
  it("creates workload, managed and client-secret identities and retains errors for correction", async () => {
    const p=props(); const user=userEvent.setup(); const view=render(<FoundryEditor {...p}/>);
    fill("Name","Azure");fill("Project endpoint","https://account.services.ai.azure.com/api/projects/demo");fill("Tenant ID","tenant");fill("Client ID","client");
    await act(async()=>submit()); expect(p.onSave).toHaveBeenLastCalledWith(expect.objectContaining({provider:"azure-foundry",foundry:{method:"workload_identity",tenant_id:"tenant",client_id:"client"}}));
    view.unmount();
    const managed=props();render(<FoundryEditor {...managed}/>);
    await user.selectOptions(screen.getByLabelText("Azure identity"),"managed_identity");expect(screen.queryByLabelText("Tenant ID")).toBeNull();fill("Name","Managed");fill("Project endpoint","https://account.services.ai.azure.com/api/projects/demo");
    managed.onSave.mockRejectedValueOnce(new Error("Check the project endpoint."));await act(async()=>submit());expect(screen.getByRole("alert").textContent).toBe("Check the project endpoint.");
    expect(managed.onSave).toHaveBeenLastCalledWith(expect.objectContaining({foundry:{method:"managed_identity",tenant_id:null,client_id:null}}));
    await user.selectOptions(screen.getByLabelText("Azure identity"),"client_secret");fill("Tenant ID","tenant");fill("Client ID","client");fill("Client secret","keep spaces ");
    managed.onSave.mockRejectedValueOnce("Unavailable");await act(async()=>submit());expect(screen.getByRole("alert").textContent).toBe("Unavailable");
    await act(async()=>submit());expect(managed.onSave).toHaveBeenLastCalledWith(expect.objectContaining({credential:"keep spaces ",foundry:{method:"client_secret",tenant_id:"tenant",client_id:"client"}}));
    expect(managed.onClose).toHaveBeenCalledOnce();
  });
  it("edits connections without erasing their saved secret and prevents closing a pending save", async()=>{
    const p=props();let resolve;p.onSave.mockImplementationOnce(()=>new Promise(r=>{resolve=r}));const user=userEvent.setup();
    render(<FoundryEditor {...p} record={{id:"provider",name:"Existing",base_url:"https://account.services.ai.azure.com/api/projects/demo",credential_configured:true,foundry:{method:"client_secret",tenant_id:"tenant",client_id:"client"}}}/>);
    expect(screen.getByLabelText("Replace client secret (optional)").required).toBe(false);
    await act(async()=>submit());expect(screen.getByRole("button",{name:"Saving…"}).disabled).toBe(true);
    await user.click(screen.getByRole("button",{name:"Close dialog"}));expect(p.onClose).not.toHaveBeenCalled();
    expect(p.onSave.mock.calls[0][0]).not.toHaveProperty("credential");expect(p.onSave.mock.calls[0][0]).not.toHaveProperty("provider");
    await act(async()=>resolve());expect(p.onClose).toHaveBeenCalledOnce();
  });
  it("clears saved secrets when changing to workload or managed identity", async()=>{
    for (const method of ["workload_identity", "managed_identity"]) {
      const p=props(); const user=userEvent.setup();
      const view=render(<FoundryEditor {...p} record={{id:"provider",name:"Existing",base_url:"https://account.services.ai.azure.com/api/projects/demo",credential_configured:true,foundry:{method:"client_secret",tenant_id:"tenant",client_id:"client"}}}/>);
      await user.selectOptions(screen.getByLabelText("Azure identity"),method);
      expect(screen.queryByLabelText("Replace client secret (optional)")).toBeNull();
      await act(async()=>submit());
      expect(p.onSave).toHaveBeenCalledWith(expect.objectContaining({credential:null,foundry:expect.objectContaining({method})}));
      view.unmount();
      const next=render(<FoundryEditor {...props()} record={{id:"provider",name:"Existing",credential_configured:false,foundry:{method,tenant_id:"tenant",client_id:"client"}}}/>);
      await user.selectOptions(screen.getByLabelText("Azure identity"),"client_secret");
      expect((screen.getByLabelText("Client secret") as HTMLInputElement).required).toBe(true);
      next.unmount();
    }
  });
  it("creates registered and passthrough services and explains missing connections",async()=>{
    const p={...props(),kind:"service" as const};const view=render(<FoundryEditor {...p}/>);
    expect(screen.getByRole("button",{name:"Save"}).disabled).toBe(true);expect(screen.getByRole("status").textContent).toContain("Providers first");view.unmount();
    const user=userEvent.setup();const next={...p,providers:[{id:"p1",name:"Production",enabled:true},{id:"p2",name:"Disabled",enabled:false}],projects:[{id:"project",name:"Research"}]};
    render(<FoundryEditor {...next}/>);fill("Name","research");await user.selectOptions(screen.getByLabelText("Foundry connection"),"p1");fill("Agent name","web-research");fill("Agent version (optional)","3");await user.selectOptions(screen.getByLabelText("Project (optional)"),"project");await user.selectOptions(screen.getByLabelText("Caller authentication"),"key_only");
    await act(async()=>submit());expect(p.onSave).toHaveBeenLastCalledWith(expect.objectContaining({name:"research",project_id:"project",max_body_bytes:1048576,access:{skip_entra:true},foundry:{mode:"registered_agent",provider_id:"p1",agent_name:"web-research",agent_version:"3"}}));
    await user.selectOptions(screen.getByLabelText("Integration mode"),"endpoint_passthrough");expect(screen.queryByLabelText("Agent name")).toBeNull();await user.selectOptions(screen.getByLabelText("Project (optional)"),"");await user.selectOptions(screen.getByLabelText("Caller authentication"),"inherit");
    await act(async()=>submit());expect(p.onSave).toHaveBeenLastCalledWith(expect.objectContaining({project_id:null,max_body_bytes:1048576,access:{skip_entra:false},foundry:{mode:"endpoint_passthrough",provider_id:"p1"}}));
  });
  it("registers the chosen deployment API and public alias on the selected connection", async () => {
    const p = { ...props(), kind: "service" as const, providers: [{ id: "p1", name: "Production", enabled: true }] };
    render(<FoundryEditor {...p} deploymentProvider="p1"/>);
    fill("Name", "blue");
    await userEvent.setup().selectOptions(screen.getByLabelText("Deployment API"), "chat_completions");
    fill("Azure deployment name", "azure-blue");
    fill("Client model alias", "client-model");
    expect(screen.getByText(/services\/NAME\/chat\/completions/)).toBeTruthy();
    await act(async () => submit());
    expect(p.onSave).toHaveBeenCalledWith(expect.objectContaining({
      foundry: {mode:"model_deployment", provider_id:"p1",api:"chat_completions",deployment:"azure-blue",model_alias:"client-model"},
    }));
  });
  it("registers Decision with the existing Foundry provider and shows the image endpoint", async () => {
    const p = { ...props(), kind: "service" as const, providers: [{ id: "p1", name: "Production", enabled: true }] };
    const user = userEvent.setup();
    render(<FoundryEditor {...p}/>);
    fill("Name", "decision");
    await user.selectOptions(screen.getByLabelText("Foundry connection"), "p1");
    await user.selectOptions(screen.getByLabelText("Integration mode"), "microsoft_decision");
    expect(screen.queryByLabelText("Agent name")).toBeNull();
    expect(screen.getByText("assets")).toBeTruthy();
    expect(screen.getByText(/default to 10 MiB/)).toBeTruthy();
    expect(screen.getByText(/services\/NAME\/systemone/)).toBeTruthy();
    await act(async () => submit());
    expect(p.onSave.mock.calls[0][0]).not.toHaveProperty("max_body_bytes");
    expect(p.onSave).toHaveBeenCalledWith(expect.objectContaining({
      route_pattern: "/services/decision/*", allowed_methods: ["POST"],
      foundry: { mode: "microsoft_decision", provider_id: "p1" },
    }));
  });
  it("edits an agent binding independently of route authentication and restores optional version",async()=>{
    const p={...props(),kind:"service" as const,providers:[{id:"p1",name:"Production",enabled:true}]};const user=userEvent.setup();
    render(<FoundryEditor {...p} record={{name:"research",foundry:{mode:"registered_agent",provider_id:"p1",agent_name:"agent",agent_version:"2"}}}/>);
    expect(screen.queryByLabelText("Name")).toBeNull();expect(screen.queryByLabelText("Caller authentication")).toBeNull();fill("Agent version (optional)","");await act(async()=>submit());expect(p.onSave).toHaveBeenLastCalledWith({foundry:{mode:"registered_agent",provider_id:"p1",agent_name:"agent",agent_version:null}});
    await user.click(screen.getByRole("button",{name:"Cancel"}));expect(p.onClose).toHaveBeenCalledTimes(2);
    await user.click(screen.getByRole("button",{name:"Close dialog"}));expect(p.onClose).toHaveBeenCalledTimes(3);
  });
  it("mounts and removes the standalone dialog",async()=>{
    const p=props();let close;await act(async()=>{close=mountFoundryEditor(p)});expect(screen.getByRole("dialog")).toBeTruthy();await act(async()=>close());expect(screen.queryByRole("dialog")).toBeNull();
  });
});

import { FoundryCheck, mountFoundryCheck, type FoundryCheckResult } from "../crates/gateway-api/admin-ui/src/react/foundry-check";
describe("Foundry connection verification", () => {
  const result: FoundryCheckResult = { provider_id:"p1", configuration_revision:1, checked_at:"2026-09-20T10:00:00Z", instance_id:"gateway-instance-1", identity_method:"workload_identity", identity:{status:"passed",code:"token_acquired",message:"Fresh Azure token acquired.",http_status:null}, project:{status:"passed",code:"project_read_verified",message:"Project read verified; invocation not tested.",http_status:200} };
  it("runs only on request, shows stages and instance, clears stale results on retry", async () => {
    const user=userEvent.setup(); const close=vi.fn(); const onCheck=vi.fn().mockResolvedValue(result);
    render(<FoundryCheck name="Production Foundry" onCheck={onCheck} onClose={close}/>);
    expect(onCheck).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button",{name:"Check connection"}));
    expect(await screen.findByText("Fresh Azure token acquired.")).toBeTruthy();
    expect(screen.getByText(/Gateway instance: gateway-instance-1/)).toBeTruthy();
    expect(screen.getByText("Verified · HTTP 200")).toBeTruthy();
    let resolve!: (r:FoundryCheckResult)=>void;
    onCheck.mockImplementationOnce(()=>new Promise(r=>{resolve=r;}));
    await user.click(screen.getByRole("button",{name:"Check again"}));
    expect(screen.queryByText("Fresh Azure token acquired.")).toBeNull();
    expect(screen.getByRole("button",{name:"Checking…"}).hasAttribute("disabled")).toBe(true);
    await user.keyboard("{Escape}"); expect(close).not.toHaveBeenCalled();
    await act(async()=>resolve({...result,project:{status:"inconclusive",code:"project_read_forbidden",message:"Read permission denied; invocation is unverified.",http_status:403}}));
    expect(screen.getByText("Not verified · HTTP 403")).toBeTruthy();
    await user.click(screen.getByRole("button",{name:"Close"}));expect(close).toHaveBeenCalledOnce();
  });
  it("keeps identity failure, skipped probe and request failure distinct",async()=>{
    const user=userEvent.setup();const close=vi.fn();
    const onCheck=vi.fn().mockResolvedValueOnce({...result,identity:{status:"failed",code:"workload_token_missing",message:"Configure the pod workload token.",http_status:null},project:{status:"skipped",code:"identity_required",message:"Fix identity and retry.",http_status:null}}).mockRejectedValueOnce(new Error("private diagnostic"));
    render(<FoundryCheck name="Connection" onCheck={onCheck} onClose={close}/>);
    await user.click(screen.getByRole("button",{name:"Check connection"}));
    expect(screen.getByText("Failed")).toBeTruthy(); expect(screen.getByText("Not checked")).toBeTruthy();
    await user.click(screen.getByRole("button",{name:"Check again"}));
    expect(screen.getByRole("alert").textContent).toContain("provider-management permission");expect(screen.queryByText("private diagnostic")).toBeNull();
    await user.keyboard("{Escape}");expect(close).toHaveBeenCalledOnce();
  });
  it("mounts and unmounts its own dialog",async()=>{
    await act(async()=>{mountFoundryCheck({name:"Connection",onCheck:vi.fn()});});
    await userEvent.setup().click(screen.getByRole("button",{name:"Close"}));expect(screen.queryByRole("dialog")).toBeNull();
  });
});

import { ProviderCreate, mountProviderCreate } from "../crates/gateway-api/admin-ui/src/react/provider-create";
describe("unified provider creation", () => {
  const props = () => ({onSave:vi.fn().mockResolvedValue(undefined),onClose:vi.fn()});
  const picker = () => screen.getByRole("combobox",{name:"Provider"});
  const choose = async (user: ReturnType<typeof userEvent.setup>, label: string) => {
    await user.click(picker());
    await user.click(await screen.findByRole("option",{name:label}));
  };
  const fill = (label:string,value:string) => fireEvent.change(screen.getByLabelText(label),{target:{value}});
  const submit = () => fireEvent.submit(screen.getByRole("button",{name:"Save provider"}).closest("form")!);
  const common = () => {fill("Name","Production");fill("Endpoint","http://localhost:4000");};
  it("starts with an unselected provider and reveals connection settings after a choice",async()=>{
    const p=props();const user=userEvent.setup();render(<ProviderCreate {...p}/>);
    expect(picker().textContent).toBe("Select a provider");
    fireEvent.submit(picker().closest("form")!);
    expect(p.onSave).not.toHaveBeenCalled();
    expect(screen.queryByLabelText("Name")).toBeNull();
    expect(screen.queryByRole("button",{name:"Save provider"})).toBeNull();
    expect(screen.queryByText("Deployment setup")).toBeNull();
    picker().focus();
    await user.keyboard("{Enter}");
    const options = within(await screen.findByRole("listbox"));
    const marks = ["OpenAI","Anthropic","Azure Foundry","vLLM","SGLang","Ollama","LiteLLM","Internal service"].map(name => {
      const image = options.getByRole("option",{name}).querySelector("img");
      expect(image?.alt).toBe("");
      return image?.src;
    });
    expect(marks.every(mark => mark?.startsWith("data:image/svg+xml"))).toBe(true);
    expect(new Set(marks).size).toBe(8);
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(p.onClose).not.toHaveBeenCalled();
    await waitFor(() => expect(document.activeElement).toBe(picker()));
    await choose(user, "LiteLLM");
    expect((screen.getByLabelText("Name") as HTMLInputElement).required).toBe(true);
    expect((screen.getByLabelText("Endpoint") as HTMLInputElement).required).toBe(true);
    common();await userEvent.setup().click(screen.getByLabelText("Enabled"));
    await act(async()=>submit());expect(p.onSave).toHaveBeenCalledWith({provider:"litellm",service_name:"litellm",name:"Production",base_url:"http://localhost:4000",enabled:false,credential_header_mode:"authorization_bearer",credential_header_name:null,credential_header_value_format:"raw"});
    expect(p.onClose).toHaveBeenCalledOnce();
  });
  it("previews deployment namespaces and passes an edited service name to Gateway", async () => {
    const p = props();
    const user = userEvent.setup();
    render(<ProviderCreate {...p} />);
    expect(screen.queryByLabelText("Service name")).toBeNull();
    for (const [label, slug] of [["vLLM", "vllm"], ["SGLang", "sglang"], ["Ollama", "ollama"], ["LiteLLM", "litellm"]]) {
      await choose(user, label);
      expect((screen.getByLabelText("Service name") as HTMLInputElement).value).toBe(slug);
      expect(screen.getByText(`/services/${slug}/*`)).toBeTruthy();
    }
    await choose(user, "Ollama");
    common();
    fill("Service name", "ollama-dev");
    expect(screen.getByText("/services/ollama-dev/*")).toBeTruthy();
    await act(async () => submit());
    expect(p.onSave).toHaveBeenCalledWith(expect.objectContaining({ provider: "ollama", service_name: "ollama-dev" }));
    await choose(user, "OpenAI");
    expect(screen.queryByLabelText("Service name")).toBeNull();
  });
  it("saves native upstreams with their own API keys and scopes passthrough to LiteLLM",async()=>{
    const p=props();const user=userEvent.setup();const onOpenLiteLlmSettings=vi.fn();
    render(<ProviderCreate {...p} onOpenLiteLlmSettings={onOpenLiteLlmSettings}/>);
    expect(screen.queryByRole("button",{name:"Open LiteLLM routing"})).toBeNull();
    await choose(user,"OpenAI");
    expect((screen.getByLabelText("Endpoint") as HTMLInputElement).value).toBe("https://api.openai.com");
    expect((screen.getByLabelText("API key") as HTMLInputElement).required).toBe(true);
    expect(screen.queryByLabelText("Default credential (optional)")).toBeNull();
    fill("Name","OpenAI");fill("API key","openai-fixture");
    await act(async()=>submit());
    expect(p.onSave).toHaveBeenLastCalledWith({provider:"openai-compatible",name:"OpenAI",base_url:"https://api.openai.com",enabled:true,credential:"openai-fixture"});
    await choose(user,"Anthropic");
    expect((screen.getByLabelText("Endpoint") as HTMLInputElement).value).toBe("https://api.anthropic.com");
    expect((screen.getByLabelText("API key") as HTMLInputElement).value).toBe("");
    expect(screen.queryByLabelText("Credential mode")).toBeNull();
    fill("Name","Anthropic");fill("API key","anthropic-fixture");
    await act(async()=>submit());
    expect(p.onSave).toHaveBeenLastCalledWith({provider:"anthropic",name:"Anthropic",base_url:"https://api.anthropic.com",enabled:true,credential:"anthropic-fixture"});
    await choose(user,"LiteLLM");
    await user.click(screen.getByRole("button",{name:"Open LiteLLM routing"}));
    expect(onOpenLiteLlmSettings).toHaveBeenCalledOnce();
    expect(p.onSave).toHaveBeenCalledTimes(2);
  });
  it("supports custom headers and clears credentials when switching provider types",async()=>{
    const p=props();const user=userEvent.setup();render(<ProviderCreate {...p}/>);
    await choose(user,"LiteLLM");common();
    fill("Default credential (optional)","do-not-carry-over");await user.selectOptions(screen.getByLabelText("Credential mode"),"custom_header");fill("Custom header","x-litellm-key");
    await choose(user,"Internal service");
    expect((screen.getByLabelText("Default credential (optional)") as HTMLInputElement).value).toBe("");
    expect(screen.queryByLabelText("Custom header")).toBeNull();
    await user.selectOptions(screen.getByLabelText("Credential mode"),"custom_header");common();
    expect((screen.getByLabelText("Custom header") as HTMLInputElement).required).toBe(true);
    fill("Default credential (optional)"," preserve whitespace ");fill("Custom header","x-service-key");await user.selectOptions(screen.getByLabelText("Header value"),"bearer");
    await act(async()=>submit());expect(p.onSave).toHaveBeenLastCalledWith(expect.objectContaining({provider:"internal-service",enabled:true,credential:" preserve whitespace ",credential_header_mode:"custom_header",credential_header_name:"x-service-key",credential_header_value_format:"bearer"}));
    await user.selectOptions(screen.getByLabelText("Credential mode"),"authorization_bearer");expect(screen.queryByLabelText("Custom header")).toBeNull();
    await act(async()=>submit());expect(p.onSave.mock.lastCall![0].credential_header_name).toBeNull();
  });
  it("creates Azure identities without generic credentials or stale hidden fields",async()=>{
    const p=props();const user=userEvent.setup();render(<ProviderCreate {...p}/>);
    await choose(user,"LiteLLM");fill("Default credential (optional)","generic-secret");
    await choose(user,"Azure Foundry");
    expect(screen.queryByLabelText("Credential mode")).toBeNull();expect(screen.queryByLabelText("Default credential (optional)")).toBeNull();
    fill("Name","Production");fill("Project endpoint","https://account.services.ai.azure.com/api/projects/demo");fill("Tenant ID","tenant");fill("Client ID","client");
    await act(async()=>submit());expect(p.onSave.mock.lastCall![0]).toEqual({provider:"azure-foundry",name:"Production",base_url:"https://account.services.ai.azure.com/api/projects/demo",enabled:true,foundry:{method:"workload_identity",tenant_id:"tenant",client_id:"client"}});
    await user.selectOptions(screen.getByLabelText("Azure identity"),"client_secret");expect((screen.getByLabelText("Client secret") as HTMLInputElement).required).toBe(true);fill("Client secret"," azure-secret ");
    await act(async()=>submit());expect(p.onSave.mock.lastCall![0]).toMatchObject({credential:" azure-secret ",foundry:{method:"client_secret"}});
    await user.selectOptions(screen.getByLabelText("Azure identity"),"managed_identity");fill("Client ID (optional)","");
    expect(screen.queryByLabelText("Tenant ID")).toBeNull();expect(screen.queryByLabelText("Client secret")).toBeNull();
    await act(async()=>submit());expect(p.onSave.mock.lastCall![0]).toMatchObject({foundry:{method:"managed_identity",tenant_id:null,client_id:null}});expect(p.onSave.mock.lastCall![0]).not.toHaveProperty("credential");
    await choose(user,"LiteLLM");
    expect(screen.queryByLabelText("Azure identity")).toBeNull();expect((screen.getByLabelText("Default credential (optional)") as HTMLInputElement).value).toBe("");
  });
  it("shows errors for correction and blocks closing or editing during a save",async()=>{
    const p=props();const user=userEvent.setup();let resolve!:()=>void;p.onSave.mockRejectedValueOnce(new Error("Endpoint is invalid.")).mockRejectedValueOnce("Try again.").mockImplementationOnce(()=>new Promise<void>(r=>{resolve=r;}));
    render(<ProviderCreate {...p}/>);await choose(user,"LiteLLM");common();await act(async()=>submit());expect(screen.getByRole("alert").textContent).toBe("Endpoint is invalid.");await act(async()=>submit());expect(screen.getByRole("alert").textContent).toBe("Try again.");
    await choose(user,"Internal service");expect(screen.queryByRole("alert")).toBeNull();common();await act(async()=>submit());
    expect((screen.getByRole("button",{name:"Saving…"}) as HTMLButtonElement).disabled).toBe(true);
    expect((picker() as HTMLButtonElement).disabled).toBe(true);
    await user.keyboard("{Escape}");expect(p.onClose).not.toHaveBeenCalled();await act(async()=>resolve());expect(p.onClose).toHaveBeenCalledOnce();
    await user.click(screen.getByRole("button",{name:"Close"}));expect(p.onClose).toHaveBeenCalledTimes(2);await user.keyboard("{Escape}");expect(p.onClose).toHaveBeenCalledTimes(3);
  });
  const launcher = () => {
    const view = new AbortController();
    let draft: Parameters<typeof mountProviderCreate>[0]["draft"];
    const onSave = vi.fn().mockResolvedValue(undefined);
    const open = () => act(async () => {
      mountProviderCreate({ draft, onSave, signal: view.signal, onDraftChange: next => { draft = next; } });
    });
    return { open, view, onSave, draft: () => draft };
  };
  const value = (label: string) => (screen.getByLabelText(label) as HTMLInputElement).value;

  it("keeps non-secret deployment settings across Escape and clears the draft on save", async () => {
    const user = userEvent.setup();
    const editor = launcher();
    await editor.open();
    await choose(user, "vLLM");
    common();
    fill("Service name", "");
    expect(screen.getByText("/services/vllm/*")).toBeTruthy();
    fill("Service name", "inference-west");
    const warning = screen.getByText(/including management endpoints/);
    expect(screen.getByLabelText("Service name").getAttribute("aria-describedby")).toBe(warning.id);
    await user.click(screen.getByLabelText("Enabled"));
    await user.selectOptions(screen.getByLabelText("Credential mode"), "custom_header");
    fill("Custom header", "x-service-key");
    await user.selectOptions(screen.getByLabelText("Header value"), "bearer");
    const sentinel = crypto.randomUUID();
    fill("Default credential (optional)", sentinel);
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(JSON.stringify(editor.draft())).not.toContain(sentinel);
    await editor.open();
    expect(picker().textContent).toBe("vLLM");
    expect(value("Name")).toBe("Production");
    expect(value("Endpoint")).toBe("http://localhost:4000");
    expect(value("Service name")).toBe("inference-west");
    expect(screen.getByText("/services/inference-west/*")).toBeTruthy();
    expect((screen.getByLabelText("Enabled") as HTMLInputElement).checked).toBe(false);
    expect(value("Custom header")).toBe("x-service-key");
    expect(value("Header value")).toBe("bearer");
    expect(value("Default credential (optional)")).toBe("");
    await act(async () => submit());
    expect(editor.onSave).toHaveBeenCalledOnce();
    expect(editor.onSave.mock.calls[0][0]).not.toHaveProperty("credential");
    expect(editor.draft()).toBeUndefined();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("clears Foundry credentials on close and only discards after confirmation", async () => {
    const user = userEvent.setup();
    const editor = launcher();
    await editor.open();
    await choose(user, "Azure Foundry");
    fill("Name", "Research");
    fill("Project endpoint", "https://demo.services.ai.azure.com/api/projects/research");
    await user.selectOptions(screen.getByLabelText("Azure identity"), "client_secret");
    fill("Tenant ID", "tenant");
    fill("Client ID", "client");
    const sentinel = crypto.randomUUID();
    fill("Client secret", sentinel);
    await user.click(screen.getByRole("button", { name: "Close dialog" }));
    expect(JSON.stringify(editor.draft())).not.toContain(sentinel);
    await editor.open();
    expect(value("Tenant ID")).toBe("tenant");
    expect(value("Client ID")).toBe("client");
    expect(value("Azure identity")).toBe("client_secret");
    expect(value("Client secret")).toBe("");
    await user.click(screen.getByRole("button", { name: "Discard draft" }));
    await act(async () => fireEvent.submit(screen.getByRole("button", { name: "Discard" }).closest("form")!));
    expect(editor.onSave).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Keep editing" }));
    expect(value("Name")).toBe("Research");
    await user.click(screen.getByRole("button", { name: "Discard draft" }));
    await user.click(screen.getByRole("button", { name: "Discard" }));
    expect(editor.draft()).toBeUndefined();
    expect(editor.onSave).not.toHaveBeenCalled();
    await editor.open();
    expect(picker().textContent).toBe("Select a provider");
    await user.click(screen.getByRole("button", { name: "Cancel" }));
  });

  it("drops credential-bearing URLs and avoids reusing a draft for another provider", async () => {
    const user = userEvent.setup();
    const editor = launcher();
    await editor.open();
    await choose(user, "OpenAI");
    fill("Name", "Example");
    const sentinel = crypto.randomUUID();
    fill("Endpoint", "https://example.test?token=" + sentinel);
    fill("API key", sentinel);
    await user.click(screen.getByRole("button", { name: "Close" }));
    expect(JSON.stringify(editor.draft())).not.toContain(sentinel);
    await editor.open();
    expect(value("Name")).toBe("Example");
    expect(value("Endpoint")).toBe("");
    expect(value("API key")).toBe("");
    await choose(user, "Anthropic");
    expect(value("Name")).toBe("");
    expect(value("Endpoint")).toBe("https://api.anthropic.com");
    await user.keyboard("{Escape}");
  });

  it("unmounts the drawer on confirmed navigation without retaining the discarded draft", async () => {
    const editor = launcher();
    await editor.open();
    await choose(userEvent.setup(), "OpenAI");
    fill("Name", "Example");
    await act(async () => editor.view.abort());
    expect(editor.draft()).toBeUndefined();
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});


describe("Accessa user token forwarding", () => {
  it("starts disabled, exposes the default header, and keeps a custom name when disabled", async () => {
    const user = userEvent.setup();
    const {container} = render(<form><UserTokenForwarding initial={null} /></form>);
    const checkbox = screen.getByRole("checkbox", {name:"Forward verified user token"});
    const header = screen.getByRole("textbox", {name:"User token header"});
    expect((checkbox as HTMLInputElement).checked).toBe(false);
    expect((header as HTMLInputElement).value).toBe("x-access-token");
    await user.clear(header);
    await user.type(header,"x-delegated-identity");
    await user.click(checkbox);
    expect(new FormData(container.querySelector("form")!).has("forward_user_token")).toBe(true);
    await user.click(checkbox);
    const data = new FormData(container.querySelector("form")!);
    expect(data.has("forward_user_token")).toBe(false);
    expect(data.get("user_token_header")).toBe("x-delegated-identity");
  });
  it("identifies a reserved header and clears the error for a custom name", async () => {
    const user = userEvent.setup();
    render(<UserTokenForwarding initial={null} />);
    const header = screen.getByRole("textbox", {name:"User token header"}) as HTMLInputElement;
    await user.clear(header);
    await user.type(header,"Authorization");
    expect(header.checkValidity()).toBe(false);
    expect(screen.getByRole("alert").textContent).toContain("cannot replace authentication");
    await user.clear(header);
    await user.type(header,"x-employee-identity");
    expect(header.checkValidity()).toBe(true);
    expect(screen.queryByRole("alert")).toBeNull();
  });
  it("does not let hidden Accessa fields block an ordinary service submission", () => {
    const {container} = render(<form><fieldset disabled><UserTokenForwarding initial={{enabled:true,header:""}} /></fieldset></form>);
    const form = container.querySelector("form")!;
    expect(form.checkValidity()).toBe(true);
    expect(new FormData(form).has("user_token_header")).toBe(false);
  });
  it("restores saved forwarding configuration without a token input", () => {
    const {container} = render(<form><UserTokenForwarding initial={{enabled:true,header:"x-employee-identity"}} /></form>);
    expect((screen.getByRole("checkbox", {name:"Forward verified user token"}) as HTMLInputElement).checked).toBe(true);
    const data = new FormData(container.querySelector("form")!);
    expect(data.get("user_token_header")).toBe("x-employee-identity");
    expect(data.get("user_token_configured")).toBe("true");
    expect(container.querySelector('input[type="password"]')).toBeNull();
  });
  it("mounts forwarding configuration and only releases its React root when its host is removed", async () => {
    for (const configured of [false, true]) {
      const host = document.createElement("div");
      if (configured) host.dataset.userTokenForwarding = JSON.stringify({ enabled: true, header: "x-employee-identity" });
      document.body.append(host);
      await act(async () => { mountUserTokenForwarding(host); });
      expect((within(host).getByRole("checkbox", { name: "Forward verified user token" }) as HTMLInputElement).checked).toBe(configured);
      const marker = document.createElement("span");
      await act(async () => { document.body.append(marker); });
      expect(host.childElementCount).toBeGreaterThan(0);
      await act(async () => { host.remove(); });
      await waitFor(() => expect(host.childElementCount).toBe(0));
      marker.remove();
    }
  });
});

describe("Gateway customer usage", () => {
  const props = () => ({
    projectId: "research", keyId: null as string | null,
    from: "2026-11-12T23:00:00Z", to: "2026-11-13T04:00:00Z",
    api: vi.fn(), onExport: vi.fn(), onCopyExport: vi.fn(), onShowLiteLlmSpend: vi.fn(),
  });
  const load = () => fireEvent.click(screen.getByRole("button", { name: "Load customer usage" }));
  const nativePath = "/admin-ui/admin/usage/customers";
  const page = {
    customers: [
      { customer_id: "account.one", requests: 5, total_tokens: 120, recorded_cost_usd: 0.00001234, requests_with_cost: 5 },
      { customer_id: "account.two", requests: 2, total_tokens: null, recorded_cost_usd: null, requests_with_cost: 0 },
    ],
    next_after: "cursor+value",
  };
  const empty = { customers: [], next_after: null };

  it("requires an applied scope and pages through tagged usage with the same filters", async () => {
    const p = props();
    p.api.mockResolvedValueOnce({ litellm: false }).mockResolvedValueOnce(page)
      .mockResolvedValueOnce(empty).mockResolvedValueOnce(page);
    const view = render(<CustomerUsage {...p} projectId={null} />);
    expect(screen.getByText(/Select a project or virtual key/)).toBeTruthy();
    expect(p.api).not.toHaveBeenCalled();

    view.rerender(<CustomerUsage {...p} keyId="gateway/key" />);
    await waitFor(() => expect(p.api).toHaveBeenCalledTimes(1));
    expect(screen.queryByLabelText("Customer usage source")).toBeNull();
    fireEvent.change(screen.getByLabelText("Customer ID (exact)"), { target: { value: " account.one " } });
    load();
    const table = await screen.findByRole("table");
    expect(within(table).getByText("$0.00001234")).toBeTruthy();
    expect(within(table).getAllByText("—")).toHaveLength(2);
    const request = `${nativePath}?start_date=2026-11-12&end_date=2026-11-13&project_id=research&key_id=gateway%2Fkey&customer_id=account.one`;
    expect(p.api.mock.calls[1][0]).toBe(request);

    fireEvent.click(screen.getByRole("button", { name: "Next customer page" }));
    await screen.findByText(/No tagged requests/);
    expect(p.api.mock.calls[2][0]).toBe(`${request}&after=cursor%2Bvalue`);
    fireEvent.click(screen.getByRole("button", { name: "Previous customer page" }));
    await screen.findByRole("table");
    expect(p.api.mock.calls[3][0]).toBe(request);
    fireEvent.change(screen.getByLabelText("To (UTC day)"), { target: { value: "2026-11-14" } });
    expect(screen.queryByRole("table")).toBeNull();
  });

  it("validates filters before loading or exporting and allows retry after a read failure", async () => {
    const p = props();
    p.api.mockRejectedValueOnce(new Error("private diagnostic")).mockResolvedValueOnce(empty);
    render(<CustomerUsage {...p} />);
    const from = screen.getByLabelText("From (UTC day)");
    const id = screen.getByLabelText("Customer ID (exact)");
    fireEvent.change(from, { target: { value: "2026-11-14" } });
    load();
    expect(screen.getByRole("alert").textContent).toMatch(/1–366 inclusive UTC days/);
    fireEvent.change(from, { target: { value: "2026-11-12" } });
    fireEvent.change(id, { target: { value: "invalid id" } });
    fireEvent.click(screen.getByRole("button", { name: "Copy export curl" }));
    expect(screen.getByRole("alert").textContent).toMatch(/starting with a letter or digit/);
    expect(p.api).not.toHaveBeenCalled();
    expect(p.onCopyExport).not.toHaveBeenCalled();
    fireEvent.change(id, { target: { value: "" } });
    load();
    await screen.findByText(/Gateway customer usage is unavailable/);
    expect(screen.queryByText(/private diagnostic/)).toBeNull();
    load();
    await screen.findByText(/No tagged requests/);
  });

  it("describes the applied report scope beside both export actions as dates and customers change", async () => {
    const p = props();
    p.api.mockResolvedValue({ litellm: false });
    render(<CustomerUsage {...p} projectLabel="Research team" keyId="key-id" keyLabel="Worker (prefix)" />);
    const download = screen.getByRole("button", { name: "Export Gateway customers (CSV)" });
    const copy = screen.getByRole("button", { name: "Copy export curl" });
    const scope = document.getElementById(download.getAttribute("aria-describedby")!)!;
    expect(copy.getAttribute("aria-describedby")).toBe(scope.id);
    expect(scope.textContent).toContain("Project Research team · Key Worker (prefix) · All customers");
    expect(scope.textContent).toContain("2026-11-12 through 2026-11-13 UTC");
    expect(scope.textContent).toContain("Provider, model, status and other Usage filters do not apply");
    fireEvent.change(screen.getByLabelText("To (UTC day)"), { target: { value: "" } });
    expect(scope.textContent).toContain("Choose both UTC dates");
    fireEvent.change(screen.getByLabelText("To (UTC day)"), { target: { value: "2026-11-19" } });
    fireEvent.change(screen.getByLabelText("Customer ID (exact)"), { target: { value: " account.one " } });
    expect(scope.textContent).toContain("Customer account.one · 2026-11-12 through 2026-11-19 UTC");
    fireEvent.click(copy);
    await screen.findByText("Export curl copied.");
    expect(p.onCopyExport).toHaveBeenCalledWith(
      `${nativePath}/export.csv?start_date=2026-11-12&end_date=2026-11-19&project_id=research&key_id=key-id&customer_id=account.one`,
    );
  });

  it("exports the native scope and reports copying, failure, and cancellation", async () => {
    const p = props();
    let finish!: () => void;
    p.onExport.mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error("disk full"))
      .mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; }));
    p.onCopyExport.mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error("clipboard unavailable"));
    render(<CustomerUsage {...p} />);
    const exportButton = screen.getByRole("button", { name: "Export Gateway customers (CSV)" });
    const copyButton = screen.getByRole("button", { name: "Copy export curl" });
    const path = `${nativePath}/export.csv?start_date=2026-11-12&end_date=2026-11-13&project_id=research`;
    fireEvent.click(exportButton);
    await screen.findByText("Customer CSV saved.");
    expect(p.onExport).toHaveBeenCalledWith(path, { start_date: "2026-11-12", end_date: "2026-11-13" }, expect.any(AbortSignal));
    fireEvent.click(exportButton);
    await screen.findByText(/Export could not finish/);
    fireEvent.click(exportButton);
    fireEvent.click(screen.getByRole("button", { name: "Cancel export" }));
    expect(p.onExport.mock.lastCall![2].aborted).toBe(true);
    await act(async () => finish());
    expect(screen.getByText("Export cancelled.")).toBeTruthy();
    fireEvent.click(copyButton);
    await screen.findByText("Export curl copied.");
    expect(p.onCopyExport).toHaveBeenCalledWith(path);
    fireEvent.click(copyButton);
    await screen.findByText("Could not copy the export command.");
  });

  it("leaves native usage available when source discovery fails and cancels pending reads on disposal", async () => {
    const p = props();
    let finish!: (result: typeof empty) => void;
    p.api.mockRejectedValueOnce(new Error("lookup failed"))
      .mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    const host = document.createElement("div");
    document.body.append(host);
    let dispose!: () => void;
    try {
      await act(async () => { dispose = mountCustomerUsage(host, { ...p, keyId: "gateway-key" }); });
      await within(host).findByText("LiteLLM source availability could not be checked.");
      load();
      const [source, request] = p.api.mock.calls.map(([, options]) => options.signal);
      await act(async () => dispose());
      expect(source.aborted).toBe(true);
      expect(request.aborted).toBe(true);
      await act(async () => finish(empty));
      expect(host.childElementCount).toBe(0);
    } finally {
      host.remove();
    }
  });
});

describe("LiteLLM customer costs", () => {
  const range = { from: "2026-11-12T23:00:00Z", to: "2026-11-13T04:00:00Z" };
  const snapshot = (overrides = {}) => ({
    key_id: "gateway-key", status: "available" as const, mapping_scope: "key" as const,
    page: 1, page_size: 50, has_more: false, customers_checked: 2, customer_id: null as string | null,
    customers: [{ customer_id: '<customer&one>', spend_usd: 0.00001234, requests: 3 }, { customer_id: "customer-zero", spend_usd: 0, requests: 1 }],
    start_date: "2026-11-12", end_date: "2026-11-13", fetched_at: "2026-11-13T05:00:00Z", ...overrides,
  });
  const exportActions = { onExport: async () => {}, onCopyExport: async () => {} };
  const loadButton = () => screen.getByRole("button", { name: "Load customer costs" });
  it("uses UTC days and a bounded 30-day default for All time", () => {
    expect(customerSpendDates("2026-11-12T23:00:00-07:00", "2026-11-14T01:00:00+07:00")).toEqual({ start_date: "2026-11-13", end_date: "2026-11-13" });
    const defaults = customerSpendDates();
    expect((Date.parse(defaults.end_date) - Date.parse(defaults.start_date)) / 86400000).toBe(29);
  });
  it("loads only on request, preserves tiny and zero costs, and renders customer IDs as text", async () => {
    const api = vi.fn(async () => snapshot());
    const { container } = render(<LiteLlmCustomerSpend keyId="gateway/key" {...range} {...exportActions} api={api} />);
    expect(api).not.toHaveBeenCalled();
    expect((screen.getByLabelText("From (UTC day)") as HTMLInputElement).value).toBe("2026-11-12");
    fireEvent.click(loadButton());
    await screen.findByRole("table");
    expect(api.mock.calls[0][0]).toBe("/admin-ui/admin/keys/gateway%2Fkey/litellm-customer-spend?start_date=2026-11-12&end_date=2026-11-13&page=1&page_size=50");
    expect(screen.getByRole("rowheader", { name: '<customer&one>' })).toBeTruthy();
    expect(container.querySelector("customer")).toBeNull();
    expect(screen.getByText("$0.00001234")).toBeTruthy();
    expect(screen.getByText("$0.0000")).toBeTruthy();
    expect(screen.getByText(/including traffic outside Gateway.*other Usage filters do not apply/)).toBeTruthy();
  });
  it("distinguishes empty customer data, missing mapping, upstream unavailable, and read failure", async () => {
    const api = vi.fn()
      .mockResolvedValueOnce(snapshot({ customers: [], mapping_scope: "project" }))
      .mockResolvedValueOnce(snapshot({ status: "not_mapped", customers: [], fetched_at: null }))
      .mockResolvedValueOnce(snapshot({ status: "unavailable", customers: [], fetched_at: null }))
      .mockRejectedValueOnce(new Error("private upstream error"))
      .mockResolvedValueOnce(snapshot());
    render(<LiteLlmCustomerSpend keyId="gateway-key" {...range} {...exportActions} api={api} />);
    fireEvent.click(loadButton());
    await screen.findByText(/No activity recorded/);
    expect(screen.getByText(/Shared project mapping/)).toBeTruthy();
    expect(screen.queryByRole("table")).toBeNull();
    fireEvent.click(loadButton());
    await screen.findByText(/No enabled LiteLLM credential mapping/);
    expect(screen.queryByText(/No activity recorded/)).toBeNull();
    fireEvent.click(loadButton());
    await screen.findByText(/Customer costs unavailable/);
    fireEvent.click(loadButton());
    await screen.findByText(/permission to read the customer directory/);
    expect(screen.queryByText(/private upstream error/)).toBeNull();
    expect(screen.queryByRole("table")).toBeNull();
    fireEvent.click(loadButton());
    await screen.findByRole("table");
  });
  it("validates the inclusive range and clears old data when dates change", async () => {
    const api = vi.fn(async () => snapshot());
    render(<LiteLlmCustomerSpend keyId="gateway-key" {...range} {...exportActions} api={api} />);
    fireEvent.click(loadButton());
    await screen.findByRole("table");
    fireEvent.change(screen.getByLabelText("From (UTC day)"), { target: { value: "2025-11-12" } });
    expect(screen.queryByRole("table")).toBeNull();
    fireEvent.click(loadButton());
    expect(screen.getByText(/1–366 inclusive UTC days/)).toBeTruthy();
    expect(api).toHaveBeenCalledTimes(1);
    fireEvent.change(screen.getByLabelText("From (UTC day)"), { target: { value: "2026-11-14" } });
    fireEvent.click(loadButton());
    expect(api).toHaveBeenCalledTimes(1);
    fireEvent.change(screen.getByLabelText("From (UTC day)"), { target: { value: "2025-11-13" } });
    fireEvent.click(loadButton());
    await screen.findByRole("table");
    expect(api).toHaveBeenCalledTimes(2);
  });
  it("disables duplicate reads and aborts the request when the key panel unmounts", async () => {
    let finish!: (value: ReturnType<typeof snapshot>) => void;
    const api = vi.fn((_path: string, _options: { signal: AbortSignal }) => new Promise<ReturnType<typeof snapshot>>(resolve => { finish = resolve; }));
    const { unmount } = render(<LiteLlmCustomerSpend keyId="gateway-key" {...range} {...exportActions} api={api} />);
    fireEvent.click(loadButton());
    expect((screen.getByRole("button", { name: "Loading customer costs…" }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByLabelText("From (UTC day)") as HTMLInputElement).disabled).toBe(true);
    const signal = api.mock.calls[0][1].signal;
    unmount();
    expect(signal.aborted).toBe(true);
    await act(async () => finish(snapshot()));
  });
  it("keeps a million-customer directory to one visible page and reuses recent pages without more reads", async () => {
    const api = vi.fn(async (path: string) => {
      const params = new URL(path, "http://test").searchParams;
      const page = Number(params.get("page"));
      const size = Number(params.get("page_size"));
      return snapshot({ page, page_size: size, customers_checked: size, has_more: page * size < 1000000, customers: Array.from({ length: size }, (_, i) => ({ customer_id: `customer-${(page - 1) * size + i + 1}`, spend_usd: 1, requests: 1 })) });
    });
    render(<LiteLlmCustomerSpend keyId="gateway-key" {...range} {...exportActions} api={api} />);
    fireEvent.click(loadButton());
    await screen.findByRole("rowheader", { name: "customer-50" });
    expect(screen.getAllByRole("rowheader")).toHaveLength(50);
    expect(api).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "Next customer page" }));
    await screen.findByRole("rowheader", { name: "customer-100" });
    expect(screen.queryByRole("rowheader", { name: "customer-1" })).toBeNull();
    expect(screen.getAllByRole("rowheader")).toHaveLength(50);
    fireEvent.click(screen.getByRole("button", { name: "Previous customer page" }));
    await screen.findByRole("rowheader", { name: "customer-1" });
    expect(api).toHaveBeenCalledTimes(2);
    fireEvent.click(loadButton());
    await waitFor(() => expect(api).toHaveBeenCalledTimes(3));
  });
  it("allows Next on an empty directory page and sends an exact-ID lookup without keeping the old page", async () => {
    const api = vi.fn(async (path: string) => {
      const params = new URL(path, "http://test").searchParams;
      return params.get("customer_id") ? snapshot({ customer_id: params.get("customer_id") }) : snapshot({ customers: [], page: Number(params.get("page")), customers_checked: 50, has_more: true });
    });
    render(<LiteLlmCustomerSpend keyId="gateway-key" {...range} {...exportActions} api={api} />);
    fireEvent.click(loadButton());
    await screen.findByText(/No activity recorded/);
    fireEvent.click(screen.getByRole("button", { name: "Next customer page" }));
    await screen.findByText(/Directory page 2/);
    fireEvent.change(screen.getByRole("searchbox", { name: "Customer ID (exact)" }), { target: { value: "  customer-z  " } });
    fireEvent.click(loadButton());
    await screen.findByText("Exact customer ID: customer-z");
    const query = new URL(api.mock.calls.at(-1)![0], "http://test").searchParams;
    expect(query.get("page")).toBe("1");
    expect(query.get("customer_id")).toBe("customer-z");
    expect(screen.queryByRole("group", { name: "Customer directory pagination" })).toBeNull();
    fireEvent.change(screen.getByRole("searchbox", { name: "Customer ID (exact)" }), { target: { value: "one,two" } });
    fireEvent.click(loadButton());
    expect(screen.getByText(/without commas or control characters/)).toBeTruthy();
    expect(api).toHaveBeenCalledTimes(3);
  });
  it("expires cached pages after 30 seconds and keeps only three pages", async () => {
    const clock = vi.spyOn(Date, "now").mockReturnValue(1000);
    try {
      const api = vi.fn(async (path: string) => snapshot({ page: Number(new URL(path, "http://test").searchParams.get("page")), has_more: true }));
      render(<LiteLlmCustomerSpend keyId="gateway-key" {...range} {...exportActions} api={api} />);
      fireEvent.click(loadButton());
      await screen.findByRole("table");
      for (let page = 2; page <= 5; page += 1) {
        fireEvent.click(screen.getByRole("button", { name: "Next customer page" }));
        await screen.findByText(new RegExp(`Directory page ${page} ·`));
      }
      for (let page = 4; page >= 2; page -= 1) {
        fireEvent.click(screen.getByRole("button", { name: "Previous customer page" }));
        await screen.findByText(new RegExp(`Directory page ${page} ·`));
      }
      expect(api).toHaveBeenCalledTimes(6);
      clock.mockReturnValue(31001);
      fireEvent.click(screen.getByRole("button", { name: "Next customer page" }));
      await waitFor(() => expect(api).toHaveBeenCalledTimes(7));
    } finally { clock.mockRestore(); }
  });
  it("exports all customers independently of the current filter, supports cancellation and copies a command", async () => {
    let finish!: () => void;
    const onExport = vi.fn((_dates: { start_date: string; end_date: string }, _signal: AbortSignal) => new Promise<void>(resolve => { finish = resolve; }));
    const onCopyExport = vi.fn(async () => {});
    render(<LiteLlmCustomerSpend keyId="gateway-key" {...range} api={async () => snapshot()} onExport={onExport} onCopyExport={onCopyExport} />);
    fireEvent.change(screen.getByRole("searchbox", { name: "Customer ID (exact)" }), { target: { value: "customer-one" } });
    const download = screen.getByRole("button", { name: "Export all customers (CSV)" });
    const scope = document.getElementById(download.getAttribute("aria-describedby")!)!;
    expect(scope.textContent).toContain("Credential mapped to key gateway-key · 2026-11-12 through 2026-11-13 UTC");
    expect(scope.textContent).toContain("Customer ID, page size and other Usage filters do not apply");
    expect(scope.textContent).not.toContain("customer-one");
    fireEvent.click(download);
    expect(onExport.mock.calls[0][0]).toEqual({ start_date: "2026-11-12", end_date: "2026-11-13" });
    expect(onExport.mock.calls[0][1].aborted).toBe(false);
    expect((loadButton() as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Cancel export" }));
    expect(onExport.mock.calls[0][1].aborted).toBe(true);
    await act(async () => finish());
    expect(screen.getByText("Export cancelled.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Copy export curl" }));
    await screen.findByText(/Export curl copied/);
    expect(onCopyExport).toHaveBeenCalledWith({ start_date: "2026-11-12", end_date: "2026-11-13" });
  });
  it("applies changed end dates and page sizes without retaining earlier rows and rejects oversized customer IDs", async () => {
    const api = vi.fn(async (path: string) => {
      const params = new URL(path, "http://test").searchParams;
      return snapshot({ end_date: params.get("end_date"), page_size: Number(params.get("page_size")), fetched_at: null });
    });
    render(<LiteLlmCustomerSpend keyId="gateway-key" {...range} {...exportActions} api={api} />);
    fireEvent.click(loadButton());
    await screen.findByRole("table");
    fireEvent.change(screen.getByLabelText("To (UTC day)"), { target: { value: "2026-11-14" } });
    expect(screen.queryByRole("table")).toBeNull();
    fireEvent.change(screen.getByRole("combobox", { name: "Customers per page" }), { target: { value: "100" } });
    fireEvent.click(loadButton());
    await screen.findByRole("table");
    const query = new URL(api.mock.calls.at(-1)![0], "http://test").searchParams;
    expect(query.get("page_size")).toBe("100");
    expect(query.get("end_date")).toBe("2026-11-14");
    expect(screen.getByText(/Key mapping · 2026-11-12 through 2026-11-14/).textContent).not.toContain("Retrieved");
    fireEvent.change(screen.getByRole("searchbox", { name: "Customer ID (exact)" }), { target: { value: "é".repeat(513) } });
    fireEvent.click(loadButton());
    expect(screen.getByText(/up to 1,024 bytes/)).toBeTruthy();
    expect(api).toHaveBeenCalledTimes(2);
  });
  it("keeps an empty exact-customer result distinct from an empty directory page", async () => {
    render(<LiteLlmCustomerSpend keyId="gateway-key" {...range} {...exportActions} api={async () => snapshot({ customer_id: "missing-customer", customers: [] })} />);
    fireEvent.change(screen.getByRole("searchbox", { name: "Customer ID (exact)" }), { target: { value: "missing-customer" } });
    fireEvent.click(loadButton());
    await screen.findByText(/No activity recorded for this customer/);
    expect(screen.queryByRole("table")).toBeNull();
    expect(screen.queryByRole("group", { name: "Customer directory pagination" })).toBeNull();
  });
  it("validates bounded dates before starting an all-customer export or copying its command", async () => {
    const onExport = vi.fn(async () => {});
    const onCopyExport = vi.fn(async () => {});
    render(<LiteLlmCustomerSpend keyId="gateway-key" {...range} api={async () => snapshot()} onExport={onExport} onCopyExport={onCopyExport} />);
    fireEvent.change(screen.getByLabelText("To (UTC day)"), { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Export all customers (CSV)" }));
    expect(screen.getByText(/1–366 inclusive UTC days/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Copy export curl" }));
    expect(onExport).not.toHaveBeenCalled();
    expect(onCopyExport).not.toHaveBeenCalled();
  });
  it("distinguishes a saved export, a cancelled file picker, and failures that require retry or curl", async () => {
    const onExport = vi.fn()
      .mockResolvedValueOnce(undefined)
      .mockRejectedValueOnce(new DOMException("File picker dismissed", "AbortError"))
      .mockRejectedValueOnce(new Error("private upstream failure"))
      .mockRejectedValueOnce(new DOMException("File access unavailable", "NotAllowedError"));
    render(<LiteLlmCustomerSpend keyId="gateway-key" {...range} api={async () => snapshot()} onExport={onExport} onCopyExport={async () => {}} />);
    const start = () => fireEvent.click(screen.getByRole("button", { name: "Export all customers (CSV)" }));
    start();
    await screen.findByText("All-customer CSV saved.");
    expect(screen.queryByRole("button", { name: "Cancel export" })).toBeNull();
    start();
    await screen.findByText("Export cancelled.");
    start();
    await screen.findByText(/Export failed. No completed file was saved/);
    expect(screen.queryByText(/private upstream failure/)).toBeNull();
    start();
    await waitFor(() => expect((screen.getByRole("button", { name: "Export all customers (CSV)" }) as HTMLButtonElement).disabled).toBe(false));
    expect(onExport).toHaveBeenCalledTimes(4);
    expect(screen.getByText(/use Copy export curl if this browser cannot stream files/)).toBeTruthy();
  });
  it("shows clipboard failures without exposing private errors and lets copying recover", async () => {
    const onCopyExport = vi.fn().mockRejectedValueOnce(new Error("private clipboard details")).mockResolvedValueOnce(undefined);
    render(<LiteLlmCustomerSpend keyId="gateway-key" {...range} api={async () => snapshot()} onExport={async () => {}} onCopyExport={onCopyExport} />);
    fireEvent.click(screen.getByRole("button", { name: "Copy export curl" }));
    await screen.findByText(/Could not copy the export command/);
    expect(screen.queryByText(/private clipboard details/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Copy export curl" }));
    await screen.findByText(/Export curl copied/);
    expect(onCopyExport).toHaveBeenCalledTimes(2);
  });
  it("mounts and disposes a customer panel once, aborting pending reads and exports before late failures settle", async () => {
    const host = document.createElement("div");
    document.body.append(host);
    let rejectRead!: (error: Error) => void;
    let rejectExport!: (error: Error) => void;
    const api = vi.fn((_path: string, _options: { signal: AbortSignal }) => new Promise<ReturnType<typeof snapshot>>((_, reject) => { rejectRead = reject; }));
    const onExport = vi.fn((_dates: { start_date: string; end_date: string }, _signal: AbortSignal) => new Promise<void>((_, reject) => { rejectExport = reject; }));
    let dispose!: () => void;
    await act(async () => { dispose = mountLiteLlmCustomerSpend(host, { keyId: "gateway-key", ...range, api, onExport, onCopyExport: async () => {} }); });
    fireEvent.click(loadButton());
    fireEvent.click(screen.getByRole("button", { name: "Export all customers (CSV)" }));
    const readSignal = api.mock.calls[0][1].signal;
    const exportSignal = onExport.mock.calls[0][1];
    await act(async () => { dispose(); dispose(); });
    expect(readSignal.aborted).toBe(true);
    expect(exportSignal.aborted).toBe(true);
    expect(host.childElementCount).toBe(0);
    await act(async () => { rejectRead(new Error("late read failure")); rejectExport(new Error("late export failure")); });
    expect(screen.queryByText(/Customer costs unavailable|Export failed/)).toBeNull();
    host.remove();
  });
});

describe("Gateway customer usage sources", () => {
  const props = () => ({ projectId: "project-1", keyId: null as string | null, from: "2026-06-02T00:00:00Z", to: "2026-06-02T12:00:00Z", onExport: vi.fn().mockResolvedValue(undefined), onCopyExport: vi.fn().mockResolvedValue(undefined), onShowLiteLlmSpend: vi.fn() });

  it("loads and exports native customer usage without LiteLLM", async () => {
    const p = props();
    const user = userEvent.setup();
    const api = vi.fn().mockResolvedValue({customers:[{customer_id:"tenant-a",requests:2,total_tokens:7,recorded_cost_usd:null,requests_with_cost:0}],next_after:"tenant-a"});
    render(<CustomerUsage {...p} api={api} />);
    expect(screen.queryByLabelText("Customer usage source")).toBeNull();
    expect(api).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", {name:"Load customer usage"}));
    expect(await screen.findByRole("rowheader", {name:"tenant-a"})).toBeTruthy();
    expect(screen.getByText("—")).toBeTruthy();
    expect(api.mock.lastCall?.[0]).toContain("project_id=project-1");
    await user.click(screen.getByRole("button", {name:"Next customer page"}));
    expect(api.mock.lastCall?.[0]).toContain("after=tenant-a");
    await user.type(screen.getByLabelText("Customer ID (exact)"), "tenant-a");
    await user.click(screen.getByRole("button", {name:"Export Gateway customers (CSV)"}));
    expect(p.onExport.mock.lastCall?.[0]).toContain("/usage/customers/export.csv?");
    expect(p.onExport.mock.lastCall?.[0]).toContain("customer_id=tenant-a");
    expect(p.onExport.mock.lastCall?.[0]).not.toContain("after=");
  });

  it("keeps LiteLLM reads and exports scoped to the selected key", async () => {
    const p = props();
    const user = userEvent.setup();
    const api = vi.fn().mockResolvedValueOnce({litellm:true}).mockResolvedValueOnce({status:"unavailable"});
    render(<CustomerUsage {...p} keyId="gateway/key" api={api} />);
    const source = await screen.findByLabelText("Customer usage source");
    expect((source as HTMLSelectElement).value).toBe("gateway");
    await user.selectOptions(source, "litellm");
    await user.click(screen.getByRole("button", {name:"Load customer costs"}));
    expect(await screen.findByText(/Customer costs unavailable/)).toBeTruthy();
    expect(api.mock.lastCall?.[0]).toContain("/keys/gateway%2Fkey/litellm-customer-spend?");
    expect((source as HTMLSelectElement).value).toBe("litellm");
    expect(screen.queryByRole("button", {name:"Load customer usage"})).toBeNull();
    await user.click(screen.getByRole("button", { name: "View LiteLLM reported spend" }));
    expect(p.onShowLiteLlmSpend).toHaveBeenCalledOnce();
    await user.click(screen.getByRole("button", { name: "Export all customers (CSV)" }));
    await user.click(screen.getByRole("button", { name: "Copy export curl" }));
    await screen.findByText(/^Export curl copied\./);
    const path = "/admin-ui/admin/keys/gateway%2Fkey/litellm-customer-spend/export.csv?start_date=2026-06-02&end_date=2026-06-02";
    expect(p.onExport.mock.lastCall![0]).toBe(path);
    expect(p.onCopyExport).toHaveBeenCalledWith(path);
    await user.selectOptions(source, "gateway");
    expect(screen.getByRole("button", { name: "Load customer usage" })).toBeTruthy();
  });
});

import { BridgeEditor, mountBridgeEditor, taskAccess } from "../crates/gateway-api/admin-ui/src/react/bridge";

describe("Relayna Bridge service editor", () => {
  it("keeps legacy services opt-in and validates delegated task routing", () => {
    const { container } = render(<form><BridgeEditor saved={{}} check={vi.fn()} /></form>);
    const data = () => new FormData(container.querySelector("form")!);
    const mode = screen.getByLabelText("Task routing");
    expect(taskAccess(data())).toEqual({});
    fireEvent.change(mode, { target: { value: "tasks" } });
    expect(taskAccess(data())).toEqual({ relayna_tasks: true });
    expect(screen.getByText(/Save and enable/)).toBeTruthy();
    for (const field of ["accessa_enabled", "websocket_enabled"]) {
      const invalid = data();
      invalid.append(field, "on");
      expect(() => taskAccess(invalid)).toThrow(/Turn off/);
    }
    fireEvent.change(mode, { target: { value: "bridge" } });
    const draft = data();
    expect(() => taskAccess(draft)).toThrow(/Require Entra/);
    draft.set("endpoint_entra_mode", "required");
    expect(() => taskAccess(draft)).toThrow(/delegated scope/);
    draft.set("endpoint_scopes", " , invoke");
    expect(() => taskAccess(draft)).toThrow(/GET and POST/);
    draft.append("allowed_methods", "GET");
    expect(() => taskAccess(draft)).toThrow(/GET and POST/);
    draft.append("allowed_methods", "POST");
    expect(taskAccess(draft)).toEqual({ relayna_tasks: true, relayna_bridge: { mcp_tasks: false } });
    fireEvent.click(screen.getByLabelText("WebSocket task updates"));
    expect((screen.getByLabelText("Idle timeout (ms)") as HTMLInputElement).value).toBe("60000");
    fireEvent.click(screen.getByLabelText("Agent-facing MCP Tasks"));
    expect(data().has("bridge_mcp")).toBe(true);
  });

  it("round trips limits, handles explicit removal and never enables mounts on discovery", async () => {
    const socket = { idle_timeout_ms: 1100, max_connections: 65, max_connections_per_key: 3, max_frame_bytes: 512, max_session_duration_seconds: 120 };
    const saved = { relayna_tasks: true, relayna_bridge: { websocket: socket, mcp_tasks: false } };
    const check = vi.fn()
      .mockRejectedValueOnce(new Error("PRIVATE"))
      .mockResolvedValueOnce({ backend: "spooltail", mode: "standard", history: true, cancellation: true, mcp_eligible: true })
      .mockResolvedValueOnce({ backend: "rabbitmq_redis", mode: "interactive", history: false, cancellation: false, mcp_eligible: false });
    const { container } = render(<form><BridgeEditor saved={saved} check={check} /></form>);
    function access() {
      const data = new FormData(container.querySelector("form")!);
      data.set("endpoint_entra_mode", "required");
      data.set("endpoint_scopes", "invoke");
      for (const method of ["GET", "POST"]) data.append("allowed_methods", method);
      return taskAccess(data);
    }
    expect(access()).toEqual(saved);
    const button = screen.getByText("Check saved capabilities");
    fireEvent.click(button);
    expect((button as HTMLButtonElement).disabled).toBe(true);
    await screen.findByText(/Check service update permission/);
    expect(container.textContent).not.toContain("PRIVATE");
    fireEvent.click(button);
    await screen.findByText(/Spooltail/);
    expect(container.textContent).toContain("Profile eligible");
    expect(access()).toEqual(saved);
    fireEvent.click(button);
    await screen.findByText(/RabbitMQ/);
    expect(container.textContent).toContain("does not qualify");
    fireEvent.change(screen.getByLabelText("Connections per key"), { target: { value: "4" } });
    expect(access().relayna_bridge?.websocket?.max_connections_per_key).toBe(4);
    fireEvent.click(screen.getByLabelText("WebSocket task updates"));
    expect(access().relayna_bridge?.websocket).toBeUndefined();
    fireEvent.change(screen.getByLabelText("Task routing"), { target: { value: "generic" } });
    expect(screen.getByText(/Disable the saved service/)).toBeTruthy();
    expect(access()).toEqual({ relayna_tasks: false });
  });

  it("checks the saved registration only, respects presets and releases detached editors", async () => {
    const form = document.createElement("form");
    form.dataset.serviceName = "reports test";
    form.innerHTML = '<select name="service_type"><option>custom</option><option>accessa</option></select><div></div>';
    document.body.append(form);
    const host = form.querySelector("div")!;
    host.dataset.bridge = JSON.stringify({ relayna_tasks: true });
    const check = vi.fn().mockRejectedValue(new Error());
    act(() => mountBridgeEditor(host, check));
    await act(async () => fireEvent.click(screen.getByText("Check saved capabilities")));
    expect(check).toHaveBeenCalledWith("/admin-ui/admin/services/reports%20test/bridge/preview");
    const preset = form.querySelector("select")!;
    fireEvent.change(preset);
    expect(new FormData(form).get("task_mode")).toBe("tasks");
    fireEvent.change(preset, { target: { value: "accessa" } });
    expect(new FormData(form).get("task_mode")).toBe("generic");
    await act(async () => { form.remove(); });
    expect(host.innerHTML).toBe("");
    render(<BridgeEditor saved={{ relayna_conversation: true }} check={check} />);
    expect(screen.queryByLabelText("Task routing")).toBeNull();
  });
});
