const empty = new Uint8Array(0);
export class BodyLimitError extends Error {}
export const limit = (raw: unknown, name: string, fallback: number, max: number) => {
  const n = typeof raw === "string" && /^[0-9]+$/.test(raw) ? Number(raw) : raw ?? fallback;
  if (typeof n !== "number" || !Number.isSafeInteger(n) || n < 1 || n > max) throw new RangeError(name + " is out of range");
  return n;
};
export async function readBody(message: Request | Response, max: number, signal: AbortSignal) {
  signal.throwIfAborted();
  if (!message.body) return empty;
  const r = message.body.getReader(), chunks: Uint8Array[] = []; let size = 0, done = false;
  const cancel = () => { void r.cancel().catch(() => {}); };
  signal.addEventListener("abort", cancel, { once: true });
  try {
    if (Number(message.headers.get("content-length")) > max) throw new BodyLimitError();
    for (;;) { const next = await r.read(); signal.throwIfAborted(); if (next.done) { done = true; break; } size += next.value.length; if (size > max) throw new BodyLimitError(); if (next.value.length) chunks.push(next.value); }
    if (chunks.length < 2) return chunks[0] ?? empty;
    const out = new Uint8Array(size); let at = 0; for (const chunk of chunks) { out.set(chunk, at); at += chunk.length; } return out;
  } finally { signal.removeEventListener("abort", cancel); if (!done) cancel(); r.releaseLock(); }
}
export function headerPairs(headers: Headers): Array<[string, string]> {
  const h = headers as Headers & { getAll?: (name: string) => string[]; getSetCookie?: () => string[] };
  const cookies = h.getSetCookie?.() ?? h.getAll?.("Set-Cookie") ?? [], out: Array<[string, string]> = [];
  h.forEach((v, k) => { if (k !== "set-cookie" || !cookies.length) out.push([k, v]); });
  for (const c of cookies) out.push(["set-cookie", c]); return out;
}
