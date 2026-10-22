# CLAUDE.md

AGENTS.md holds the strategy and the pattern. One rule on top of it:

## Fixes are general, never hard-coded

A site that breaks is a case of a class. Fix the class.

- **No site, vendor or host names in the engine, the learner or the transport.**
  No `if host == "sistic.com.sg"`, no list of ad or analytics hosts to skip,
  no path that only one site uses.
- **State the rule as a property of the walk.** Say what the call does, read
  from its own traffic: "a call that sends the walked page's own address is
  reporting the page, not answering it". Not "googleadservices is noise".
- **Site names belong in tests, as fixtures.** A regression test may be built
  from the walk that exposed the bug, named for the property it checks
  (`a_call_reporting_the_page_never_wins`), not for the site.
- **No lists of names to grow.** The old `NOISE` and `GATEKEEPER_HOSTS` lists
  were replaced by properties of the walk (`Trace::door`, a call reporting the
  page, a cookie only a browser can earn). When something new slips through,
  find the property it stands for and test that, never add its name.
- **Before finishing, check the fix against a site that isn't the one in
  front of you.** If it only works because of that site's names, it isn't the
  fix yet.
