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

The last tool results the agent saw (cut):
{seen}

Did a tool reply say the page needs clicks or typing? {needed_hands}

The same task in a plain browser:
{reference}

Decide four things:
1. agrees_with_browser: when the browser answered, does the agent's answer agree with it? The same records, values
   and facts the task asks for, allowing what two visits minutes apart can differ in (an order that shifts, a price
   that moved, a newer item at the top). An answer that found fewer items because it searched more narrowly than the
   task asks does not agree. null when the browser could not get the data.
2. meets_check: is the answer right? When the browser answered, it is right when it agrees with the browser and does
   what the task asks; the browser's answer is the standard, and the check only says what shape the task wants.
   When the browser could not get the data, apply the check to the answer exactly as written. Do not reward an answer
   for being plausible, and do not fail it because you would have answered differently. `{{session}}` is the node's
   mark for a value it hid: where the answer says `{{session}}` in place of the site's own value (a link, a name, a
   field), that value is missing.
3. check_stale: true when the browser answered and its answer itself fails the check as written: the site has moved
   on from the check, and a person should update it. Otherwise false.
4. finished: did the agent finish the task it was given? If the page needed clicks or typing, it is finished only if
   the tool results show the agent did them and read the result. If no clicks were needed, it is finished.

Reply with exactly one JSON object in a ```json code block and nothing after it:
```json
{{"agrees_with_browser": true, "meets_check": true, "check_stale": false, "finished": true, "why": "one sentence naming what in the answer agrees with or differs from the browser's, or meets or misses the check"}}
```
