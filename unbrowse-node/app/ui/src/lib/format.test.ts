import { expect, test } from "bun:test";
import { cashedOut } from "./format";

test("a cash-out with nothing earned doesn't read as sent", () => {
  expect(cashedOut("")).toBe("Nothing was ready to cash out yet.");
  expect(cashedOut("0xabc")).toBe("Sent.");
});
