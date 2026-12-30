/** What the service says of the ChatGPT sign-in (`get_chatgpt`). */
export type ChatGptSign = {
  signedIn: boolean;
  /** A registration is saved: another account can be asked for. */
  registered?: boolean;
  /** The address of the sign-in that waits for the browser. */
  signingIn?: string | null;
  /** That sign-in uses the saved registration, which OpenAI may refuse on its own page. */
  reusing?: boolean;
};

/** What to do if OpenAI's page refuses the saved registration: said only while a sign-in that
 * uses it waits for the browser. */
export const refusedLine = ({ signingIn, reusing }: ChatGptSign) => (signingIn && reusing ? "If the page shows an error, cancel and sign in again." : "");

/** What a `chatgpt_changed` frame says of the sign-in that failed; nothing for any other news,
 * which takes an earlier failure away. */
export const signInError = (frame: { type?: unknown; error?: unknown }) => (typeof frame.error === "string" ? frame.error : "");

export type ChatGptAction = "signOut" | "signIn" | "another" | "reopen" | "cancel";

/** What can be done: by the sign-in itself, and, while one waits for the browser, under its line. */
export function chatgptActions({ signedIn, registered, signingIn }: ChatGptSign): { sign: ChatGptAction[]; waiting: ChatGptAction[] } {
  if (signingIn) return { sign: signedIn ? ["signOut"] : [], waiting: ["reopen", "another", "cancel"] };
  if (signedIn) return { sign: ["signOut", "another"], waiting: [] };
  return { sign: registered ? ["signIn", "another"] : ["signIn"], waiting: [] };
}
