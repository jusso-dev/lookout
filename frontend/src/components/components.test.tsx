import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { MemoryRouter } from "react-router";
import { ApiError } from "../api/client";
import { expectNoSeriousA11yViolations } from "../test/axe";
import { Badge } from "./Badge";
import { Button } from "./Button";
import { Checkbox } from "./Checkbox";
import { ConfirmDialog } from "./ConfirmDialog";
import { EmptyState } from "./EmptyState";
import { ErrorState } from "./ErrorState";
import { ErrorSummary } from "./ErrorSummary";
import { Input } from "./Input";
import { ExternalLink, Link } from "./Link";
import { ListInput } from "./ListInput";
import { PageHeader } from "./PageHeader";
import { Select } from "./Select";
import { Skeleton } from "./Skeleton";
import { Switch } from "./Switch";
import { Table } from "./Table";
import { Tabs } from "./Tabs";
import { ToastProvider } from "./Toast";
import { useToast } from "./toast-context";

describe("Button", () => {
  it("fires on click, Enter and Space", async () => {
    const user = userEvent.setup();
    const onClick = vi.fn();
    render(<Button onClick={onClick}>Save</Button>);
    const btn = screen.getByRole("button", { name: "Save" });
    await user.click(btn);
    btn.focus();
    await user.keyboard("{Enter}");
    await user.keyboard(" ");
    expect(onClick).toHaveBeenCalledTimes(3);
  });

  it("is busy and ignores clicks while loading, but stays focusable", async () => {
    const user = userEvent.setup();
    const onClick = vi.fn();
    render(
      <Button loading onClick={onClick}>
        Save
      </Button>,
    );
    const btn = screen.getByRole("button", { name: "Save" });
    expect(btn).toHaveAttribute("aria-busy", "true");
    expect(btn).toHaveAttribute("aria-disabled", "true");
    await user.click(btn);
    expect(onClick).not.toHaveBeenCalled();
    btn.focus();
    expect(btn).toHaveFocus();
  });

  it("disabled buttons do not fire", async () => {
    const user = userEvent.setup();
    const onClick = vi.fn();
    render(
      <Button disabled onClick={onClick}>
        Go
      </Button>,
    );
    await user.click(screen.getByRole("button", { name: "Go" }));
    expect(onClick).not.toHaveBeenCalled();
  });

  it("defaults to type=button so it never submits a form by accident", () => {
    render(<Button>Plain</Button>);
    expect(screen.getByRole("button")).toHaveAttribute("type", "button");
  });
});

describe("Link and ExternalLink", () => {
  it("renders router links and safe external links", async () => {
    render(
      <MemoryRouter>
        <Link to="/watches">Watches</Link>
        <ExternalLink href="https://example.com">Site</ExternalLink>
        <ExternalLink href="javascript:alert(1)">Bad</ExternalLink>
      </MemoryRouter>,
    );
    expect(screen.getByRole("link", { name: "Watches" })).toHaveAttribute("href", "/watches");
    const ext = screen.getByRole("link", { name: /Site/ });
    expect(ext).toHaveAttribute("rel", "noopener noreferrer");
    expect(ext).toHaveAccessibleName("Site (opens in a new tab)");
    expect(screen.queryByRole("link", { name: /Bad/ })).toBeNull();
    expect(screen.getByText("Bad")).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });
});

describe("Input", () => {
  it("links label, hint and error", async () => {
    render(<Input label="URL" hint="Full address" error="Required" required />);
    const input = screen.getByRole("textbox", { name: /URL/ });
    expect(input).toHaveAccessibleDescription("Full address Error: Required");
    expect(input).toHaveAttribute("aria-invalid", "true");
    expect(input).toBeRequired();
    await expectNoSeriousA11yViolations();
  });

  it("has no aria-invalid without an error", () => {
    render(<Input label="Name" />);
    expect(screen.getByRole("textbox", { name: "Name" })).not.toHaveAttribute("aria-invalid");
  });
});

describe("Select", () => {
  it("is a labelled native select operable by keyboard", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(
      <Select
        label="Theme"
        options={[
          { value: "a", label: "A" },
          { value: "b", label: "B" },
        ]}
        onChange={(e) => {
          onChange(e.target.value);
        }}
      />,
    );
    await user.selectOptions(screen.getByRole("combobox", { name: "Theme" }), "b");
    expect(onChange).toHaveBeenCalledWith("b");
    await expectNoSeriousA11yViolations();
  });

  it("refuses empty-string option values", () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    expect(() => render(<Select label="X" options={[{ value: "", label: "Empty" }]} />)).toThrow(
      /empty string/,
    );
  });
});

describe("Checkbox", () => {
  it("toggles with Space", async () => {
    const user = userEvent.setup();
    render(<Checkbox label="Enabled" hint="Paused watches are skipped" />);
    const box = screen.getByRole("checkbox", { name: "Enabled" });
    expect(box).toHaveAccessibleDescription("Paused watches are skipped");
    box.focus();
    await user.keyboard(" ");
    expect(box).toBeChecked();
    await expectNoSeriousA11yViolations();
  });
});

describe("Switch", () => {
  function Harness({ disabled = false }: { disabled?: boolean }) {
    const [on, setOn] = useState(false);
    return <Switch label="Notifications" checked={on} onChange={setOn} disabled={disabled} />;
  }

  it("exposes role=switch with aria-checked and toggles by keyboard", async () => {
    const user = userEvent.setup();
    render(<Harness />);
    const sw = screen.getByRole("switch", { name: "Notifications" });
    expect(sw).toHaveAttribute("aria-checked", "false");
    sw.focus();
    await user.keyboard(" ");
    expect(sw).toHaveAttribute("aria-checked", "true");
    await user.keyboard("{Enter}");
    expect(sw).toHaveAttribute("aria-checked", "false");
    await expectNoSeriousA11yViolations();
  });

  it("does not toggle when disabled", async () => {
    const user = userEvent.setup();
    render(<Harness disabled />);
    const sw = screen.getByRole("switch");
    await user.click(sw);
    expect(sw).toHaveAttribute("aria-checked", "false");
  });
});

describe("ConfirmDialog", () => {
  function Harness({ onConfirm }: { onConfirm: () => void }) {
    const [open, setOpen] = useState(false);
    return (
      <>
        <Button onClick={() => setOpen(true)}>Delete</Button>
        <ConfirmDialog
          open={open}
          destructive
          title="Delete Example?"
          description="History goes with it."
          confirmLabel="Delete watch"
          onConfirm={onConfirm}
          onCancel={() => setOpen(false)}
        />
      </>
    );
  }

  it("has a title, focuses Cancel, closes on Escape and restores focus", async () => {
    const user = userEvent.setup();
    const onConfirm = vi.fn();
    render(<Harness onConfirm={onConfirm} />);
    const trigger = screen.getByRole("button", { name: "Delete" });
    await user.click(trigger);
    const dialog = screen.getByRole("alertdialog", { name: "Delete Example?" });
    expect(dialog).toHaveAccessibleDescription("History goes with it.");
    await vi.waitFor(() => {
      expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();
    });
    await expectNoSeriousA11yViolations();

    // Native <dialog> fires "cancel" on Escape; the component routes it to onCancel.
    act(() => {
      dialog.dispatchEvent(new Event("cancel", { cancelable: true }));
    });
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(trigger).toHaveFocus();
    expect(onConfirm).not.toHaveBeenCalled();
  });

  it("calls onConfirm", async () => {
    const user = userEvent.setup();
    const onConfirm = vi.fn();
    render(<Harness onConfirm={onConfirm} />);
    await user.click(screen.getByRole("button", { name: "Delete" }));
    await user.click(screen.getByRole("button", { name: "Delete watch" }));
    expect(onConfirm).toHaveBeenCalledOnce();
  });
});

describe("Toast", () => {
  function Pusher() {
    const toast = useToast();
    return (
      <>
        <Button onClick={() => toast.push({ tone: "success", message: "Saved." })}>ok</Button>
        <Button onClick={() => toast.push({ tone: "error", message: "Failed." })}>fail</Button>
      </>
    );
  }

  it("announces success politely and errors assertively", async () => {
    const user = userEvent.setup();
    render(
      <ToastProvider>
        <Pusher />
      </ToastProvider>,
    );
    const status = screen.getByRole("status");
    const alert = screen.getByRole("alert");
    expect(status).toHaveAttribute("aria-live", "polite");
    expect(alert).toHaveAttribute("aria-live", "assertive");

    await user.click(screen.getByRole("button", { name: "ok" }));
    expect(within(status).getByText("Saved.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "fail" }));
    expect(within(alert).getByText("Failed.")).toBeInTheDocument();
    await expectNoSeriousA11yViolations();

    await user.click(within(alert).getByRole("button", { name: "Dismiss notification" }));
    expect(within(alert).queryByText("Failed.")).toBeNull();
  });

  it("auto-dismisses success toasts but keeps errors", () => {
    vi.useFakeTimers();
    try {
      render(
        <ToastProvider>
          <Pusher />
        </ToastProvider>,
      );
      act(() => {
        screen.getByRole("button", { name: "ok" }).click();
        screen.getByRole("button", { name: "fail" }).click();
      });
      act(() => {
        vi.advanceTimersByTime(10_000);
      });
      expect(screen.queryByText("Saved.")).toBeNull();
      expect(screen.getByText("Failed.")).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("Table", () => {
  it("renders a captioned table with row headers and stacked labels", async () => {
    render(
      <Table
        caption="Watches"
        columns={[
          {
            key: "n",
            label: "Name",
            header: "Name",
            rowHeader: true,
            cell: (r: { n: string; s: string }) => r.n,
          },
          { key: "s", label: "Status", header: "Status", cell: (r) => r.s },
        ]}
        rows={[
          { n: "Alpha", s: "ok" },
          { n: "Beta", s: "failing" },
        ]}
        rowKey={(r) => r.n}
      />,
    );
    const table = screen.getByRole("table", { name: "Watches" });
    expect(within(table).getAllByRole("columnheader")).toHaveLength(2);
    expect(within(table).getByRole("rowheader", { name: "Alpha" })).toHaveAttribute(
      "data-label",
      "Name",
    );
    await expectNoSeriousA11yViolations();
  });
});

describe("Badge", () => {
  it("always carries text", () => {
    render(
      <Badge tone="danger" srPrefix="Status:">
        failing
      </Badge>,
    );
    expect(screen.getByText("failing").parentElement).toHaveTextContent("Status: failing");
  });
});

describe("Tabs", () => {
  function Harness() {
    const [v, setV] = useState("a");
    return (
      <Tabs
        label="Views"
        value={v}
        onChange={setV}
        items={[
          { id: "a", label: "Inline", panel: <p>inline panel</p> },
          { id: "b", label: "Split", panel: <p>split panel</p> },
          { id: "c", label: "Raw", panel: <p>raw panel</p> },
        ]}
      />
    );
  }

  it("follows the APG tabs pattern", async () => {
    const user = userEvent.setup();
    render(<Harness />);
    const tabs = screen.getAllByRole("tab");
    expect(tabs[0]).toHaveAttribute("aria-selected", "true");
    expect(tabs[1]).toHaveAttribute("tabindex", "-1");
    await user.tab();
    expect(tabs[0]).toHaveFocus();
    await user.keyboard("{ArrowRight}");
    expect(tabs[1]).toHaveFocus();
    expect(screen.getByRole("tabpanel", { name: "Split" })).toHaveTextContent("split panel");
    await user.keyboard("{End}");
    expect(tabs[2]).toHaveFocus();
    await user.keyboard("{ArrowRight}");
    expect(tabs[0]).toHaveFocus();
    await user.keyboard("{ArrowLeft}");
    expect(tabs[2]).toHaveFocus();
    await user.keyboard("{Home}");
    expect(tabs[0]).toHaveAttribute("aria-selected", "true");
    await expectNoSeriousA11yViolations();
  });
});

describe("Skeleton, EmptyState, ErrorState, PageHeader", () => {
  it("skeleton announces loading", () => {
    render(<Skeleton label="Loading watches" />);
    expect(screen.getByRole("status")).toHaveTextContent("Loading watches");
  });

  it("empty state has a heading and action", async () => {
    render(
      <EmptyState title="No watches yet" action={<Button>Add</Button>}>
        Explain
      </EmptyState>,
    );
    expect(screen.getByRole("heading", { name: "No watches yet" })).toBeInTheDocument();
    await expectNoSeriousA11yViolations();
  });

  it("error state shows the request id and retries", async () => {
    const user = userEvent.setup();
    const onRetry = vi.fn();
    render(
      <ErrorState
        error={new ApiError({ status: 500, code: "x", message: "Boom", requestId: "req-9" })}
        onRetry={onRetry}
      />,
    );
    expect(screen.getByRole("alert")).toHaveTextContent("Boom");
    expect(screen.getByText("req-9")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Try again" }));
    expect(onRetry).toHaveBeenCalled();
  });

  it("page header renders an h1", () => {
    render(<PageHeader title="Watches" actions={<Button>Add</Button>} />);
    expect(screen.getByRole("heading", { level: 1, name: "Watches" })).toBeInTheDocument();
  });
});

describe("ErrorSummary", () => {
  it("takes focus when focusKey changes and links move focus to fields", async () => {
    const user = userEvent.setup();
    const { rerender } = render(
      <>
        <ErrorSummary errors={[{ fieldId: "f-url", message: "Enter a URL" }]} focusKey={0} />
        <input id="f-url" aria-label="URL" />
      </>,
    );
    const summary = screen.getByRole("alert");
    expect(summary).not.toHaveFocus();
    rerender(
      <>
        <ErrorSummary errors={[{ fieldId: "f-url", message: "Enter a URL" }]} focusKey={1} />
        <input id="f-url" aria-label="URL" />
      </>,
    );
    expect(summary).toHaveFocus();
    await user.click(screen.getByRole("link", { name: "Enter a URL" }));
    expect(screen.getByRole("textbox", { name: "URL" })).toHaveFocus();
  });
});

describe("ListInput", () => {
  function Harness() {
    const [v, setV] = useState<string[]>([".ad"]);
    return (
      <ListInput
        id="sel"
        label="Ignore selectors"
        itemLabel="Ignore selector"
        values={v}
        onChange={setV}
        addLabel="Add selector"
      />
    );
  }

  it("adds, edits and removes entries with accessible names", async () => {
    const user = userEvent.setup();
    render(<Harness />);
    expect(screen.getByRole("group", { name: "Ignore selectors" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Add selector" }));
    const second = await screen.findByRole("textbox", { name: "Ignore selector 2" });
    await vi.waitFor(() => {
      expect(second).toHaveFocus();
    });
    await user.type(second, ".clock");
    expect(second).toHaveValue(".clock");
    await user.click(screen.getByRole("button", { name: "Remove Ignore selector 1" }));
    expect(screen.getAllByRole("textbox")).toHaveLength(1);
    expect(screen.getByRole("textbox", { name: "Ignore selector 1" })).toHaveValue(".clock");
    await expectNoSeriousA11yViolations();
  });
});
