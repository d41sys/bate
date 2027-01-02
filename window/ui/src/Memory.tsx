import { useEffect, useId, useRef, useState } from "react";
import { type Failure, listen, request } from "./service.ts";
import { afterSave, type Editor, filterNotes, forgetSummary, keep, kept, size, unsaved } from "./memory.ts";
import { RowMenu } from "./RowMenu.tsx";
import { dayTime } from "./times.ts";

type Note = { name: string; bytes: number; modifiedMs: number; first: string };
type ListedNote = Omit<Note, "first"> & { first?: string };
/** An earlier version of a note: when it was replaced or deleted, its size, and who replaced or deleted it. */
type Version = { id: string; atMs: number; bytes: number; by: "bot" | "user" };
/** A note that is gone, with its newest earlier version's id. */
type Deleted = { name: string; bytes: number; atMs: number; by: "bot" | "user"; id: string };
/** `revision`, of a preview only: what the service has to find again for these to be forgotten. */
type ForgetResult = { removedNotes: string[]; redactedTranscripts: number; dryRun: boolean; revision?: string };
type ForgetPreview = { text: string; removedNotes: string[]; redactedTranscripts: number; revision?: string };
const WHO = { bot: "the bot", user: "you" };
const NONE: Editor = { open: null, name: "", text: "", saved: "" };

/** Whose notes: a bot's own, or those of a project, which all its bots share. */
export function Memory({ target, title }: { target: { bot: string } | { projectId: string }; title: string }) {
  const id = "bot" in target ? `bot:${target.bot}` : `project:${target.projectId}`;
  const [notes, setNotes] = useState<Note[]>();
  // What was typed and not saved when the screen was left: it is back, and says so.
  const [draft] = useState(() => kept(id));
  const [editor, setEditor] = useState<Editor>(draft ?? NONE);
  const [restored, setRestored] = useState(!!draft);
  // The note just saved.
  const [saved, setSaved] = useState("");
  const [deleting, setDeleting] = useState("");
  // The note whose earlier versions are shown under its row, and a count that makes them load again.
  const [history, setHistory] = useState("");
  const [deleted, setDeleted] = useState<Deleted[]>([]);
  const [tick, setTick] = useState(0);
  const [filter, setFilter] = useState("");
  const [forgetText, setForgetText] = useState("");
  const [forgetPreview, setForgetPreview] = useState<ForgetPreview>();
  const [forgetBusy, setForgetBusy] = useState(false);
  const [forgetError, setForgetError] = useState("");
  const [forgetStatus, setForgetStatus] = useState("");
  // `at`: the note it came from, "" for the new one, "*" for the list.
  const [error, setError] = useState<{ at: string; text: string }>();
  const dirty = unsaved(editor);
  const heading = useId();
  const area = useRef<HTMLTextAreaElement>(null);
  const add = useRef<HTMLButtonElement>(null);
  useEffect(() => keep(id, editor), [id, editor]);

  const load = () =>
    request<{ notes: ListedNote[] }>("list_memory", target)
      .then((d) => setNotes(d.notes.map((n) => ({ ...n, first: n.first ?? "" }))))
      .then(
        () => setError(undefined),
        (e: Error) => setError({ at: "*", text: e.message }),
      )
      .then(() => request<{ notes: Deleted[] }>("list_deleted_memory", target))
      .then(
        (d) => (setDeleted(d.notes), setTick((t) => t + 1)),
        () => {},
      );
  useEffect(() => {
    void load();
    return listen((frame) => {
      if (frame.type !== "memory_changed") return;
      if ("bot" in target ? frame.bot === target.bot : frame.projectId === target.projectId) void load();
    });
  }, [id]);

  const put = (e: Editor) => (setEditor(e), setRestored(false), setSaved(""), setError(undefined));
  const read = async (n: string) => {
    try {
      const d = await request<{ text: string }>("read_memory", { ...target, name: n });
      put({ open: n, name: n, text: d.text, saved: d.text });
    } catch (e) {
      setError({ at: n, text: (e as Error).message });
    }
  };
  // The bot's own writes are not announced: this asks again.
  const reload = () => {
    void load();
    if (editor.open && !dirty) void read(editor.open);
  };
  const save = async () => {
    const { name, text } = editor;
    try {
      await request("write_memory", { ...target, name, text });
    } catch (e) {
      return setError({ at: editor.open!, text: (e as Error).message });
    }
    // The list has the note before the editor moves to its row.
    await load();
    setEditor((now) => afterSave(now, editor));
    setRestored(false);
    setError(undefined);
    setSaved(name);
    area.current?.focus();
  };
  const discard = () => {
    if (editor.open === "") {
      put(NONE);
      add.current?.focus();
    } else {
      put({ ...editor, text: editor.saved });
      area.current?.focus();
    }
  };
  const remove = async (n: string) => {
    setDeleting("");
    try {
      await request("delete_memory", { ...target, name: n });
    } catch (e) {
      return setError({ at: n, text: (e as Error).message });
    }
    if (n === editor.open) put(NONE);
    void load();
  };

  // Puts back an earlier version of a note, or a note that was deleted (its newest version). What is open is read again.
  const restore = async (n: string, version: string) => {
    try {
      await request("restore_memory_version", { ...target, name: n, version });
    } catch (e) {
      return setError({ at: n, text: (e as Error).message });
    }
    if (n === editor.open) void read(n);
    void load();
  };

  const previewForget = async () => {
    if (!("bot" in target)) return;
    const text = forgetText.trim();
    if (!text) return;
    setForgetBusy(true);
    setForgetError("");
    setForgetStatus("");
    setForgetPreview(undefined);
    try {
      const d = await request<ForgetResult>("forget_memory", { bot: target.bot, text, dryRun: true });
      setForgetPreview({ text, removedNotes: d.removedNotes, redactedTranscripts: d.redactedTranscripts, revision: d.revision });
    } catch (e) {
      setForgetError((e as Error).message);
    } finally {
      setForgetBusy(false);
    }
  };

  const confirmForget = async () => {
    if (!("bot" in target) || !forgetPreview) return;
    const { text, revision } = forgetPreview;
    setForgetBusy(true);
    setForgetError("");
    try {
      const d = await request<ForgetResult>("forget_memory", { bot: target.bot, text, dryRun: false, revision });
      if (editor.open && d.removedNotes.includes(editor.open)) put(NONE);
      setForgetText("");
      setForgetPreview(undefined);
      setForgetStatus(forgetSummary(d.removedNotes, d.redactedTranscripts, true));
      void load();
    } catch (e) {
      const { code, message } = e as Failure;
      // What was shown is not what there is now.
      if (code === "stale_revision" || code === "not_all_deleted") await previewForget();
      setForgetError(message);
    } finally {
      setForgetBusy(false);
    }
  };

  // A note opened and then gone from the folder still shows its row, so its text is not out of sight.
  const rows = notes && editor.open && !notes.some((n) => n.name === editor.open) ? [...notes, { name: editor.open, bytes: 0, modifiedMs: 0, first: "" }] : notes;
  const visible = rows ? filterNotes(rows, filter) : undefined;
  const filteredOut = !!visible && visible.length === 0 && filter.trim() !== "";
  const empty = rows?.length === 0 && editor.open !== "";
  const hint = `${heading}-hint`;
  const errorAt = (at: string) => error?.at === at && <p className="error" role="alert">{error.text}</p>;
  const form = (
    <form className="fields stack" aria-label={editor.open || "New note"} onSubmit={(e) => { e.preventDefault(); void save(); }}>
      {editor.open === "" && (
        <label>
          Name
          <input required autoFocus aria-describedby={hint} value={editor.name} onChange={(e) => setEditor({ ...editor, name: e.target.value })} />
          <small id={hint}>A file name ending in .md, at most 100 bytes, not starting with a dot, without /.</small>
        </label>
      )}
      <label>
        Text
        <textarea ref={area} autoFocus={editor.open !== ""} rows={12} value={editor.text} onChange={(e) => setEditor({ ...editor, text: e.target.value })} />
        <small>A note is at most 64 KiB.</small>
      </label>
      <div className="actions">
        <button disabled={!dirty && editor.open !== ""}>Save</button>
        {dirty && <button type="button" onClick={discard}>Discard changes</button>}
        <span className="note" role="status">{saved !== "" && saved === editor.open && !dirty ? "Saved" : ""}</span>
        {dirty && <span className="note">Unsaved{restored ? ", kept from before you left this tab" : ""}. Save or discard before opening another note.</span>}
      </div>
      {errorAt(editor.open!)}
    </form>
  );

  return (
    <section aria-labelledby={heading}>
      <div className="head">
        <div className="what">
          <h2 id={heading}>{title}</h2>
          <small>{"bot" in target ? "Only this bot reads them, at the start of every turn." : "Every bot in this project reads them, and can add to them."}</small>
        </div>
        <div className="actions">
          {rows && !empty && <button className="small" ref={add} disabled={dirty} onClick={() => put({ ...NONE, open: "" })}>New note</button>}
          <button className="small ghost" onClick={reload}>Reload</button>
        </div>
      </div>
      {errorAt("*")}
      {!rows ? (
        !error && <p className="note">Loading notes…</p>
      ) : empty ? (
        <div className="empty">
          <p>No notes yet. {"bot" in target ? "The bot writes its own" : "The project's bots write them"}, or add one.</p>
          <button ref={add} onClick={() => put({ ...NONE, open: "" })}>New note</button>
        </div>
      ) : (
        <>
          {rows.length > 0 && (
            <div className="find">
              <input
                type="search"
                aria-label="Filter notes"
                placeholder="Filter notes…"
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
              />
              {filter && (
                <button type="button" className="small" onClick={() => setFilter("")}>
                  Clear
                </button>
              )}
            </div>
          )}
          {(editor.open === "" || (visible && visible.length > 0)) && (
            <ul className="rows">
              {editor.open === "" && <li>{form}</li>}
              {visible?.map((n) => {
                const isOpen = editor.open === n.name;
                return (
                  <li key={n.name}>
                    <div className="what">
                      <strong>{n.first || n.name}</strong>
                      <small>
                        {n.first ? `${n.name}, ` : ""}
                        {n.modifiedMs ? `${size(n.bytes)}, ${dayTime(n.modifiedMs)}` : "not in the list"}
                      </small>
                    </div>
                    <div className="actions">
                      {deleting === n.name ? (
                        <>
                          <span>Delete {n.name}?</span>
                          <button className="small danger" onClick={() => void remove(n.name)}>Delete</button>
                          <button className="small" autoFocus onClick={() => setDeleting("")}>Cancel</button>
                        </>
                      ) : (
                        <>
                          <button className="small" disabled={dirty} aria-expanded={isOpen} aria-label={`${isOpen ? "Close" : "Open"} ${n.name}`} onClick={() => (isOpen ? put(NONE) : void read(n.name))}>
                            {isOpen ? "Close" : "Open"}
                          </button>
                          <RowMenu
                            label={n.name}
                            items={[
                              { label: history === n.name ? "Hide history" : "History", run: () => setHistory(history === n.name ? "" : n.name) },
                              { label: "Delete", danger: true, run: () => setDeleting(n.name) },
                            ]}
                          />
                        </>
                      )}
                    </div>
                    {isOpen ? form : errorAt(n.name)}
                    {history === n.name && <Versions target={target} name={n.name} tick={tick} disabled={dirty} restore={restore} />}
                  </li>
                );
              })}
            </ul>
          )}
          {filteredOut && <p className="note">No notes match “{filter.trim()}”.</p>}
        </>
      )}
      {deleted.length > 0 && (
        <details className="deleted">
          <summary>Deleted notes ({deleted.length})</summary>
          <ul className="rows">
            {deleted.map((n) => (
              <li key={n.name}>
                <div className="what">
                  <strong>{n.name}</strong>
                  <small>{size(n.bytes)}, last changed by {WHO[n.by]}, {dayTime(n.atMs)}</small>
                </div>
                <div className="actions">
                  <button className="small" disabled={dirty} aria-label={`Restore ${n.name}`} onClick={() => void restore(n.name, n.id)}>Restore</button>
                  <RowMenu label={n.name} items={[{ label: history === n.name ? "Hide history" : "History", run: () => setHistory(history === n.name ? "" : n.name) }]} />
                </div>
                {errorAt(n.name)}
                {history === n.name && <Versions target={target} name={n.name} tick={tick} disabled={dirty} restore={restore} />}
              </li>
            ))}
          </ul>
        </details>
      )}
      {"bot" in target && (
        <details className="deleted">
          <summary>Forget a topic…</summary>
          <p className="note">Removes matching notes and redacts matching transcript entries for this bot. Earlier versions of the notes are kept and can be restored. Queued messages, drafts, the outbox, titles, mail between bots and the engine's own summaries are not searched.</p>
          <form
            className="find"
            onSubmit={(e) => {
              e.preventDefault();
              void previewForget();
            }}
          >
            <input
              type="text"
              aria-label="Topic to forget"
              placeholder="Topic to forget…"
              maxLength={200}
              value={forgetText}
              onChange={(e) => {
                setForgetText(e.target.value);
                setForgetPreview(undefined);
                setForgetError("");
                setForgetStatus("");
              }}
            />
            <button type="submit" className="small" disabled={forgetBusy || !forgetText.trim() || forgetText.trim().length > 200}>
              {forgetBusy && !forgetPreview ? "Previewing…" : "Preview"}
            </button>
          </form>
          {forgetError && <p className="error" role="alert">{forgetError}</p>}
          {forgetStatus && <p className="note" role="status">{forgetStatus}</p>}
          {forgetPreview && (() => {
            const nothing = forgetPreview.removedNotes.length === 0 && forgetPreview.redactedTranscripts === 0;
            return (
              <div>
                <p className="note">
                  {nothing
                    ? `Nothing matches “${forgetPreview.text}”.`
                    : forgetSummary(forgetPreview.removedNotes, forgetPreview.redactedTranscripts, false)}
                </p>
                {forgetPreview.removedNotes.length > 0 && (
                  <ul className="rows" aria-label="Notes to remove">
                    {forgetPreview.removedNotes.map((name) => (
                      <li key={name}>
                        <div className="what">
                          <strong>{name}</strong>
                        </div>
                      </li>
                    ))}
                  </ul>
                )}
                <div className="actions">
                  <button
                    type="button"
                    className="small danger"
                    disabled={forgetBusy || nothing}
                    onClick={() => void confirmForget()}
                  >
                    {forgetBusy ? "Forgetting…" : "Confirm forget"}
                  </button>
                  <button
                    type="button"
                    className="small"
                    disabled={forgetBusy}
                    onClick={() => setForgetPreview(undefined)}
                  >
                    Cancel
                  </button>
                </div>
              </div>
            );
          })()}
        </details>
      )}
    </section>
  );
}

/** The earlier versions of one note, newest first, each with Restore. A deleted note has them too. */
function Versions({ target, name, tick, disabled, restore }: {
  target: { bot: string } | { projectId: string };
  name: string;
  tick: number;
  disabled: boolean;
  restore: (name: string, version: string) => Promise<void>;
}) {
  const [list, setList] = useState<Version[]>();
  const [error, setError] = useState("");
  useEffect(() => {
    let gone = false;
    request<{ versions: Version[] }>("list_memory_versions", { ...target, name }).then(
      (d) => gone || (setList(d.versions), setError("")),
      (e: Error) => gone || setError(e.message),
    );
    return () => {
      gone = true;
    };
  }, [name, tick]);
  if (error) return <p className="error" role="alert">{error}</p>;
  if (!list) return <p className="note">Loading versions…</p>;
  if (list.length === 0) return <p className="note">No earlier versions yet. One is kept each time this note is replaced or deleted.</p>;
  return (
    <div className="versions">
      <small>Earlier versions</small>
      <ul className="rows" aria-label={`Earlier versions of ${name}`}>
        {list.map((v) => (
          <li key={v.id}>
            <div className="what">
              <span>{dayTime(v.atMs)}</span>
              <small>{size(v.bytes)}, changed by {WHO[v.by]}</small>
            </div>
            <div className="actions">
              <button className="small" disabled={disabled} aria-label={`Restore the version of ${name} from ${dayTime(v.atMs)}`} onClick={() => void restore(name, v.id)}>Restore</button>
            </div>
          </li>
        ))}
      </ul>
    </div>
  );
}
