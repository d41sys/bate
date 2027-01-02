import { useState } from "react";
import { connectorMay, connectorOf, connectorState, connectorSummary, connectorTools, each, formOf, madeBy, placed } from "./addons.ts";
import { type ConnectorDraft, buildConnectorPayload, formatKvLines, maskedKvSummary } from "./connectors.ts";
import { BrandIcon } from "./BrandIcon.tsx";
import { Catalog } from "./Catalog.tsx";
import { Choose } from "./ProjectDialog.tsx";
import { RowMenu } from "./RowMenu.tsx";
import { Sheet } from "./Sheet.tsx";
import { usePerBot } from "./usePerBot.ts";
import { inShell, openInBrowser, request } from "./service.ts";
import { safeHomeUrl } from "./uiHardening.ts";
import type { Bot, Connector, ConnectorListed } from "./types.ts";

export { safeHomeUrl };

const blank: ConnectorDraft = { name: "", type: "http", url: "", command: "", args: "", oauth: false, clientId: "", headers: "", env: "" };
const draftOf = (e: ConnectorListed): ConnectorDraft => ({
  ...formOf(e),
  clientId: "",
  headers: e.transport.type === "http" ? formatKvLines(e.transport.headers, ": ") : "",
  env: e.transport.type === "stdio" ? formatKvLines(e.transport.env, "=") : "",
});
/** `listed`: the entry of Bate's list the form was filled in from. */
type Ask = { form: ConnectorDraft; listed?: ConnectorListed } | { copy: Connector; from: string; has: string[] } | { remove: string; users: string[] };
const address = (c: Connector) => (c.transport.type === "http" ? c.transport.url : [c.transport.command, ...(c.transport.args ?? [])].join(" "));
/** What `set_connector` takes: the output-only fields are left out. */
const sent = ({ error, tools, toolNames, blocked, readOnly, toConfirm, signedIn, ...c }: Connector) => c;

/** The connectors of every bot in one list: is each on, does it work, who has it; add to more bots in one step. */
export function Connectors({ bots }: { bots: Bot[] }) {
  const { lists, error: loadError } = usePerBot<Connector>(bots, "list_connectors", "connectors", "connectors_changed");
  // One row for a connector the bots have alike; one that differs in address or sign-in gets its own.
  const rows = placed(lists, (c) => JSON.stringify([c.name, c.transport, !!c.oauth, c.clientId ?? ""]));
  const [ask, setAsk] = useState<Ask>();
  const [form, setForm] = useState(blank);
  const [error, setError] = useState("");
  const botName = (id: string) => bots.find((b) => b.id === id)?.name ?? id;
  const hasName = (bot: string, name: string) => lists.find((l) => l.bot === bot)?.items.some((c) => c.name === name);

  /** Whether it worked; if not, the error shows. */
  const run = (p: Promise<unknown>) => p.then(() => (setError(""), true), (e: Error) => (setError(e.message), false));
  const signIn = (bot: string, name: string) => run(request<{ url: string }>("sign_in_connector", { bot, name }).then((d) => openInBrowser(d.url)));
  const who = (c: Connector, taken: string[] = []) => ({
    legend: "Add for",
    items: bots.map((b) => ({ id: b.id, bot: b, label: b.name, note: taken.includes(b.id) ? "Has it already" : hasName(b.id, c.name) ? "Has one of this name: this replaces it" : undefined, off: taken.includes(b.id) })),
  });
  /** `from`: the bot it is copied from, whose header and environment values a device is not shown. */
  const put = (c: Connector, from?: string) => (ids: string[]) => each(ids, (bot) => request("set_connector", { bot, connector: sent(c), from }));
  const built = buildConnectorPayload(form);
  const draft = built.ok ? built.connector : connectorOf(form);

  return (
    <section>
      <div className="head">
        <h2>Installed</h2>
        <button className="small" onClick={() => (setForm(blank), setAsk({ form: blank }))}>New connector…</button>
      </div>
      {rows.length === 0 && <p className="note">No connectors yet.</p>}
      <ul className="rows">
        {rows.map((r) => {
          const on = r.users.filter((u) => u.item.enabled).map((u) => bots.find((b) => b.id === u.bot)?.name ?? u.bot);
          const sum = connectorSummary(r.users.map((u) => u.item), on, bots.length);
          const first = r.users[0].item;
          const kv = first.transport.type === "http" ? maskedKvSummary(first.transport.headers) : maskedKvSummary(first.transport.env);
          const kvLabel = first.transport.type === "http" ? "Headers" : "Environment";
          return (
            <li key={`${r.name}${address(first)}`}>
              <div className="what branded">
                <BrandIcon namespace="connector" id={r.name} name={r.name} />
                <div className="what-lines">
                  <strong>{r.name}</strong>
                  <small><code>{address(first)}</code></small>
                  {kv && <small>{kvLabel}: {kv}</small>}
                  {first.oauth && first.clientId && <small>Client ID: <code>{first.clientId}</code></small>}
                </div>
              </div>
              <div className="actions">
                <RowMenu
                  label={r.name}
                  items={[
                    { label: "Add to bots…", run: () => setAsk({ copy: r.users[0].item, from: r.users[0].bot, has: r.users.map((u) => u.bot) }) },
                    { label: "Remove…", danger: true, run: () => setAsk({ remove: r.name, users: r.users.map((u) => u.bot) }) },
                  ]}
                />
              </div>
              <details>
                <summary>
                  {sum.text}
                  {sum.problems > 0 && <span className="error">, {sum.problems} to look at</span>}
                </summary>
                <ul className="rows">
                  {r.users.map(({ bot, item }) => {
                    const agent = !!bots.find((b) => b.id === bot)?.agent;
                    const state = connectorState(item, agent);
                    const tools = connectorTools(item);
                    return (
                      <li key={bot}>
                        <label>
                          <input type="checkbox" role="switch" checked={item.enabled} onChange={(e) => void run(request("set_connector", { bot, connector: { ...sent(item), enabled: e.target.checked } }))} />
                          {botName(bot)}
                        </label>
                        <small className={state.problem ? "error" : undefined}>{state.text}</small>
                        {item.toConfirm && (
                          <>
                            <small>
                              Marked read-only by the connector, its own claim. They ask until you confirm: {item.toConfirm.map((t) => t.slice(item.name.length + 2)).join(", ")}
                            </small>
                            {inShell && <button className="small" aria-label={`Confirm ${item.toConfirm.length} read-only ${item.toConfirm.length === 1 ? "tool" : "tools"} of ${item.name} for ${botName(bot)}`} onClick={() => void run(request("confirm_read_tools", { bot, tools: item.toConfirm }))}>Confirm</button>}
                          </>
                        )}
                        {item.oauth &&
                          (item.signedIn ? (
                            <button className="small" onClick={() => void run(request("sign_out_connector", { bot, name: item.name }))}>Sign out</button>
                          ) : (
                            <button className="small" onClick={() => void signIn(bot, item.name)}>Sign in</button>
                          ))}
                        {/* An installed agent runs the tools itself: they do not pass through Bate to be blocked. */}
                        {!agent && tools.length > 0 && (
                          <details>
                            <summary>
                              {tools.length} {tools.length === 1 ? "tool" : "tools"}
                              {tools.some((t) => t.marked) && `, ${tools.filter((t) => t.marked).length} marked read-only`}
                              {tools.some((t) => t.blocked) && `, ${tools.filter((t) => t.blocked).length} blocked`}
                            </summary>
                            <ul className="rows">
                              {tools.map((t) => (
                                <li key={t.name}>
                                  <div className="what">
                                    <code>{t.own}</code>
                                    <small>{t.blocked ? "Blocked: the bot is not offered it and cannot call it" : t.marked ? "Marked read-only by the connector: its own claim" : "Not marked read-only"}</small>
                                  </div>
                                  <label>
                                    <input type="checkbox" role="switch" aria-label={`Block ${t.own} for ${botName(bot)}`} checked={t.blocked} onChange={(e) => void run(request("block_tool", { bot, tool: t.name, blocked: e.target.checked }))} />
                                    Blocked
                                  </label>
                                </li>
                              ))}
                            </ul>
                          </details>
                        )}
                      </li>
                    );
                  })}
                </ul>
              </details>
            </li>
          );
        })}
      </ul>
      {inShell && (
        <Catalog<ConnectorListed>
          kind="connectors"
          lines={(e) => {
            const safe = safeHomeUrl(e.home);
            return (
              <>
                <small><code>{address({ name: e.name, enabled: true, transport: e.transport })}</code></small>
                <small>Read from {safe ? <a href={safe} target="_blank" rel="noopener noreferrer">{e.home}</a> : e.home}</small>
              </>
            );
          }}
          action={(e) => ({ label: "Add…", run: () => (setForm(draftOf(e)), setAsk({ form: draftOf(e), listed: e })) })}
          report={setError}
        />
      )}
      {(error || loadError) && <p className="error" role="alert">{error || loadError}</p>}
      {ask && "form" in ask && (
        <Sheet
          title="New connector"
          about={ask.listed?.description}
          maker={ask.listed ? madeBy.connectorList : madeBy.typed}
          author={ask.listed?.author}
          may={connectorMay(draft)}
          who={who(draft)}
          blocked={!built.ok ? built.error : undefined}
          action="Add"
          go={put(draft)}
          close={() => setAsk(undefined)}
        >
          {ask.listed?.fill?.length ? <p><strong>Fill in before you add it:</strong> {ask.listed.fill.join("; ")}.</p> : null}
          <label>Name <input required maxLength={40} pattern="[a-z0-9_\-]{1,40}" title="a-z, 0-9, _ and -" value={form.name} onChange={(e) => setForm({ ...form, name: e.target.value })} /></label>
          <label>
            Reached
            <select value={form.type} onChange={(e) => setForm({ ...form, type: e.target.value as ConnectorDraft["type"] })}>
              <option value="http">over the web</option>
              <option value="stdio">by running a program</option>
            </select>
          </label>
          {form.type === "http" ? (
            <>
              <label>Address <input type="url" required placeholder="https://example.com/mcp" value={form.url} onChange={(e) => setForm({ ...form, url: e.target.value })} /></label>
              <label><input type="checkbox" checked={form.oauth} onChange={(e) => setForm({ ...form, oauth: e.target.checked })} /> The server signs me in</label>
              {form.oauth && (
                <label>Client ID, if the server asks for one <input value={form.clientId ?? ""} onChange={(e) => setForm({ ...form, clientId: e.target.value })} /></label>
              )}
              <label>
                Headers, one on each line
                <textarea rows={3} placeholder="X-Region: eu-west" value={form.headers ?? ""} onChange={(e) => setForm({ ...form, headers: e.target.value })} />
              </label>
            </>
          ) : (
            <>
              <label>Program <input required placeholder="npx" value={form.command} onChange={(e) => setForm({ ...form, command: e.target.value })} /></label>
              {inShell && <Choose folder={false} set={(command) => setForm((f) => ({ ...f, command }))} fail={setError} />}
              <label>
                Arguments, one on each line
                <textarea rows={3} value={form.args} onChange={(e) => setForm({ ...form, args: e.target.value })} />
              </label>
              <label>
                Environment, KEY=VALUE on each line
                <textarea rows={3} placeholder="API_HOST=example.com" value={form.env ?? ""} onChange={(e) => setForm({ ...form, env: e.target.value })} />
              </label>
            </>
          )}
        </Sheet>
      )}
      {ask && "copy" in ask && (
        <Sheet
          title={`Add ${ask.copy.name} to more bots`}
          about={address(ask.copy)}
          maker={madeBy.copy(botName(ask.from))}
          facts={ask.copy.oauth ? ["It signs in on its own for each bot: you sign in once per bot."] : undefined}
          may={connectorMay(ask.copy)}
          who={who(ask.copy, ask.has)}
          action="Add"
          go={put(ask.copy, ask.from)}
          close={() => setAsk(undefined)}
        />
      )}
      {ask && "remove" in ask && (
        <Sheet
          title={`Remove ${ask.remove}`}
          about="This removes the connector from each bot ticked: its saved address, headers and environment, the sign-in if it has one, and the Always answers given for its tools. The server or program itself is not touched."
          who={{ legend: "Remove from", items: ask.users.map((id) => ({ id, bot: bots.find((b) => b.id === id), label: botName(id) })), ticked: ask.users }}
          action="Remove"
          danger
          go={(ids) => each(ids, (bot) => request("delete_connector", { bot, name: ask.remove }))}
          close={() => setAsk(undefined)}
        />
      )}
    </section>
  );
}
