# The SDKs' generated layers

The node writes its API to `unbrowse-node/agent-api.json` from its own registries: the agent primitives, each with the
description MCP lists it with (`PRIMITIVES` in `app/src/api.rs`), the owner's commands (`OWNER_COMMANDS` in `app/src/commands.rs`) and the records
they answer (`app/src/apischema.rs`). `generate.py` writes from that file what can be written mechanically, so the SDKs
and the web window can't drift from what the node runs:

| File | What it holds |
|---|---|
| `unbrowse-sdk/typescript/src/generated.ts` | The node's records as wire types (snake case, exactly as the schemas say), the agent primitives' requests (`primitiveRequest`), and `OwnerCommands`, the base `UnbrowseOwner` extends, with one method per owner command |
| `unbrowse-sdk/python/src/unbrowse/_generated.py` | The same for Python: TypedDicts, `primitive_request`, and `OwnerCommands` |
| `unbrowse-sdk/typescript/src/adapters/tools.ts`, `unbrowse-sdk/python/src/unbrowse/adapters/_tools.py` | Each agent primitive as a framework tool: the MCP server's name, description and input schema, which the LangChain, Vercel AI SDK, Mastra and OpenAI Agents adapters make their tools from. Each description opens with a line on when to use the tool (`WHEN` in `generate.py`), so a model calls it before writing a scraper, opening a browser or saying a site can't be read |
| `unbrowse-node/window/src/door_commands.zig` | The commands the web window's page may send (the node asks the owner itself before those marked `asked`); `door.zig` judges by them |
| `integrations/openclaw/openclaw.plugin.json`, `integrations/hermes/plugin.yaml`, `integrations/hermes/tools.py` | Only the plugins' lists of the node's tools (`contracts.tools` and `toolMetadata`, `provides_tools`, `TOOL_NAMES`); the rest of each file is the plugin's own |
| The plugins' copies of `skills/unbrowse` | As `integrations/sync-skills.py` makes them |

**Generated files are never edited by hand.** A change to what the node takes or answers is made in the node's
registries; then:

```bash
cd unbrowse-node && UNBROWSE_WRITE_AGENT_API=1 cargo test -p unbrowse-node-app the_agent_api_manifest_is_current
cd .. && python3 unbrowse-sdk/codegen/generate.py   # or: cd unbrowse-sdk/typescript && npm run gen
```

`--check` writes nothing and fails, naming each stale file; CI runs it (`npm run gen:check` does the same). `--spec`
reads another manifest, to see what a change would write. The generator needs Python 3.9+ and nothing else, and
writes the same bytes every run.

Its own tests: `python3 -m unittest discover -s unbrowse-sdk/codegen -p 'test_*.py'` (CI runs them). It stays one file, since
`integrations/check.py` runs it isolated (`python3 -I`), where a module beside it can't be imported.

The hand-written clients sit on top: `client.ts`/`client.py` keep the agent API's friendly camel case (TypeScript) and
dataclasses (Python), reading the wire types, so a field the node renames fails to compile rather than reading as
undefined; `owner.ts`/`owner.py` add the live events, a walk's picture and a few friendlier forms to the generated
methods.

When `agent-api.json` changes on main, the **SDK polish** workflow (`.github/workflows/sdk-polish.yml`) runs the
generator and has Claude draft the rest in a pull request: friendlier methods where a new primitive or command
deserves one, the READMEs' tables, and the unbrowse skill. It never pushes to main, and never edits a generated file.
