import type { ChatGptAction } from "./chatgpt.ts";
import { openInBrowser, request } from "./service.ts";

const begin = (another: boolean) => request<{ url: string }>("sign_in_chatgpt", another ? { another } : {}).then((d) => openInBrowser(d.url));

const ACTIONS: Record<ChatGptAction, { label: string; kind?: string; act: (url: string) => Promise<unknown> | void }> = {
  signOut: { label: "Sign out", act: () => request("sign_out_chatgpt") },
  signIn: { label: "Sign in with ChatGPT", kind: "primary", act: () => begin(false) },
  another: { label: "Use another account", kind: "ghost", act: () => begin(true) },
  reopen: { label: "Open the page again", act: (url) => openInBrowser(url) },
  cancel: { label: "Cancel", kind: "ghost", act: () => request("cancel_chatgpt_sign_in") },
};

/** The buttons of `actions`; `run` takes what each one asks of the service. */
export function ChatGptActions({ actions, url, run }: { actions: ChatGptAction[]; url?: string | null; run: (p: Promise<unknown>) => void }) {
  return actions.map((a) => {
    const { label, kind, act } = ACTIONS[a];
    return (
      <button
        key={a}
        type="button"
        className={kind}
        onClick={() => {
          const asked = act(url ?? "");
          if (asked) run(asked);
        }}
      >
        {label}
      </button>
    );
  });
}
