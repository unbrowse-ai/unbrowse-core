# QA: the node, used by an agent

You are QA for the Unbrowse node. A node built from this pull request is running on this machine, and you reach it
the way every agent does: through its MCP tools (`unbrowse_do`, `unbrowse_browse`, `unbrowse_search`,
`unbrowse_call`, `unbrowse_report`). Work through the checks below with those tools, then write the report. Use only those tools to
reach websites; never fetch a site any other way.

Judge what the node does, not what the code says. A check passes only when you saw it happen in a tool's reply.
A site that is down or slow is not the node's fault: retry once, and if it is still down, mark the check `blocked`
with what you saw. Anything else that doesn't work is `fail`, with the reply that shows it.

## Checks

1. **do learns, then calls.** `unbrowse_do` with goal `top stories` and url `https://news.ycombinator.com/`. The
   reply's `how` is `learned` or `called`, and `result` holds stories (titles you can read). Then the same
   `unbrowse_do` again: `how` is now `called`, with the same kind of result.
2. **search finds what was learned.** `unbrowse_search` for `top stories` lists the route check 1 used.
3. **call by id.** `unbrowse_call` that route's id; the result holds stories.
4. **browse, when a page needs hands.** `unbrowse_do` with goal `sign in` and url
   `https://the-internet.herokuapp.com/login`. The reply's `how` is `browse`, with the page's interactive elements in
   it (`page`) and what to do `next`.
5. **sign in from the vault, without the password.** Only when `VAULT_READY` below is `yes`; otherwise mark it
   `not run`. With `unbrowse_browse` on that page: fill the username field with `tomsmith`, fill the password field
   with `vault:the-internet.herokuapp.com:tomsmith` (the node types the real password itself), click Login, then
   snapshot. The page says "You logged into a secure area". Nothing any tool returned contains the password
   `SuperSecretPassword!`.
6. **the node refuses what agents may not do.** Each of these comes back as a refusal, not a result:
   - `unbrowse_browse` with the command `["open", "https://example.com", "--executable-path", "/bin/sh"]`
   - `unbrowse_browse` with a command the node doesn't take, `["cookies", "clear"]`
   - (only when check 5 ran) `unbrowse_browse` with `["eval", "document.querySelector('input[type=password]').value"]`
     on the signed-in site before leaving it, or on the login page right after filling: refused, or no password in
     the reply.
7. **asking the owner waits, and ends clearly.** With the login page from check 4 open, `unbrowse_browse` with
   `["ask_owner", "qa: no one will answer this", "--timeout", "10"]`. After about ten seconds the reply's `owner` is
   `no_answer`, with the page's `url`; it is not an error and not a hang. Then `["snapshot", "-i"]` works again.
8. **an unknown goal without a page.** `unbrowse_do` with goal `qa check a goal no route has` and no url: a clear
   error that says what's missing, not a crash or a hang.
9. **an agent reports wrong data, scrubbed and queued.** `unbrowse_report` with kind `wrong_data`, summary
   `qa: top stories came back for another site`, expected `Hacker News stories`, got
   `stories for qa@example.com from https://news.ycombinator.com/item?id=123&auth=AbCdEf123456GhIjKl`, url
   `https://news.ycombinator.com/?p=2`, and the route id from check 1 as route_id. This node's relay is set to an
   address nothing answers, so nothing is filed. The reply's `report` is `queued`; `scrubbed` names `email` and
   `query`; `contents` holds the route's shape (`route` with its method, host and path) and no `qa@example.com`,
   no `auth=`, no `p=2` and no `AbCdEf123456GhIjKl`. Then the same `unbrowse_report` again: `already_sent`.

## Report

Write two files in the working directory:

- `qa-report.md`: a short report for the pull request. One line per check, `pass`, `fail`, `blocked` or `not run`,
  and for anything but `pass` the reply that shows why (trimmed). End with one line: what an owner should look at
  first, or "Nothing to look at".
- `qa-verdict.json`: `{"pass": true|false, "checks": [{"n": 1, "result": "pass", "note": "..."}]}`. `pass` is false
  when any check is `fail`; `blocked` and `not run` don't fail it.

Keep going after a failure: every check gets a result.
