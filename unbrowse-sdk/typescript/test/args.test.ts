// What goes to the node: this package's arguments as the agent API takes them.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fieldsArg, inputStrings, omitEmpty, pageArg, reportTool } from "../src/args.js";

test("inputs go as strings, whatever they were given as", () => {
  assert.deepEqual(inputStrings({ q: "rust", page: 2, all: false }), { q: "rust", page: "2", all: "false" });
  assert.deepEqual(inputStrings({}), {});
});

test("an empty optional text, and an empty list of fields, aren't sent", () => {
  assert.deepEqual([omitEmpty(""), omitEmpty(undefined), omitEmpty("x")], [undefined, undefined, "x"]);
  assert.deepEqual([fieldsArg(undefined), fieldsArg([]), fieldsArg(["a"])], [undefined, undefined, ["a"]]);
});

test("a page goes as its url, with its own goal and inputs when it has them", () => {
  assert.deepEqual(pageArg("https://a.example/1"), { url: "https://a.example/1" });
  assert.deepEqual(pageArg({ url: "https://a.example/2", goal: "g", inputs: { n: 2 } }), { url: "https://a.example/2", goal: "g", inputs: { n: "2" } });
  assert.deepEqual(JSON.parse(JSON.stringify(pageArg({ url: "https://a.example/3", goal: "" }))), { url: "https://a.example/3" }, "an empty goal isn't sent");
});

test("a report names its tool as the node takes it, with or without unbrowse_", () => {
  assert.equal(reportTool("do"), "unbrowse_do");
  assert.equal(reportTool("unbrowse_call"), "unbrowse_call");
  assert.equal(reportTool(undefined), undefined);
  assert.equal(reportTool("scrape"), "scrape", "a name this client doesn't know is the node's to take or refuse");
});
