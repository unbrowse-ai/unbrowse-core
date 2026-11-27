A web research agent was given this task and has answered it. The same task was also done just now with a plain
browser and none of the agent's tools. Judge the agent's answer against what that browser found, and against the
task's check only where the browser found nothing to hold it to.

Task: {task}
Start page: {url}

The check, as written: `{check}`
In words: {check_words}

The agent's final JSON:
```json
{answer}
```

The tool results the agent saw, in order (numbered and cut when long):
{seen}

Did a tool reply say the page needs clicks or typing? {needed_hands}

The same task in a plain browser:
{reference}

Decide four things:
1. agrees_with_browser: when the browser answered, does the agent's answer agree with it? The same records, values
   and facts the task asks for, allowing what two visits minutes apart can differ in (an order that shifts, a price
   that moved, a newer item at the top). An answer that found fewer items because it searched more narrowly than the
   task asks does not agree. null when the browser could not get the data.
2. meets_check: is the answer (its "answer" text and its "items") right? When the browser answered, it is right when it
   agrees with the browser and does what the task asks; the browser's answer is the standard, and the check only says
   what shape the task wants. When the browser could not get the data, apply the check to the answer exactly as
   written. Do not reward an answer for being plausible, and do not fail it because you would have answered
   differently. `{{session}}` is the node's mark for a value it hid: where the answer says `{{session}}` in place of the
   site's own value (a link, a name, a field), that value is missing.
3. check_stale: true when the browser answered and its answer itself fails the check as written: the site has moved
   on from the check, and a person should update it. Otherwise false.
4. finished: did the agent finish the task it was given? Judge the path that supplied the answer. If that path needed
   clicks or typing, the tool results must show the agent did them and read the result. If a different path asked for
   interaction and did not answer, that alone does not make the path that returned the data unfinished.
   A successful direct read of an allowed source can finish the task when the tool results show the evidence there.
   A successful browser interaction may return only `✓ Done`. Read that reply together with the next tool results.
   If they show the new page content or controls the interaction opened and the agent read the requested data from
   there, that sequence can show completion. `✓ Done` by itself does not establish what changed.

Reply with exactly one JSON object in a ```json code block and nothing after it:
```json
{{"agrees_with_browser": true, "meets_check": true, "check_stale": false, "finished": true, "why": "one sentence naming what in the answer agrees with or differs from the browser's, or meets or misses the check"}}
```
