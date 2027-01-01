import type { RoutineCost, Spend, Tally, Tokens } from "./types.ts";

const number = new Intl.NumberFormat("en");

/** What a limit counts: input and output. The cached input is part of the input. */
export const total = (t: Tokens) => t.input + t.output;

/** "12,345 tokens". */
export function tokenCount(t: Tokens): string {
  const n = total(t);
  return `${number.format(n)} ${n === 1 ? "token" : "tokens"}`;
}

const tokensOf = (n: number) => tokenCount({ input: n, cached: 0, output: 0 });

/** A price that is known and above nothing, rounded up to a cent: never "$0.00". */
const withMoney = (tokens: string, micros?: number) => (micros ? `${tokens} · ≈ $${(Math.ceil(micros / 10_000) / 100).toFixed(2)}` : tokens);

/** What a run used: the money only when every request of it had a price. */
export const runUsed = (tokens: Tokens, costMicros?: number, unpriced?: boolean) => withMoney(tokenCount(tokens), unpriced ? undefined : costMicros);

/** What a month of a routine comes to, or a run of one that starts on an event. */
export function estimateText(cost: RoutineCost, scheduled: boolean): string | undefined {
  if (cost.month) return withMoney(`About ${tokensOf(cost.month)} a month`, cost.monthMicros);
  if (!scheduled && cost.perRun) return withMoney(`About ${tokensOf(cost.perRun)} a run`, cost.perRunMicros);
}

export const limitText = (cost: RoutineCost) => (cost.limit ? withMoney(`Token limit: ${tokensOf(cost.limit)} a day`, cost.limitMicros) : undefined);

/** What a period shows: its count with what it is made of, or that it is not counted when the server said nothing of every request. */
export function usedText(t: Tally): { value: string; hint: string } {
  if (t.unreported > 0 && total(t) === 0) return { value: "Not counted", hint: "The model server (or the agent) does not say what a request used." };
  const parts = `Input ${number.format(t.input)}${t.cached ? ` (${number.format(t.cached)} from the cache)` : ""}, output ${number.format(t.output)}.`;
  const missing = t.unreported > 0 ? ` ${number.format(t.unreported)} ${t.unreported === 1 ? "request was" : "requests were"} not reported and ${t.unreported === 1 ? "is" : "are"} not in it.` : "";
  return { value: tokenCount(t), hint: parts + missing };
}

/** What today cost: an estimate in dollars, that nothing is charged for it, or that the price is not known. */
export function spentText(spend: Spend, today: Tally): { value: string; hint?: string } {
  const { todayCents, unpriced } = spend;
  if (total(today) === 0 && unpriced === 0) return { value: "Nothing yet" };
  const value = todayCents > 0 ? `≈ $${(todayCents / 100).toFixed(2)}${unpriced > 0 ? " or more" : ""}` : unpriced > 0 ? "Price not known" : "No charge per use";
  if (unpriced > 0 && today.unreported > 0) return { value, hint: "Bate does not know what some requests cost, so the spend limit does not count them. Those the server gave no token count for are in no limit." };
  if (unpriced > 0) return { value, hint: "Bate has no published price for some requests, so the spend limit does not count them. A limit in tokens does." };
  return { value, hint: todayCents > 0 ? "An estimate from the provider’s published prices." : "A plan, or a model on this Mac." };
}
