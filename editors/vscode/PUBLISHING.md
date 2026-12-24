# Publishing the VS Code extension

The release workflow (`.github/workflows/release.yml`, job `editors`) builds the package from a tag
and attaches it to the GitHub release with its line in `SHA256SUMS`. It does not publish it:
the Marketplace is a separate step, by hand, for the owner of the publisher `adhamzineldin`.

## Before

- CI is green: the `vscode` job installs the package in VS Code 1.85.0 and in the current version,
  on Linux, macOS and Windows.
- The release is a final one. The Marketplace takes three numbers and each version once, so
  `2.0.0-beta.1` would use up `2.0.0`. The package of a beta stays on its GitHub release, and
  testers install the file (**Extensions: Install from VSIX...**).
- `version` in `package.json` equals the core version of `Cargo.toml` (`2.0.0` for `2.0.0-beta.1`);
  `distribution/package.sh` refuses anything else.

## Build and check it by hand

```bash
cd editors/vscode
npm ci                                     # exactly the versions of package-lock.json
npm test                                   # compile and unit tests
npm run package -- --out veld-vscode.vsix
VELD_VSIX=veld-vscode.vsix npm run test:host   # needs `cargo build -p veld` first
code --install-extension veld-vscode.vsix  # to try it
```

`bash distribution/package.sh editors <version> dist` builds this package and the JetBrains one the
way the release does, and `distribution/tests/editor-plugins.test.sh dist` checks both.

## Publish

Publish the file of the GitHub release, so that what users get is what was tested. Compare it with
`SHA256SUMS`, then:

```bash
npx vsce login adhamzineldin               # asks for a token with the scope Marketplace (Manage)
npx vsce publish --packagePath veld-vscode-2.0.0.vsix
```

A token never goes into a file of the repository or on a command line. VS Code forks such as
VSCodium read [Open VSX](https://open-vsx.org), which has its own account and its own `ovsx publish`.

## When something is wrong

A published version cannot be replaced, only followed by a higher one. `vsce unpublish` removes the
whole extension for everybody: publish a fix instead.
