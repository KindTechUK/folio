import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import type { SearchHit, SessionMeta } from "./session";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import Library from "./Library";

const sessions: SessionMeta[] = [
  {
    id: "transcript-1",
    createdAt: "2026-07-08T09:00:00.000Z",
    updatedAt: "2026-07-08T10:00:00.000Z",
    audioFilename: "client-interview.m4a",
    diarized: true,
    segments: 42,
    audioAvailable: true,
    audioExists: true,
  },
  {
    id: "transcript-2",
    createdAt: "2026-07-04T09:00:00.000Z",
    updatedAt: "2026-07-04T10:00:00.000Z",
    audioFilename: "witness-statement.wav",
    diarized: false,
    segments: 18,
    audioAvailable: false,
    audioExists: false,
  },
];

// What `search_sessions` finds: nothing, unless a test says otherwise.
let found: SearchHit[] = [];

beforeEach(() => {
  invokeMock.mockReset();
  found = [];
  invokeMock.mockImplementation(async (command: string) =>
    command === "search_sessions" ? found : sessions,
  );
});

describe("Library", () => {
  it("lists transcripts with mode and audio availability", async () => {
    render(<Library onOpen={() => {}} onImport={() => {}} onRemove={async () => {}} />);

    expect(await screen.findByText("client-interview.m4a")).toBeInTheDocument();
    expect(screen.getByText("witness-statement.wav")).toBeInTheDocument();
    expect(screen.getByText("Speakers")).toBeInTheDocument();
    expect(screen.getByText("Standard")).toBeInTheDocument();
    expect(screen.getByText("Missing")).toBeInTheDocument();
  });

  it("marks a recording Folio deleted as Deleted rather than Missing", async () => {
    const deleted = { ...sessions[1]!, audioDeleted: true };
    invokeMock.mockImplementation(async () => [sessions[0], deleted]);
    render(<Library onOpen={() => {}} onImport={() => {}} onRemove={async () => {}} />);

    expect(await screen.findByText("Deleted")).toBeInTheDocument();
    expect(screen.queryByText("Missing")).not.toBeInTheDocument();
  });

  it("filters transcripts by filename", async () => {
    render(<Library onOpen={() => {}} onImport={() => {}} onRemove={async () => {}} />);
    await screen.findByText("client-interview.m4a");

    fireEvent.change(screen.getByRole("searchbox", { name: "Search transcripts" }), {
      target: { value: "witness" },
    });

    expect(screen.queryByText("client-interview.m4a")).not.toBeInTheDocument();
    expect(screen.getByText("witness-statement.wav")).toBeInTheDocument();
  });

  it("finds words said in a transcript, shows where, and opens it with them", async () => {
    found = [
      {
        id: "transcript-2",
        count: 4,
        notesCount: 1,
        first: { at: 19.4, before: "…which scheme the ", hit: "deposit", after: " was protected in?" },
      },
    ];
    const onOpen = vi.fn();
    render(<Library onOpen={onOpen} onImport={() => {}} onRemove={async () => {}} />);
    await screen.findByText("client-interview.m4a");

    fireEvent.change(screen.getByRole("searchbox", { name: "Search transcripts" }), {
      target: { value: "deposit" },
    });

    expect(await screen.findByText("At 0:19")).toBeInTheDocument();
    expect(screen.getByText("deposit", { selector: "mark" })).toBeInTheDocument();
    expect(screen.getByText("4 matches, 1 in your notes")).toBeInTheDocument();
    expect(screen.queryByText("client-interview.m4a")).not.toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith("search_sessions", { query: "deposit" });

    fireEvent.click(screen.getByTestId("open-transcript-2"));
    expect(onOpen).toHaveBeenCalledWith("transcript-2", { text: "deposit", notesOnly: false });
  });

  it("starts the import flow from the primary action", async () => {
    const onImport = vi.fn();
    render(<Library onOpen={() => {}} onImport={onImport} onRemove={async () => {}} />);
    await screen.findByText("client-interview.m4a");

    fireEvent.click(screen.getByRole("button", { name: "Import recording" }));
    expect(onImport).toHaveBeenCalledOnce();
  });
});
