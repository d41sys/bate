import type { ChatGptAction } from "./chatgpt.ts";
import { openInBrowser, request } from "./service.ts";

const begin = (another: boolean) => request<{ url: string }>("sign_in_chatgpt", another ? { another } : {}).then((d) => openInBrowser(d.url));

const ACTIONS: Record<ChatGptAction, { label: string; short?: string; kind?: string; act: (url: string) => Promise<unknown> | void }> = {
  signOut: { label: "Sign out", act: () => request("sign_out_chatgpt") },
  signIn: { label: "Sign in with ChatGPT", kind: "primary", act: () => begin(false) },
  another: { label: "Use another account", short: "Another account", kind: "ghost", act: () => begin(true) },
  reopen: { label: "Open the page again", short: "Open again", act: (url) => openInBrowser(url) },
  cancel: { label: "Cancel", kind: "ghost", act: () => request("cancel_chatgpt_sign_in") },
};

/**
 * The buttons of `actions`; `run` takes what each one asks of the service. `short`: under the line
 * that waits for the browser, where the words are few and the name stays whole.
 */
export function ChatGptActions({ actions, url, short, run }: { actions: ChatGptAction[]; url?: string | null; short?: boolean; run: (p: Promise<unknown>) => void }) {
  return actions.map((a) => {
    const { label, short: few, kind, act } = ACTIONS[a];
    return (
      <button
        key={a}
        type="button"
        className={kind}
        aria-label={label}
        onClick={() => {
          const asked = act(url ?? "");
          if (asked) run(asked);
        }}
      >
        {short && few ? few : label}
      </button>
    );
  });
}
