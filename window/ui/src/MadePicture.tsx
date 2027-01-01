import { useEffect, useState } from "react";
import { request } from "./service.ts";

/** How high (px) a picture is at most. */
const HIGH = 360;

/** A picture the bot made (PROTOCOL.md, Pictures the bot makes): its file is read when its line comes into view. */
export function MadePicture({ bot, path, width, height }: { bot: string; path: string; width: number; height: number }) {
  const [src, setSrc] = useState<string>();
  const [gone, setGone] = useState(false);
  useEffect(() => {
    let over = false;
    request<{ mime: string; data: string }>("get_picture", { bot, path }).then(
      ({ mime, data }) => over || setSrc(`data:${mime};base64,${data}`),
      () => over || setGone(true),
    );
    return () => {
      over = true;
    };
  }, [bot, path]);
  if (gone) return <p className="note">This picture cannot be shown.</p>;
  // Until it is there an empty picture of its size has its place, so that nothing moves when it comes.
  const empty = `data:image/svg+xml,%3Csvg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}"/%3E`;
  const wide = Math.min(width, Math.round((HIGH * width) / height));
  return <img className="made" src={src ?? empty} width={wide} height={Math.round((wide * height) / width)} alt="The picture the bot made" onError={() => setGone(true)} />;
}
