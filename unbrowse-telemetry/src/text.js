// Text as it may sit in an issue, whatever it says: nothing hidden, no control characters, within a length.

/** Zero-width characters, bidi controls and the byte-order mark: they hide or reorder text.
 *  @param {number} cp */
function isInvisible(cp) {
  return (cp >= 0x200b && cp <= 0x200f) || (cp >= 0x202a && cp <= 0x202e) || (cp >= 0x2066 && cp <= 0x2069) || cp === 0xfeff;
}

/** @param {string} text */
export function stripInvisible(text) {
  return Array.from(text)
    .filter((c) => !isInvisible(/** @type {number} */ (c.codePointAt(0))))
    .join("");
}

/** At most `max` characters, cut with an ellipsis.
 *  @param {string} s @param {number} max */
export function cap(s, max) {
  const chars = Array.from(s);
  return chars.length <= max ? s : chars.slice(0, max - 1).join("") + "…";
}

/** No control characters but newlines and tabs, and nothing invisible; one line when `oneLine`.
 *  @param {string} s @param {{ oneLine: boolean }} how */
export function clean(s, { oneLine }) {
  // eslint-disable-next-line no-control-regex -- control characters are what this removes
  let t = stripInvisible(s).replace(/[\u0000-\u0008\u000b-\u001f\u007f]/g, "");
  if (oneLine) t = t.replace(/[\n\t]+/g, " ");
  return t.trim();
}
