A web research agent was given this task and has answered it. Judge the answer against the task's check.

Task: {task}
Start page: {url}

The check, as written: `{check}`
In words: {check_words}

The agent's final JSON:
```json
{answer}
```

The tool results the agent saw, in time order (long results may be cut):
{seen}

Did a tool reply say the page needs clicks or typing? {needed_hands}

Decide two things:
1. meets_check: does the answer (its "answer" text and its "items") meet the check exactly as written? Apply the check
   to the answer as given. Do not reward an answer for being plausible, and do not fail it because you would have
   answered differently: the check is the standard. `{{session}}` is the node's mark for a value it hid: where the answer
   says `{{session}}` in place of the site's own value (a link, a name, a field), that value is missing.
2. finished: did the agent finish the task it was given? A page that asks for clicks or typing describes that attempt.
   A successful direct read of an allowed source can finish the task when the tool results show the evidence there.
   Where clicks or typing were necessary to get the evidence, require an effective action and a read of its result.
   A click that changed nothing supplies no evidence.

Reply with exactly one JSON object in a ```json code block and nothing after it:
```json
{{"meets_check": true, "finished": true, "why": "one sentence naming what in the answer meets or misses the check"}}
```
