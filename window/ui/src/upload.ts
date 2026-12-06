import { request } from "./service.ts";

/** Bytes per part: as base64 they stay well under the service's 1 MiB line. */
export const PART = 512 * 1024;
/** The service's limit for one file (PROTOCOL.md, `attach`); a larger one is not even read. */
export const MAX = 25 * 1024 * 1024;

/** Sends the file to the bot's `attachments/` folder and gives its path there. */
export async function upload(bot: string, file: File): Promise<string> {
  if (file.size > MAX) throw new Error("a file may be at most 25 MiB");
  const bytes = new Uint8Array(await file.arrayBuffer());
  if (bytes.byteLength > MAX) throw new Error("a file may be at most 25 MiB");
  let id: string | undefined;
  for (let at = 0; ; at += PART) {
    const part = bytes.subarray(at, at + PART);
    let binary = "";
    for (let i = 0; i < part.length; i += 0x8000) binary += String.fromCharCode(...part.subarray(i, i + 0x8000));
    const last = at + PART >= bytes.length;
    const fields = { bot, data: btoa(binary), last, ...(id ? { upload: id } : { name: file.name }) };
    const reply = await request<{ upload?: string; path?: string }>("attach", fields);
    if (last) {
      if (typeof reply?.path !== "string" || reply.path.length === 0) {
        throw new Error("attach reply missing path");
      }
      return reply.path;
    }
    if (typeof reply?.upload !== "string" || reply.upload.length === 0) {
      throw new Error("attach reply missing upload id");
    }
    id = reply.upload;
  }
}
