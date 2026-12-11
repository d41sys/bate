/** Moves `moved` to `onto`'s index in `ids`, or returns `undefined` if either is missing or identical. */
export function reorderIds(ids: readonly string[], moved: string, onto: string): string[] | undefined {
  const from = ids.indexOf(moved);
  const to = ids.indexOf(onto);
  if (from === -1 || to === -1 || from === to) return undefined;
  const next = [...ids];
  next.splice(from, 1);
  next.splice(to, 0, moved);
  return next;
}

/** Returns a normalized URL string when `href` uses `http:` or `https:`, otherwise `undefined`. */
export function safeBrowserUrl(href: string): string | undefined {
  try {
    const url = new URL(href);
    return url.protocol === "http:" || url.protocol === "https:" ? url.href : undefined;
  } catch {
    return undefined;
  }
}

/** Computes the next focused index for a WAI-ARIA menu on ArrowUp/ArrowDown/Home/End, or `undefined` when empty or unhandled. */
export function nextMenuIndex(key: string, current: number, length: number): number | undefined {
  if (length <= 0) return undefined;
  switch (key) {
    case "Home":
      return 0;
    case "End":
      return length - 1;
    case "ArrowDown":
      return current < 0 ? 0 : (current + 1) % length;
    case "ArrowUp":
      return current <= 0 ? length - 1 : current - 1;
    default:
      return undefined;
  }
}
