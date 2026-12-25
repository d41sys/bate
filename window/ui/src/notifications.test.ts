import assert from "node:assert/strict";
import { test } from "node:test";
import { isNotificationLevel, isSnoozed, ONE_HOUR_MS, snoozeSummary, untilTomorrowMs } from "./notifications.ts";

test("isNotificationLevel accepts only the three protocol levels", () => {
  assert.equal(isNotificationLevel("approvals_only"), true);
  assert.equal(isNotificationLevel("briefs_and_approvals"), true);
  assert.equal(isNotificationLevel("silent"), true);
  assert.equal(isNotificationLevel("loud"), false);
  assert.equal(isNotificationLevel(""), false);
});

test("untilTomorrowMs targets local 08:00 on the next calendar day", () => {
  const evening = new Date(2026, 10, 30, 21, 45, 0, 0).getTime();
  const target = new Date(untilTomorrowMs(evening));
  assert.equal(target.getFullYear(), 2026);
  assert.equal(target.getMonth(), 11);
  assert.equal(target.getDate(), 1);
  assert.equal(target.getHours(), 8);
  assert.equal(target.getMinutes(), 0);

  const earlyMorning = new Date(2026, 10, 30, 0, 15, 0, 0).getTime();
  const targetEarly = new Date(untilTomorrowMs(earlyMorning));
  assert.equal(targetEarly.getFullYear(), 2026);
  assert.equal(targetEarly.getMonth(), 11);
  assert.equal(targetEarly.getDate(), 1);
  assert.equal(targetEarly.getHours(), 8);
  assert.equal(targetEarly.getMinutes(), 0);
});

test("isSnoozed and snoozeSummary reflect active and expired snoozes", () => {
  const now = new Date(2026, 10, 30, 14, 0, 0, 0).getTime();
  assert.equal(isSnoozed(0, now), false);
  assert.equal(isSnoozed(now, now), false);
  assert.equal(isSnoozed(now + ONE_HOUR_MS, now), true);

  assert.equal(snoozeSummary(0, now), "Hold all notifications for a while. What still waits is told after.");
  assert.equal(snoozeSummary(now, now), "Hold all notifications for a while. What still waits is told after.");
  assert.match(snoozeSummary(now + ONE_HOUR_MS, now), /^Snoozed until Today /);
  assert.match(snoozeSummary(untilTomorrowMs(now), now), /^Snoozed until Tomorrow /);
});
