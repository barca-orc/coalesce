# Tagged releases

Push a version tag to build release artifacts:

```bash
git tag v0.1.0
git push origin v0.1.0
```

The workflow below (copy to `.github/workflows/release.yml` on GitHub; requires token with **workflow** scope to push) builds `coalesce` for Linux, macOS (x64 + arm64), and Windows, and attaches `SHA256SUMS.txt` to the GitHub release.

```yaml
name: Release

on:
  push:
    tags:
      - "v*"

env:
  CARGO_TERM_COLOR: always

permissions:
  contents: write

jobs:
  build:
    name: ${{ matrix.target }}
    runs-on: ${{ matrix.os }}
    strategy:
      fail-fast: false
      matrix:
        include:
          - os: ubuntu-latest
            target: x86_64-unknown-linux-gnu
            archive: tar.gz
          - os: macos-latest
            target: x86_64-apple-darwin
            archive: tar.gz
          - os: macos-latest
            target: aarch64-apple-darwin
            archive: tar.gz
          - os: windows-latest
            target: x86_64-pc-windows-msvc
            archive: zip
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          targets: ${{ matrix.target }}
      - uses: Swatinem/rust-cache@v2
      - name: Build coalesce CLI
        run: cargo build --release -p coalesce-runner --target ${{ matrix.target }}
      - name: Package (Unix)
        if: matrix.archive == 'tar.gz'
        run: |
          VERSION="${GITHUB_REF_NAME#v}"
          STEM="coalesce-${VERSION}-${{ matrix.target }}"
          mkdir -p "dist/${STEM}"
          cp "target/${{ matrix.target }}/release/coalesce" "dist/${STEM}/"
          tar -czf "dist/${STEM}.tar.gz" -C dist "${STEM}"
      - name: Package (Windows)
        if: matrix.archive == 'zip'
        shell: bash
        run: |
          VERSION="${GITHUB_REF_NAME#v}"
          STEM="coalesce-${VERSION}-${{ matrix.target }}"
          mkdir -p "dist/${STEM}"
          cp "target/${{ matrix.target }}/release/coalesce.exe" "dist/${STEM}/"
          (cd dist && zip -r "${STEM}.zip" "${STEM}")
      - uses: actions/upload-artifact@v4
        with:
          name: coalesce-${{ matrix.target }}
          path: dist/*.*

  release:
    needs: build
    runs-on: ubuntu-latest
    steps:
      - uses: actions/download-artifact@v4
        with:
          path: artifacts
          pattern: coalesce-*
          merge-multiple: true
      - name: SHA256 checksums
        run: |
          cd artifacts
          shopt -s nullglob
          for f in *.{tar.gz,zip}; do
            sha256sum "$f" >> SHA256SUMS.txt
          done
          cat SHA256SUMS.txt
      - uses: softprops/action-gh-release@v2
        with:
          files: |
            artifacts/*
            artifacts/SHA256SUMS.txt
          generate_release_notes: true
```