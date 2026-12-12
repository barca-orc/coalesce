# Tagged releases

Push a version tag to build release artifacts:

```bash
git tag v0.0.1
git push origin v0.0.1
```

Workflow: [`.github/workflows/release.yml`](../.github/workflows/release.yml). Push a `v*` tag; artifacts land on the GitHub release with `SHA256SUMS.txt`.

Verify a download:

```bash
sha256sum -c SHA256SUMS.txt
./coalesce --version
```