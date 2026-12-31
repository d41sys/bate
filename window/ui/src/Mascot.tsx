import type { ReactNode } from "react";

/** The eyes of a mascot, on its body. */
const eyes = (x: number, y: number) => (
  <g className="eyes">
    <ellipse cx={-x} cy={y} rx="0.065" ry="0.085" />
    <ellipse cx={x} cy={y} rx="0.065" ry="0.085" />
  </g>
);

/** The mascots a bot can have, by the name kept as its avatar (`MASCOTS` in `native/src/avatars.rs`), drawn small in a box 1 across with its middle at 0. */
export const MASCOTS: ReadonlyMap<string, ReactNode> = new Map<string, ReactNode>([
  ["m-cat", <><ellipse cy="0.08" rx="0.39" ry="0.32" /><path d="M-.36 .02-.32-.4-.05-.19ZM.36 .02.32-.4.05-.19Z" />{eyes(0.15, 0.07)}</>],
  ["m-ghost", <><path d="M-.33-.07a.33.33 0 0 1 .66 0V.4L.22.28.11.4 0 .28-.11.4-.22.28-.33.4Z" />{eyes(0.12, -0.05)}</>],
  ["m-sprout", <><ellipse cy="0.15" rx="0.31" ry="0.28" /><path d="M-.035 0V-.28H.035V0ZM0-.24Q.1-.47.31-.39Q.18-.19 0-.24ZM0-.24Q-.1-.47-.31-.39Q-.18-.19 0-.24Z" />{eyes(0.12, 0.13)}</>],
  ["m-drop", <><path d="M0-.42.265-.035A.31.31 0 1 1-.265-.035Z" />{eyes(0.12, 0.12)}</>],
  ["m-blob", <><circle r="0.4" />{eyes(0.12, -0.05)}</>],
  ["m-orb", <><circle r="0.38" /><circle className="eyes" cx="-0.11" cy="-0.11" r="0.11" /></>],
  ["m-bot", <><circle cy="-0.37" r="0.055" /><path d="M-.02-.33H.02V-.2H-.02Z" /><rect x="-0.36" y="-0.22" width="0.72" height="0.56" rx="0.16" />{eyes(0.12, 0.01)}</>],
  ["m-ring", <><circle className="rim" r="0.36" /><circle r="0.11" /></>],
]);
