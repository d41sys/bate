import { type CSSProperties, useEffect, useRef, useState } from "react";
import { listen, request } from "./service.ts";
import {
  PART,
  clampOffset,
  nextOffset,
  normalizeFrameSection,
  normalizeFrameSections,
  normalizeNoticeMetrics,
  normalizeNoticeSeverity,
  prevOffset,
  progressRatio,
  range,
  visibleNodes,
} from "./surface.ts";
import type { FrameSection, NormalizedFrameSection, Surface, SurfaceAction, SurfaceKind, SurfacePart } from "./types.ts";
import { ChevronDown, ChevronRight } from "./icons.ts";

const KINDS: Record<SurfaceKind, string> = { table: "Table", tree: "Tree", code: "Code", notice: "Notice", frame: "Frame" };
/** A cell of more characters than this wraps; a shorter one stays on its line. About what `--control-w` holds. */
const LONG = 32;
/** Maximum rendered tree indentation depth. */
export const MAX_DEPTH = 20;

/** Clamps a tree node depth to `0..20` so untrusted surface data cannot push layout off screen. */
export function clampDepth(depth: number): number {
  return Math.max(0, Math.min(MAX_DEPTH, Math.trunc(Number.isFinite(depth) ? depth : 0)));
}

/** What a key press on a pickable surface item does: `"open"`, `"select"`, or nothing. */
export function surfaceKeyAction(key: string, canOpen: boolean): "open" | "select" | undefined {
  if (key === " ") return "select";
  if (key === "Enter") return canOpen ? "open" : "select";
  return undefined;
}

type NoticePart = Extract<SurfacePart, { kind: "notice" }>;
type FramePart = Extract<SurfacePart, { kind: "frame" }>;

function ActionButtons({
  actions,
  selected,
  onAct,
}: {
  actions: SurfaceAction[];
  selected?: string;
  onAct: (tool: string, target?: string, text?: string) => void;
}) {
  return (
    <>
      {actions.map((a) =>
        a.input ? (
          <form
            className="find"
            key={a.tool}
            onSubmit={(e) => {
              e.preventDefault();
              const field = e.currentTarget.elements.namedItem("text") as HTMLInputElement;
              onAct(a.tool, selected, field.value);
              field.value = "";
            }}
          >
            <input name="text" aria-label={a.label} placeholder={a.label} maxLength={2000} />
            <button type="submit">{a.label}</button>
          </form>
        ) : (
          <button key={a.tool} type="button" onClick={() => onAct(a.tool, selected)}>{a.label}</button>
        ),
      )}
    </>
  );
}

/** A declarative notice surface: severity badge, title, optional body, metrics, and actions. */
export function NoticeCard({
  part,
  onAct,
}: {
  part: NoticePart;
  onAct: (tool: string, target?: string, text?: string) => void;
}) {
  const severity = normalizeNoticeSeverity(part.severity);
  const metrics = normalizeNoticeMetrics(part.metrics);
  const actions = Array.isArray(part.actions) ? part.actions : [];
  return (
    <article className="surface-notice">
      <header className="surface-card-head">
        <span className={severity.className}>{severity.label}</span>
        <h3>{part.title}</h3>
      </header>
      {part.body && <p className="surface-prose">{part.body}</p>}
      {metrics.length > 0 && (
        <dl className="surface-metrics">
          {metrics.map((m, i) => (
            <div className="surface-metric" key={`${m.label}-${i}`}>
              <dt>{m.label}</dt>
              <dd>{m.value}</dd>
            </div>
          ))}
        </dl>
      )}
      {actions.length > 0 && (
        <div className="actions">
          <ActionButtons actions={actions} onAct={onAct} />
        </div>
      )}
    </article>
  );
}

export function FrameSectionView({ section }: { section: FrameSection | NormalizedFrameSection }) {
  const normalized = normalizeFrameSection(section);
  if (!normalized) return null;
  switch (normalized.kind) {
    case "keyValue":
      return (
        <section className="surface-section">
          {normalized.title && <h4>{normalized.title}</h4>}
          <dl className="surface-kv">
            {normalized.items.map((item, i) => (
              <div className="surface-kv-row" key={`${item.key}-${i}`}>
                <dt>{item.key}</dt>
                <dd>{item.value}</dd>
              </div>
            ))}
          </dl>
        </section>
      );
    case "list":
      return (
        <section className="surface-section">
          {normalized.title && <h4>{normalized.title}</h4>}
          <ul className="surface-list">
            {normalized.items.map((item, i) => <li key={i}>{item}</li>)}
          </ul>
        </section>
      );
    case "progress": {
      const p = progressRatio(normalized.value, normalized.max);
      return (
        <section className="surface-section">
          {normalized.title && <h4>{normalized.title}</h4>}
          <div className="surface-progress">
            <div className="surface-progress-head">
              <span>{normalized.label ?? `${p.value} / ${p.max}`}</span>
              <small>{p.percent}%</small>
            </div>
            <progress className="surface-bar" value={p.value} max={p.max} />
          </div>
        </section>
      );
    }
    case "markdown":
      return (
        <section className="surface-section">
          {normalized.title && <h4>{normalized.title}</h4>}
          <div className="surface-prose">{normalized.text}</div>
        </section>
      );
    default: {
      const _exhaustive: never = normalized;
      void _exhaustive;
      return null;
    }
  }
}

/** A declarative frame surface: header, structured sections drawn as text, and actions. */
export function FrameSurface({
  part,
  onAct,
}: {
  part: FramePart;
  onAct: (tool: string, target?: string, text?: string) => void;
}) {
  const sections = normalizeFrameSections(part.sections);
  const actions = Array.isArray(part.actions) ? part.actions : [];
  return (
    <article className="surface-frame">
      <header className="surface-card-head">
        <div className="surface-frame-titles">
          <h3>{part.title}</h3>
          {part.subtitle && <p className="note">{part.subtitle}</p>}
        </div>
        {part.status && <span className="badge quiet">{part.status}</span>}
      </header>
      {sections.length === 0 ? (
        <p className="note">Nothing here yet.</p>
      ) : (
        <div className="surface-sections">
          {sections.map((section, i) => (
            <FrameSectionView key={`${section.kind}-${i}`} section={section} />
          ))}
        </div>
      )}
      {actions.length > 0 && (
        <div className="actions">
          <ActionButtons actions={actions} onAct={onAct} />
        </div>
      )}
    </article>
  );
}

/** The surfaces a project's program offers, a row each, to open one in the pane (`current`: the one open). */
export function Surfaces({ projectId, current, open, workplaces }: {
  projectId: string;
  current?: string;
  open: (s: Surface) => void;
  workplaces: () => void;
}) {
  const [list, setList] = useState<Surface[]>();
  const [error, setError] = useState("");
  // Bumped to ask again after a failure.
  const [again, setAgain] = useState(0);
  useEffect(() => {
    let live = true;
    const load = () =>
      request<{ surfaces: Surface[] }>("list_surfaces", { projectId }).then(
        (d) => {
          if (!live) return;
          setError("");
          setList(d.surfaces);
        },
        (e: Error) => live && setError(e.message),
      );
    load();
    const off = listen((f) => {
      if ((f.type === "surfaces_changed" && f.projectId === projectId) || f.type === "projects_changed") load();
    });
    return () => {
      live = false;
      off();
    };
  }, [projectId, again]);
  if (error)
    return (
      <div className="empty">
        <p className="error" role="alert">{error}</p>
        <button type="button" onClick={() => setAgain((n) => n + 1)}>Try again</button>
      </div>
    );
  if (!list) return <p className="note">Loading…</p>;
  if (!list.length)
    return (
      <div className="empty">
        <p>No surfaces yet. A workplace's program fills them.</p>
        <button type="button" onClick={workplaces}>See workplaces</button>
      </div>
    );
  return (
    <ul className="surfaces" aria-label="Surfaces of the project">
      {list.map((s) => (
        <li key={s.uri}>
          <button type="button" className={s.uri === current ? "row current" : "row"} aria-pressed={s.uri === current} onClick={() => open(s)}>
            <span className="label">
              <span>{s.name}</span>
              <small>{s.description ? `${KINDS[s.kind]}: ${s.description}` : KINDS[s.kind]}</small>
            </span>
          </button>
        </li>
      ))}
    </ul>
  );
}

/**
 * One surface, drawn here: a table, a tree or a code view, one part at a time. What the
 * program sends is only ever put in as text. Reads again when the program says it changed.
 */
export function SurfaceView({ projectId, uri }: { projectId: string; uri: string }) {
  const [offset, setOffset] = useState(0);
  const [part, setPart] = useState<SurfacePart>();
  const [error, setError] = useState("");
  const [result, setResult] = useState<{ ok: boolean; text: string }>();
  const [selected, setSelected] = useState<string>();
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
  // Bumped to read again; `latest` drops an answer that a newer read has overtaken.
  const [again, setAgain] = useState(0);
  const latest = useRef(0);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  useEffect(() => {
    let live = true;
    const load = () => {
      const mine = ++latest.current;
      request<SurfacePart>("read_surface", { projectId, uri, offset, limit: PART }).then(
        (p) => {
          if (!live || mine !== latest.current) return;
          setError("");
          const at = clampOffset(p);
          if (at !== offset) setOffset(at);
          else setPart(p);
        },
        (e: Error) => live && mine === latest.current && setError(e.message),
      );
    };
    load();
    const off = listen((f) => {
      const mine = f.type === "surface_changed" && f.projectId === projectId && f.uri === uri;
      // The program started again, or the service did: what was open is read anew.
      if (mine || f.type === "projects_changed" || f.type === "connected") load();
    });
    return () => {
      live = false;
      off();
    };
  }, [projectId, uri, offset, again]);

  /** A tool of the program, with what was chosen (and written); the surface is read again for the result. */
  const act = (tool: string, target?: string, text?: string) =>
    request<{ ok: boolean; text: string }>("act_surface", { projectId, uri, tool, target, text }).then(
      (r) => {
        if (!mounted.current) return;
        setResult({ ok: r.ok, text: r.text || (!r.ok ? "That did not work." : text === undefined ? "Done." : "Saved.") });
        setAgain((n) => n + 1);
      },
      (e: Error) => {
        if (!mounted.current) return;
        setResult({ ok: false, text: e.message });
      },
    );
  const choose = (id: string) => {
    setSelected(id);
    if (part?.select) void act(part.select, id);
  };
  const openTool = part?.open;
  const pickable = part?.select || openTool;
  // Space selects; Enter opens when the surface supports it, else selects; double click opens.
  const opener = (id: string) => ({
    ...(openTool ? { onDoubleClick: () => void act(openTool, id) } : {}),
    ...(pickable
      ? {
          onKeyDown: (e: React.KeyboardEvent) => {
            if (e.target !== e.currentTarget) return;
            const action = surfaceKeyAction(e.key, Boolean(openTool));
            if (action === "select") {
              if (e.key === " ") e.preventDefault();
              choose(id);
            } else if (action === "open" && openTool) {
              void act(openTool, id);
            }
          },
        }
      : {}),
  });

  if (!part)
    return error ? (
      <div className="empty">
        <p className="error" role="alert">{error}</p>
        <button type="button" onClick={() => setAgain((n) => n + 1)}>Try again</button>
      </div>
    ) : (
      <p className="note">Loading…</p>
    );
  const move = (to: number | undefined) => to !== undefined && setOffset(to);
  const declarative = part.kind === "notice" || part.kind === "frame";
  const hasPager = prevOffset(part) !== undefined || nextOffset(part) !== undefined;
  const runAct = (tool: string, target?: string, text?: string) => {
    void act(tool, target, text);
  };
  return (
    <div className="surface">
      {(!declarative || hasPager) && (
        <div className="tools">
          {part.kind !== "notice" && part.kind !== "frame" && <ActionButtons actions={part.actions} selected={selected} onAct={runAct} />}
          {hasPager && (
            <div className="pager">
              <small>{range(part)}</small>
              <button type="button" className="small" disabled={prevOffset(part) === undefined} onClick={() => move(prevOffset(part))}>Previous</button>
              <button type="button" className="small" disabled={nextOffset(part) === undefined} onClick={() => move(nextOffset(part))}>Next</button>
            </div>
          )}
        </div>
      )}
      {error && <p className="error" role="alert">{error}</p>}
      {result && <p className={result.ok ? "note" : "error"} role="status">{result.text}</p>}
      <div className="body">
        {part.kind !== "notice" && part.kind !== "frame" && part.total === 0 && (
          <div className="empty">
            <p>Nothing here yet.</p>
            <button type="button" className="small" onClick={() => setAgain((n) => n + 1)}>Read again</button>
          </div>
        )}
        {part.kind === "notice" && <NoticeCard part={part} onAct={runAct} />}
        {part.kind === "frame" && <FrameSurface part={part} onAct={runAct} />}
        {part.kind === "table" && part.total > 0 && (
          <table>
            <thead>
              <tr>{part.columns.map((c, i) => <th key={i}>{c}</th>)}</tr>
            </thead>
            <tbody>
              {part.rows.map((r, i) => (
                <tr
                  key={part.offset + i}
                  tabIndex={pickable ? 0 : undefined}
                  aria-selected={pickable ? r.id === selected : undefined}
                  onClick={pickable ? () => choose(r.id) : undefined}
                  {...opener(r.id)}
                >
                  {r.cells.map((c, j) => <td key={j} className={c.length > LONG ? "long" : undefined}>{c}</td>)}
                </tr>
              ))}
            </tbody>
          </table>
        )}
        {part.kind === "tree" && part.total > 0 && (
          <ul role="tree" className="tree">
            {visibleNodes(part.nodes, collapsed).map(({ index, hasChildren }) => {
              const n = part.nodes[index];
              const depth = clampDepth(n.depth);
              return (
                <li
                  key={part.offset + index}
                  role="treeitem"
                  aria-level={depth + 1}
                  aria-expanded={hasChildren ? !collapsed.has(n.id) : undefined}
                  aria-selected={pickable ? n.id === selected : undefined}
                  tabIndex={pickable ? 0 : undefined}
                  style={{ "--depth": depth } as CSSProperties}
                  onClick={pickable ? () => choose(n.id) : undefined}
                  {...opener(n.id)}
                >
                  {hasChildren ? (
                    <button
                      type="button"
                      className="ghost small"
                      aria-label={`${collapsed.has(n.id) ? "Expand" : "Collapse"} ${n.label}`}
                      onKeyDown={(e) => e.stopPropagation()}
                      onClick={(e) => {
                        e.stopPropagation();
                        setCollapsed((c) => {
                          const next = new Set(c);
                          if (!next.delete(n.id)) next.add(n.id);
                          return next;
                        });
                      }}
                    >
                      {collapsed.has(n.id) ? <ChevronRight /> : <ChevronDown />}
                    </button>
                  ) : (
                    <span className="gap" aria-hidden="true" />
                  )}
                  {n.label}
                </li>
              );
            })}
          </ul>
        )}
        {part.kind === "code" && part.total > 0 && (
          <pre className="code" aria-label={part.language ? `Code, ${part.language}` : "Code"}>
            {part.lines.map((line, i) => {
              // A line is chosen by its number, as a person reads it.
              const no = String(part.offset + i + 1);
              return (
                <div
                  key={part.offset + i}
                  className="line"
                  tabIndex={pickable ? 0 : undefined}
                  aria-selected={pickable ? no === selected : undefined}
                  onClick={pickable ? () => choose(no) : undefined}
                  {...opener(no)}
                >
                  <span className="no">{no}</span>
                  {line}
                </div>
              );
            })}
          </pre>
        )}
      </div>
    </div>
  );
}
