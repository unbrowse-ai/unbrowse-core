// SHA-256, in hex: the fingerprint of a report's problem (./report.js) and the key of an install's daily count
// (./store.js) are both made with it.

/** The SHA-256 of `text`, in hex.
 *  @param {string} text */
export async function sha256hex(text) {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
}
