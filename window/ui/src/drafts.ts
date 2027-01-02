// What the message boxes hold. It outlives the screen: another bot, another page or a new connection takes the
// screen away, not the words. What was typed is also the conversation's draft at the service (PROTOCOL.md,
// "Drafts"), so the person's other windows and devices have it.

/** A file that goes with the message: on its way while it has neither `path` nor `error`. */
export type Attached = { id: string; name: string; path?: string; error?: string };
type Words = { text: string; files: readonly Attached[] };
export type Box = Words & {
  /** The bot the message is for, in a project's room; missing: the lead. */
  to?: string;
  /** The nonce of the message being edited. */
  editing?: string;
  /** What the box held before a message was put there to be edited; it comes back after. */
  aside?: Words;
};
export type Place = { bot: string; conversation: string };
/** What went out of a box, to tell what is still to be cleared there once it is taken. */
export type Sent = Words & { nonce: string };
type Said = { nonce: string; text: string };

/** The service refuses a longer draft; the words stay in the box, kept by this page only. */
export const MAX_DRAFT_BYTES = 64 * 1024;
const PAUSE_MS = 450;
const EMPTY: Box = { text: "", files: [] };

const utf8 = new TextEncoder();
const join = (first: string, then: string) => [first, then].filter(Boolean).join("\n\n");

/** The message a box makes: its words, then the paths of its files. */
export const messageOf = ({ text, files }: Words): string => {
  const paths = files.flatMap((f) => (f.path ? [`- ${f.path}`] : []));
  return join(text.trim(), paths.length ? `Attached:\n${paths.join("\n")}` : "");
};
/** Whether `message` is what sending `draft` makes, with or without files. */
const madeFrom = (draft: string, message: string) => message === draft.trim() || message.startsWith(`${draft.trim()}\n\nAttached:\n`);

/**
 * Reads the service's answer to `prompt` (PROTOCOL.md, "Prompt ledger"): true when it took the message now, false when
 * it had it already. Throws when it is not known whether the bot got it.
 */
export function taken(reply: { duplicate?: boolean; uncertain?: boolean } | null | undefined): boolean {
  if (reply?.uncertain) throw Object.assign(new Error("Bate stopped while this message was going out, so the bot may have it already. Look at the chat, and send it again if it is not there."), { uncertain: true });
  return !reply?.duplicate;
}
export const isUncertain = (e: unknown): boolean => (e as { uncertain?: boolean } | null)?.uncertain === true;

type Held = {
  place: Place;
  box: Box;
  /** The draft the service has; undefined: not known. */
  saved?: string;
  /** The service has said what its draft is. Until then nothing is saved over it. */
  read: boolean;
  /** The service let go of the draft and no message made from it was seen: the words stay here. */
  dropped: boolean;
  saving: boolean;
  sending: boolean;
  cancel?: () => void;
  /** The message that was sent last and not taken, as far as this page knows. */
  tried?: { message: string; sent: Sent };
  /** The nonces of the messages of the conversation seen here, each with when: -1 for one from further back. */
  heard: Map<string, number>;
  /** How many were seen when `saved` was last set: only a later one can have been made from it. */
  mark: number;
};

const later = (run: () => void) => {
  const timer = setTimeout(run, PAUSE_MS);
  return () => clearTimeout(timer);
};

/** The boxes of one page. `save` is `set_draft`; `wait` runs something once typing pauses and gives the way to call that off. */
export function createDrafts(save: (place: Place, text: string) => Promise<unknown>, wait: (run: () => void) => () => void = later) {
  const all = new Map<string, Held>();
  const watchers = new Set<() => void>();

  const keyOf = (p: Place) => `${p.bot}\n${p.conversation}`;
  const at = (place: Place): Held => {
    const key = keyOf(place);
    let held = all.get(key);
    if (!held) {
      held = { place, box: EMPTY, read: false, dropped: false, saving: false, sending: false, heard: new Map(), mark: 0 };
      all.set(key, held);
    }
    return held;
  };
  const show = (held: Held, change: Partial<Box>) => {
    held.box = { ...held.box, ...change };
    for (const changed of watchers) changed();
  };
  // A message that is edited is the chat's, not the draft: what waits beside it is.
  const draftOf = ({ box }: Held) => (box.editing ? (box.aside?.text ?? "") : box.text);
  const setDraft = (held: Held, text: string) =>
    show(held, held.box.editing ? { aside: { files: held.box.aside?.files ?? [], text } } : { text });

  const due = (held: Held) => {
    const text = draftOf(held);
    return held.read && !held.sending && !held.saving && text !== held.saved && utf8.encode(text).length <= MAX_DRAFT_BYTES;
  };
  const since = (held: Held, draft: string, message: Said) => (held.heard.get(message.nonce) ?? held.mark) >= held.mark && madeFrom(draft, message.text);
  const hear = (held: Held, messages: readonly Said[]) => {
    for (const { nonce } of messages) if (!held.heard.has(nonce)) held.heard.set(nonce, held.heard.size);
  };
  const callOff = (held: Held) => {
    held.cancel?.();
    held.cancel = undefined;
  };
  const flush = (held: Held) => {
    callOff(held);
    if (!due(held)) return;
    const text = draftOf(held);
    held.saving = true;
    save(held.place, text).then(
      () => {
        held.saving = false;
        held.saved = text;
        held.mark = held.heard.size;
        held.dropped = false;
        soon(held);
      },
      () => {
        // Tried again with the next word, or on the next connection.
        held.saving = false;
        held.saved = undefined;
      },
    );
  };
  const soon = (held: Held) => {
    callOff(held);
    if (held.read && !held.sending) held.cancel = wait(() => flush(held));
  };
  const changeFile = (place: Place, id: string, change: Partial<Attached>) => {
    const held = at(place);
    const mend = (files: readonly Attached[]) => files.map((f) => (f.id === id ? { ...f, ...change } : f));
    const { files, aside } = held.box;
    show(held, { files: mend(files), ...(aside && { aside: { ...aside, files: mend(aside.files) } }) });
  };
  const accepted = (place: Place, sent: Sent, dropsDraft: boolean) => {
    const held = at(place);
    const { text, files, aside, to } = held.box;
    // Words typed and files added since it went out are not part of it.
    const same = text === sent.text;
    held.sending = false;
    held.tried = undefined;
    held.saved = dropsDraft ? "" : undefined;
    held.dropped = false;
    show(held, {
      text: join(same ? "" : text, aside?.text ?? ""),
      files: [...files.filter((f) => !sent.files.some((s) => s.id === f.id)), ...(aside?.files ?? [])],
      to: same ? undefined : to,
      editing: undefined,
      aside: undefined,
    });
    flush(held);
  };

  return {
    watch: (changed: () => void) => {
      watchers.add(changed);
      return () => {
        watchers.delete(changed);
      };
    },
    get: (place: Place): Box => all.get(keyOf(place))?.box ?? EMPTY,
    type: (place: Place, text: string) => {
      const held = at(place);
      show(held, { text });
      soon(held);
    },
    pick: (place: Place, to: string | undefined) => show(at(place), { to }),

    /** Whether what was in the box is on its way. A `steer` or a room's message has no nonce, so nothing else goes
     * out until it is answered, on whatever screen the box is shown again. */
    sending: (place: Place): boolean => at(place).sending,
    /** Whether a save is on its way: a change the service tells of meanwhile is older than that save, or is that save. */
    saving: (place: Place): boolean => at(place).saving,
    /** The service says its draft is `draft`; `said`: the messages of the conversation, those that wait too. */
    came: (place: Place, draft: string, said: readonly Said[]) => {
      const held = at(place);
      const { tried } = held;
      // Its answer was lost, but the message got there.
      if (tried && !held.sending && said.some((m) => m.nonce === tried.sent.nonce)) accepted(place, tried.sent, true);
      const first = !held.read;
      held.read = true;
      if (held.sending || held.saving) return;
      const own = draftOf(held);
      if (first) {
        held.saved = draft;
        if (draft && own !== draft) setDraft(held, join(draft, own));
      } else if (own !== held.saved) {
        // Typed here since the last save.
        held.saved = draft;
      } else if (draft) {
        held.saved = draft;
        held.dropped = false;
        if (own !== draft) setDraft(held, draft);
      } else if (own && said.some((m) => since(held, own, m))) {
        held.saved = "";
        held.dropped = false;
        setDraft(held, "");
      } else if (own) {
        held.dropped = true;
      }
      hear(held, said);
      // The service's draft is `draft`: what was said by now was not made from it.
      if (draft) held.mark = held.heard.size;
      soon(held);
    },
    /** A message came into the chat: the one a draft that went away was made into, maybe. */
    said: (place: Place, message: Said) => {
      const held = at(place);
      const own = draftOf(held);
      const made = held.dropped && !held.sending && own === held.saved && since(held, own, message);
      hear(held, [message]);
      if (!made) return;
      held.saved = "";
      held.dropped = false;
      setDraft(held, "");
    },
    /** Messages from further back were read: none of them is news. */
    older: (place: Place, messages: readonly Said[]) => {
      for (const { nonce } of messages) at(place).heard.set(nonce, -1);
    },
    /** The screen with the box goes away. */
    leave: (place: Place) => {
      const held = at(place);
      if (held.dropped) held.saved = undefined;
      flush(held);
    },
    /** Saves what is not saved yet: on a new connection, and before the page is put away. */
    saveAll: () => {
      for (const held of all.values()) flush(held);
    },

    /**
     * What is in the box goes out now, as `message`. No draft is saved meanwhile: the service drops it when it takes the
     * message. The same message has the same nonce until it is taken, so that a second try is not a second message.
     */
    begin: (place: Place, message: string): Sent => {
      const held = at(place);
      callOff(held);
      held.sending = true;
      show(held, {});
      const { text, files } = held.box;
      const nonce = held.tried?.message === message ? held.tried.sent.nonce : crypto.randomUUID();
      const sent = { text, files, nonce };
      held.tried = { message, sent };
      return sent;
    },
    /** The service took it; `dropsDraft`: and let go of the draft (PROTOCOL.md: a new prompt does, `steer` and a repeat do not). */
    accepted,
    /** The service did not take it: it stays in the box. `again`: a next try is a new message. */
    refused: (place: Place, again = false) => {
      const held = at(place);
      held.sending = false;
      if (again) held.tried = undefined;
      // The draft may be gone all the same.
      held.saved = undefined;
      show(held, {});
      soon(held);
    },
    /** A message that did not come from the box was taken, and the service dropped the draft with it. */
    again: (place: Place) => {
      const held = at(place);
      if (!draftOf(held)) return;
      held.saved = undefined;
      held.dropped = false;
      soon(held);
    },

    edit: (place: Place, message: Said) => {
      const held = at(place);
      const { text, files, editing, aside } = held.box;
      const before = editing && aside ? aside : { text: join(text, aside?.text ?? ""), files: [...files, ...(aside?.files ?? [])] };
      show(held, { text: message.text, files: [], editing: message.nonce, aside: before });
    },
    cancelEdit: (place: Place) => {
      const held = at(place);
      show(held, { text: "", files: [], ...held.box.aside, editing: undefined, aside: undefined });
      soon(held);
    },
    /** The chat went back to before the edited message, which is only in the box now: a second try only sends. */
    rewound: (place: Place) => show(at(place), { editing: undefined }),
    /** Puts a message in the box, before what is there. `nonce`: of a try that may have got through. */
    offer: (place: Place, text: string, nonce?: string) => {
      const held = at(place);
      const own = draftOf(held);
      if (own.trim() !== text.trim()) setDraft(held, join(text, own));
      const { box } = held;
      if (nonce && !box.editing && messageOf(box) === text) held.tried = { message: text, sent: { text: box.text, files: box.files, nonce } };
      soon(held);
    },

    attach: (place: Place, name: string): string => {
      const held = at(place);
      const id = crypto.randomUUID();
      show(held, { files: [...held.box.files, { id, name }] });
      return id;
    },
    attached: (place: Place, id: string, path: string) => changeFile(place, id, { path }),
    failed: (place: Place, id: string, error: string) => changeFile(place, id, { error }),
    detach: (place: Place, id: string) => {
      const held = at(place);
      show(held, { files: held.box.files.filter((f) => f.id !== id) });
    },
  };
}
