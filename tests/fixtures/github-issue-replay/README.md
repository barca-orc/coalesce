# GitHub issue replay corpus (#1–#9, #10 tracking)

Cases extracted from [barca-orc/coalesce issues #1–#9](https://github.com/barca-orc/coalesce/issues). Rebuild git fixtures for 09–11:

```sh
sh build-git-repos.sh
```

Refresh file trees from issues:

```sh
uv run python scripts/extract_github_issue_corpus.py
```