/** What the service says of the ChatGPT sign-in (`get_chatgpt`). */
export type ChatGptSign = {
  signedIn: boolean;
  /** A registration is saved: another account can be asked for. */
  registered?: boolean;
  /** The address of the sign-in that waits for the browser. */
  signingIn?: string | null;
};

export type ChatGptAction = "signOut" | "signIn" | "another" | "reopen" | "cancel";

/** What can be done: by the sign-in itself, and, while one waits for the browser, under its line. */
export function chatgptActions({ signedIn, registered, signingIn }: ChatGptSign): { sign: ChatGptAction[]; waiting: ChatGptAction[] } {
  if (signingIn) return { sign: signedIn ? ["signOut"] : [], waiting: ["reopen", "another", "cancel"] };
  if (signedIn) return { sign: ["signOut", "another"], waiting: [] };
  return { sign: registered ? ["signIn", "another"] : ["signIn"], waiting: [] };
}
