import type { Frequency, Routine } from "./types.ts";

/** The unit of each recurring frequency, in the plural. */
export const EVERY: Partial<Record<Frequency, string>> = {
  minutes: "minutes",
  hourly: "hours",
  daily: "days",
  weekly: "weeks",
  monthly: "months",
  yearly: "years",
};

/** `ms` as the value of a `datetime-local` field, in this device's zone; empty when there is none. */
export function localTime(ms?: number): string {
  if (!ms) return "";
  const at = new Date(ms);
  const two = (n: number) => String(n).padStart(2, "0");
  return `${String(at.getFullYear()).padStart(4, "0")}-${two(at.getMonth() + 1)}-${two(at.getDate())}T${two(at.getHours())}:${two(at.getMinutes())}`;
}

/** When a routine runs, in words. */
export function when(r: Pick<Routine, "schedule">, now = Date.now()): string {
  const s = r.schedule;
  if (!s) return "Not on a schedule";
  if (s.frequency === "once") {
    if (typeof s.runAtMs === "number" && Number.isFinite(s.runAtMs) && s.runAtMs > 0) {
      return `Once · ${dayTime(s.runAtMs, now)}`;
    }
    const time = s.time?.trim();
    return time ? `Once at ${time}` : "Once";
  }
  const unit = EVERY[s.frequency] ?? s.frequency;
  const every = s.interval === 1 ? unit.replace(/s$/, "") : `${s.interval} ${unit}`;
  const time = s.time?.trim();
  return time ? `Every ${every} from ${time}` : `Every ${every}`;
}

const DAY = 86_400_000;
export const clock = (ms: number) => new Date(ms).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
/** The line an empty conversation opens with, for the hour of the day (0 to 23). */
export const greeting = (hour: number) => (hour < 5 ? "It's late." : hour < 12 ? "Good morning." : hour < 18 ? "Good afternoon." : "Good evening.");
export const midnight = (ms: number) => new Date(new Date(ms).setHours(0, 0, 0, 0)).getTime();
// Whole calendar days apart; a day of 23 or 25 hours (the clocks changed) still counts as one.
const daysApart = (ms: number, now: number) => Math.round((midnight(ms) - midnight(now)) / DAY);

/** The day alone: "Today", "Tomorrow", "Yesterday", the weekday within six days either way ("Fri"), else the date ("12 Nov"; the year too when it is not this one). */
export function day(ms: number, now = Date.now()): string {
  const apart = daysApart(ms, now);
  if (apart === 0) return "Today";
  if (apart === 1) return "Tomorrow";
  if (apart === -1) return "Yesterday";
  const at = new Date(ms);
  if (Math.abs(apart) <= 6) return at.toLocaleDateString(undefined, { weekday: "short" });
  const year = at.getFullYear() !== new Date(now).getFullYear();
  return at.toLocaleDateString(undefined, { day: "numeric", month: "short", ...(year && { year: "numeric" as const }) });
}

/**
 * When, short, for a row of a list: "Today 08:00", "Tomorrow 08:00", "Yesterday 11:41", the weekday and time
 * within six days either way ("Fri 17:30"), else the date alone.
 * The clock is the system's: 12 or 24 hours as its locale has it.
 */
export const dayTime = (ms: number, now = Date.now()): string => (Math.abs(daysApart(ms, now)) <= 6 ? `${day(ms, now)} ${clock(ms)}` : day(ms, now));

/** How long something took, short: "12 s", "2 min 5 s", "1 h 4 min". */
export function took(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min ${s % 60} s`;
  return `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`;
}
