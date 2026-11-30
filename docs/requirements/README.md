# Per-PR Requirements Entries

To avoid merge conflicts at the tail of `docs/REQUIREMENTS.md` when multiple PRs land on `staging` concurrently, new PRs may add one standalone markdown file here:

`docs/requirements/<YYYY-MM-DD>-<short-slug>.md`

Include the same fields as a `docs/REQUIREMENTS.md` row:
- **Date**
- **Lewis's words / Source**
- **Behaviour**
- **Test / Contract that holds it**

This directory is listed in `.github/public-tree-exclude` and is never copied to the public mirror.
