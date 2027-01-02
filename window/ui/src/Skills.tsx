import { useEffect, useState } from "react";
import { byLine, each, madeBy, onFor, origins, placed } from "./addons.ts";
import { Catalog } from "./Catalog.tsx";
import { Choose } from "./ProjectDialog.tsx";
import { RowMenu } from "./RowMenu.tsx";
import { Sheet } from "./Sheet.tsx";
import { usePerBot } from "./usePerBot.ts";
import { inShell, request } from "./service.ts";
import type { Bot, DiscoveredSkill, InstalledSkill, SkillListed, SkillPreview } from "./types.ts";
import { sizeText } from "./workplaces.ts";

/** Where a skill is copied from: a folder, the same skill on a bot that has it, or an entry of Bate's list (`sha256`: the archive that was shown). */
type Source = { path: string } | { fromBot: string; name: string } | { catalog: string; sha256: string };
type Ask =
  | { preview: SkillPreview; source: Source; maker: string }
  | { remove: string }
  | { record: { bot: string; url: string } }
  | { review: { bot: string; steps: number; cut: boolean; markdown: string } };

/** The skills of every bot in one list: what each is, who has it, and one install for as many bots as chosen. */
export function Skills({ bots }: { bots: Bot[] }) {
  const { lists, error: loadError } = usePerBot<InstalledSkill>(bots, "list_skills", "skills", "skills_changed");
  const rows = placed(lists);
  const [ask, setAsk] = useState<Ask>();
  const [error, setError] = useState("");
  const [discovered, setDiscovered] = useState<DiscoveredSkill[]>([]);
  const [recordingBot, setRecordingBot] = useState<string>();
  const activeRecording = bots.find((b) => b.recording)?.id ?? recordingBot;
  useEffect(() => {
    if (!inShell) return;
    let gone = false;
    request<{ skills: DiscoveredSkill[] }>("discover_skills", {}).then(
      (d) => gone || setDiscovered(d.skills),
      () => {},
    );
    return () => {
      gone = true;
    };
  }, []);
  const names = (ids: string[]) => ids.map((id) => bots.find((b) => b.id === id)?.name ?? id).join(", ");
  const has = (name: string) => rows.find((r) => r.name === name)?.users.map((u) => u.bot) ?? [];

  const switchTo = (bot: string, name: string, enabled: boolean) =>
    request("set_skill_enabled", { bot, name, enabled }).then(() => setError(""), (e: Error) => setError(e.message));

  const look = (source: Exclude<Source, { catalog: string }>, maker: string) =>
    request<SkillPreview>("preview_skill", source).then((preview) => (setAsk({ preview, source, maker }), setError("")), (e: Error) => setError(e.message));
  const lookListed = (e: SkillListed) =>
    request<SkillPreview>("preview_skill_catalog", { name: e.name }).then(
      (preview) => (setAsk({ preview, source: { catalog: e.name, sha256: preview.entry!.sha256 }, maker: madeBy.skillList }), setError("")),
      (err: Error) => setError(err.message),
    );

  // A copy of a skill that came from a link is from there too, and stays off if it is off.
  const copied = ask && "preview" in ask && "fromBot" in ask.source ? copyOf(ask.source) : undefined;
  function copyOf({ fromBot, name }: { fromBot: string; name: string }) {
    const user = rows.find((r) => r.name === name)?.users.find((u) => u.bot === fromBot);
    return user?.item.source && { lines: origins([user], names), off: !user.item.enabled, unverified: user.item.source.unverified };
  }

  // The steps come once, and after the page has said what it still holds.
  const [stopping, setStopping] = useState(false);
  const stopRecording = (bot: string) => {
    setStopping(true);
    return request<{ steps: number; cut?: boolean; markdown: string }>("stop_recording", { bot }).then(
      (draft) => {
        setRecordingBot(undefined);
        setError("");
        setAsk({ review: { bot, steps: draft.steps, cut: !!draft.cut, markdown: draft.markdown } });
      },
      (e: Error) => setError(e.message),
    ).finally(() => setStopping(false));
  };

  return (
    <section>
      <div className="head">
        <h2>Installed</h2>
        <div className="actions">
          {inShell && bots.length > 0 && (
            activeRecording ? (
              <button type="button" className="small" disabled={stopping} onClick={() => void stopRecording(activeRecording)}>
                {stopping ? "Stopping…" : `Stop recording (${names([activeRecording])})`}
              </button>
            ) : (
              <button type="button" className="small" onClick={() => setAsk({ record: { bot: bots[0].id, url: "" } })}>
                Record from browser…
              </button>
            )
          )}
          <Choose small folder set={(path) => void look({ path }, madeBy.folder)} fail={setError} />
        </div>
      </div>
      {rows.length === 0 && <p className="note">No skills yet.{inShell ? " Choose a folder with a SKILL.md in it." : ""}</p>}
      <ul className="rows">
        {rows.map((r) => (
          <li key={r.name}>
            <div className="what">
              <strong>{r.name}</strong>
              <small>{r.users[0].item.description}</small>
              {r.users[0].item.author && <small>{byLine(r.users[0].item.author)}</small>}
              {origins(r.users, names).map((line) => <small key={line}>{line}</small>)}
            </div>
            <div className="actions">
              <RowMenu
                label={r.name}
                items={[
                  ...(inShell ? [{ label: "Add to bots…", run: () => void look({ fromBot: r.users[0].bot, name: r.name }, madeBy.copy(names([r.users[0].bot]))) }] : []),
                  { label: "Remove…", danger: true, run: () => setAsk({ remove: r.name }) },
                ]}
              />
            </div>
            <details>
              <summary>{onFor(r.users.filter((u) => u.item.enabled).map((u) => names([u.bot])), bots.length)}</summary>
              <ul className="rows">
                {r.users.map(({ bot, item }) => (
                  <li key={bot}>
                    <label>
                      <input type="checkbox" role="switch" checked={item.enabled} onChange={(e) => void switchTo(bot, r.name, e.target.checked)} />
                      {names([bot])}
                    </label>
                    <small>{item.enabled ? "On" : "Off: the bot is not told of it"}</small>
                  </li>
                ))}
              </ul>
            </details>
          </li>
        ))}
      </ul>
      {!inShell && <p className="note">Skills are added in Bate's own window on the Mac.</p>}
      {inShell && discovered.length > 0 && (
        <>
          <div className="head">
            <h2>On this Mac</h2>
          </div>
          <ul className="rows">
            {discovered.map((d) => (
              <li key={d.path}>
                <div className="what">
                  <strong>{d.name}</strong>
                  <small>{d.description}</small>
                  {d.author && <small>{byLine(d.author)}</small>}
                  <small>{d.from}</small>
                </div>
                <div className="actions">
                  <button type="button" className="small" onClick={() => void look({ path: d.path }, madeBy.found)}>Install…</button>
                </div>
              </li>
            ))}
          </ul>
        </>
      )}
      {inShell && (
        <Catalog<SkillListed>
          kind="skills"
          empty="No skills are listed yet."
          lines={(e) => <small>{sizeText(e.size)}</small>}
          action={(e) => ({ label: "Install…", run: () => void lookListed(e) })}
          report={setError}
        />
      )}
      {(error || loadError) && <p className="error" role="alert">{error || loadError}</p>}
      {ask && "preview" in ask && (
        <Sheet
          title={`Install ${ask.preview.skill.name}`}
          about={ask.preview.skill.description}
          maker={ask.maker}
          author={ask.preview.skill.author ?? ask.preview.entry?.author}
          facts={[`${ask.preview.entries} ${ask.preview.entries === 1 ? "file or folder" : "files and folders"}, ${sizeText(ask.preview.bytes)}`, "Instructions in SKILL.md, and the files they refer to.", ...(copied?.lines ?? [])]}
          may={[
            ...(copied?.unverified ? ["It may be someone else's. Bate did not find this commit in the main branch of that repository, so the name says nothing about who wrote it."] : []),
            ...(copied?.off ? ["It stays switched off. Switch it on for a bot in the list of skills."] : []),
            "It does nothing by itself: the bot reads it when a task fits, and may use the files in it.",
            "Each command or file access the bot makes for it is asked about under that bot's permissions.",
          ]}
          who={{
            legend: "Install for",
            items: bots.map((b) => ({ id: b.id, bot: b, label: b.name, note: has(ask.preview.skill.name).includes(b.id) ? "Has it already: this replaces it" : undefined })),
          }}
          action="Install"
          go={(ids) => each(ids, (bot) => ("catalog" in ask.source ? request("install_skill_catalog", { bot, name: ask.source.catalog, sha256: ask.source.sha256 }) : request("install_skill", { bot, ...ask.source })))}
          close={() => setAsk(undefined)}
        />
      )}
      {ask && "remove" in ask && (
        <Sheet
          title={`Remove ${ask.remove}`}
          about={`This deletes the folder skills/${ask.remove} and everything in it from each bot ticked, including files the bot added there. The folder it was installed from is not touched.`}
          who={{ legend: "Remove from", items: bots.filter((b) => has(ask.remove).includes(b.id)).map((b) => ({ id: b.id, bot: b, label: b.name })), ticked: has(ask.remove) }}
          action="Remove"
          danger
          go={(ids) => each(ids, (bot) => request("delete_skill", { bot, name: ask.remove }))}
          close={() => setAsk(undefined)}
        />
      )}
      {ask && "record" in ask && (
        <Sheet
          title="Record a skill"
          about="Perform the workflow in the bot's Chrome window, then press Stop recording to review the drafted SKILL.md. What you type and which option you choose are not kept. Of a page's address only the site and the path are kept, and the text of what you click is cut to 40 characters and left out if it has four digits in a row."
          action="Start recording"
          go={async () => {
            const { bot, url } = ask.record;
            await request("start_recording", { bot, url: url.trim() || undefined });
            setRecordingBot(bot);
            setError("");
          }}
          close={() => setAsk(undefined)}
        >
          <div className="field">
            <label htmlFor="record-skill-bot">Bot browser</label>
            <select
              id="record-skill-bot"
              value={ask.record.bot}
              onChange={(e) => setAsk({ record: { ...ask.record, bot: e.target.value } })}
            >
              {bots.map((b) => (
                <option key={b.id} value={b.id}>{b.name}</option>
              ))}
            </select>
          </div>
          <label>
            Starting address (optional)
            <input
              type="url"
              placeholder="https://example.com"
              value={ask.record.url}
              onChange={(e) => setAsk({ record: { ...ask.record, url: e.target.value } })}
            />
          </label>
        </Sheet>
      )}
      {ask && "review" in ask && (
        <Sheet
          title="Review recorded skill"
          about={`Captured ${ask.review.steps} ${ask.review.steps === 1 ? "step" : "steps"}.${ask.review.cut ? ` Only the first ${ask.review.steps} steps were kept.` : ""} Edit the SKILL.md below before saving, or cancel to discard it. Nothing you typed was kept. Write no password here; the bot asks for it or uses a saved secret.`}
          who={{
            legend: "Save for",
            items: bots.map((b) => ({ id: b.id, bot: b, label: b.name })),
            ticked: [ask.review.bot],
          }}
          action="Save skill"
          go={(ids) => each(ids, (bot) => request("save_recorded_skill", { bot, markdown: ask.review.markdown }))}
          close={() => setAsk(undefined)}
        >
          <label>
            SKILL.md
            <textarea
              required
              rows={12}
              value={ask.review.markdown}
              onChange={(e) => setAsk({ review: { ...ask.review, markdown: e.target.value } })}
            />
          </label>
        </Sheet>
      )}
    </section>
  );
}
