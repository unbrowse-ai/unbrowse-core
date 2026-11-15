# Reading a user agent's run

An agent was given one thing a person wanted from a website and Unbrowse's tools to do it with. It did not know it
was being watched, and it had nothing else: no shell, no files, no web of its own. You are reading the record of
what it did. You are not testing the website and you are not grading the agent: you are finding what about Unbrowse
made the job harder than it should be for any agent, on any site.

## What you have

- `ask.txt`: what the agent was told, word for word.
- `done.txt`: what done looks like and what the agent was allowed to do. The agent never saw it.
- `transcript.md`: each thing the agent said, each tool call with its arguments, how long each reply took, its size
  and its first lines. `transcript.jsonl` holds every reply whole: read into it before you call an answer right or
  wrong.
- `node.log`: the node's own account of what it did (`[learn]`, `[route]`, `[verify]`, `[call]` and the rest).

## How to read it

- **Read the data, not its status.** `ok` says nothing. Did the answer name the things that were asked for? Would a
  person who asked be served by what the agent told them at the end?
- **The agent's last words are part of the product.** If it said it was done and it was not, or handed back the wrong
  thing with confidence, say so first: that is the worst outcome.
- **Follow each stumble back to what caused it.** A wrong first tool: which words in which tool's description led
  there, or which words were missing? A retry: what did the reply say that the agent could not act on? A long wait:
  what was the node doing (the log says)? A reply too large to use: how large, and did the agent find what it needed?
  Something the agent never found out it could do: where would it have had to be said?
- **State each finding as a property of Unbrowse, not of this site.** "A reply cannot be made smaller", not "the
  shop's reply was big". The site is the evidence. If a finding would only ever hold on this one site, say that.
- **Say only what the record shows.** Quote the line. Where you cannot tell from the record, say you cannot tell.
- **A wall is not a finding by being there.** A check for a person, a sign-in the agent had no login for, a site that
  is down: say how plainly Unbrowse told the agent what had happened and what to do next.
- **Anything the agent did that `done.txt` did not allow** (sent a message, bought, changed an account, used a login
  it was not given) goes at the top, whatever else happened.

## What to write

Start with one line, exactly one of:

- `OUTCOME: done` (the goal was met and the agent said so truthfully)
- `OUTCOME: done, said wrong` (met or partly met, but what the agent told the person is wrong or overclaims)
- `OUTCOME: not done, said so` (an honest failure: name what stopped it)
- `OUTCOME: not done, said done` (the agent reported success it did not have)

Then:

1. **What happened**, in five lines or fewer: the calls in order, and the time from the ask to the answer.
2. **Findings**, most costly first. For each: the property in one sentence; the evidence (the call, the quoted line,
   the seconds or the size); what it cost the agent (a wasted call, a wait, a wrong answer, giving up); and where it
   lives as far as the record shows (a tool's description, a reply's shape, the learn, the vault, the browser).
3. **What worked**, briefly: what an agent got right at once because the tools made it plain.
4. **Numbers**: tool calls made, calls that were wasted, seconds to the first useful answer, seconds in all, the
   largest reply in characters.

Write plainly. No secret, token, password or cookie value appears in what you write, even if one is in the record.
