// The worker's side of HTTP: answers, and reading a JSON body within a size. The only headers the worker reads are
// here, and they are the body's type and length: never the caller's address, user agent or country.

/** An answer: `body` as JSON, or none.
 *  @param {number} status @param {unknown} [body] */
export function answer(status, body) {
  return new Response(body === undefined ? null : JSON.stringify(body), {
    status,
    headers: body === undefined ? {} : { "content-type": "application/json" },
  });
}

/** Whether the request says its body is JSON.
 *  @param {Request} request */
function isJson(request) {
  return (request.headers.get("content-type") || "").toLowerCase().startsWith("application/json");
}

/** The request's body as text, or null when it is longer than `limit` bytes.
 *  @param {Request} request @param {number} limit @returns {Promise<string | null>} */
async function readCapped(request, limit) {
  const declared = Number(request.headers.get("content-length"));
  if (Number.isFinite(declared) && declared > limit) return null;
  if (!request.body) return "";
  const reader = request.body.getReader();
  /** @type {Uint8Array[]} */
  const chunks = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.byteLength;
    if (size > limit) {
      await reader.cancel();
      return null;
    }
    chunks.push(value);
  }
  const all = new Uint8Array(size);
  let at = 0;
  for (const c of chunks) {
    all.set(c, at);
    at += c.byteLength;
  }
  return new TextDecoder().decode(all);
}

/** A POSTed JSON body of at most `limit` bytes, parsed; or the answer that refuses it (405, 415, 413, 400).
 *  `post` says what to POST, and `per` what one body is, in those answers.
 *  @param {Request} request @param {{ limit: number, post: string, per: string }} rules
 *  @returns {Promise<{ refused: Response, body?: undefined } | { refused?: undefined, body: unknown }>} */
export async function readJson(request, { limit, post, per }) {
  if (request.method !== "POST") return { refused: answer(405, { error: post }) };
  if (!isJson(request)) return { refused: answer(415, { error: "send JSON" }) };
  const text = await readCapped(request, limit);
  if (text === null) return { refused: answer(413, { error: `at most ${limit} bytes ${per}` }) };
  try {
    return { body: JSON.parse(text) };
  } catch {
    return { refused: answer(400, { error: "not JSON" }) };
  }
}
