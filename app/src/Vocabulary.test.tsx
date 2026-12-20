import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import Vocabulary from "./Vocabulary";

const DUPLICATE =
  "Folio already writes “Okafor” when it hears “ocafor”. Remove that fix first to change it.";

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockImplementation((cmd: string) => {
    switch (cmd) {
      case "get_vocabulary":
        return Promise.resolve({
          mine: [
            {
              heard: "ocafor",
              written: "Okafor",
              source: "Find & replace in “Client intake – Okafor tenancy”",
              addedAt: "2026-12-18T10:00:00Z",
            },
          ],
          organisation: [{ heard: "kind tech", written: "Kindtech" }],
          organisationTerms: 0,
        });
      case "add_vocabulary_fix":
        return Promise.reject(DUPLICATE);
      case "remove_vocabulary_fix":
        return Promise.resolve(null);
      default:
        return Promise.reject(new Error(`unexpected command ${cmd}`));
    }
  });
});

describe("Vocabulary", () => {
  it("lists your fixes and your organisation's", async () => {
    render(<Vocabulary />);

    const mine = screen.getByRole("region", { name: /Your fixes/ });
    expect(await within(mine).findByRole("rowheader", { name: "Okafor" })).toBeInTheDocument();
    expect(within(mine).getByText("ocafor")).toBeInTheDocument();

    const theirs = await screen.findByRole("region", { name: /From your organisation/ });
    expect(within(theirs).getByRole("rowheader", { name: "Kindtech" })).toBeInTheDocument();
    expect(within(theirs).getByText("kind tech")).toBeInTheDocument();
    expect(within(theirs).queryByRole("button", { name: /Remove/ })).toBeNull();
  });

  it("adding a fix Folio already has shows why it wasn't added", async () => {
    render(<Vocabulary />);
    await screen.findByRole("rowheader", { name: "Okafor" });

    fireEvent.change(screen.getByRole("textbox", { name: "Folio hears" }), {
      target: { value: "Ocafor" },
    });
    fireEvent.change(screen.getByRole("textbox", { name: "Write it as" }), {
      target: { value: "O'Kafor" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Add" }));

    expect(await screen.findByText(DUPLICATE)).toBeInTheDocument();
  });

  it("Remove takes the fix out of your vocabulary", async () => {
    render(<Vocabulary />);

    fireEvent.click(await screen.findByRole("button", { name: "Remove ocafor → Okafor" }));

    expect(invokeMock).toHaveBeenCalledWith("remove_vocabulary_fix", { heard: "ocafor" });
    await waitFor(() =>
      expect(screen.queryByRole("rowheader", { name: "Okafor" })).toBeNull(),
    );
  });
});
