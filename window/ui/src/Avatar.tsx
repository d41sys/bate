import type { CSSProperties } from "react";
import { BOT_ICONS } from "./icons.ts";
import { MASCOTS } from "./Mascot.tsx";
import type { Bot } from "./types.ts";

const letter = (name: string) => [...name][0]?.toUpperCase();

/** A sign on its colour: the mascot or icon of that name, else the characters given before there were icons, else the first letter. The name is always beside it. */
export const Face = ({ avatar, name, color }: { avatar: string; name: string; color?: string }) => {
  const Icon = BOT_ICONS.get(avatar);
  const mascot = MASCOTS.get(avatar);
  return (
    <span className="avatar" aria-hidden="true" style={{ "--tint": color || undefined } as CSSProperties}>
      {mascot ? (
        <svg className="mascot" viewBox="-0.5 -0.5 1 1">{mascot}</svg>
      ) : Icon ? (
        <Icon />
      ) : (
        // Emoji or a letter or two show as they are; a longer name this page does not know does not.
        ([...avatar].length <= 2 && avatar) || letter(name)
      )}
    </span>
  );
};

export const Avatar = ({ bot }: { bot: Bot }) => <Face avatar={bot.avatar} name={bot.name} color={bot.color} />;

/** The choice of a bot's icon: its first letter, or one of the set. Radio buttons, so the arrow keys go through them. */
export const IconPicker = ({ value, name, onChange }: { value: string; name: string; onChange: (avatar: string) => void }) => (
  <span className="icon-picker" role="radiogroup" aria-label="Icon">
    {["", ...BOT_ICONS.keys()].map((key) => {
      const Icon = BOT_ICONS.get(key);
      return (
        <span key={key} data-tip={key || "First letter"}>
          <input type="radio" name="bot-icon" aria-label={key || "First letter"} checked={value === key} onChange={() => onChange(key)} />
          {Icon ? <Icon /> : letter(name) || "A"}
        </span>
      );
    })}
  </span>
);
