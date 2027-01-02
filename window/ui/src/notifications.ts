import { dayTime } from "./times.ts";

export const NOTIFICATION_LEVELS = ["approvals_only", "briefs_and_approvals", "silent"] as const;
export type NotificationLevel = (typeof NOTIFICATION_LEVELS)[number];

export type NotificationPolicy = {
  level: NotificationLevel;
  quietStart: string;
  quietEnd: string;
  snoozeUntilMs: number;
};

export type QuietHours = Pick<NotificationPolicy, "quietStart" | "quietEnd">;
/**
 * What the boxes of the quiet hours show once the service has `next`. `had`: what they showed when nothing was typed in
 * them, or what was just saved from them; words typed since stay.
 */
export const quietBoxes = (typed: QuietHours, had: QuietHours, next: QuietHours): QuietHours =>
  typed.quietStart === had.quietStart && typed.quietEnd === had.quietEnd ? { quietStart: next.quietStart, quietEnd: next.quietEnd } : typed;

export const ONE_HOUR_MS = 3_600_000;

export function isNotificationLevel(value: string): value is NotificationLevel {
  return (NOTIFICATION_LEVELS as readonly string[]).includes(value);
}

/** Local 08:00 on the calendar day after `now`. */
export function untilTomorrowMs(now: number): number {
  const next = new Date(now);
  next.setHours(0, 0, 0, 0);
  next.setDate(next.getDate() + 1);
  next.setHours(8, 0, 0, 0);
  return next.getTime();
}

export function isSnoozed(snoozeUntilMs: number, now: number): boolean {
  return snoozeUntilMs > now;
}

export function snoozeSummary(snoozeUntilMs: number, now: number): string {
  return isSnoozed(snoozeUntilMs, now)
    ? `Snoozed until ${dayTime(snoozeUntilMs, now)}.`
    : "Hold all notifications for a while. What still waits is told after.";
}
