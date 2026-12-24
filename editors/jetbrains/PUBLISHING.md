# Publishing the JetBrains plugin

The release workflow (`.github/workflows/release.yml`, job `editors`) builds the ZIP from a tag and
attaches it to the GitHub release with its line in `SHA256SUMS`. It does not publish it: the
Marketplace is a separate step, by hand, for the owner of the plugin.

## Before

- CI is green: the `jetbrains` jobs run the tests in the oldest and in the newest supported IDE and
  the Plugin Verifier against both.
- The release is a final one. Each upload needs a new version, and the plugin of `2.0.0-beta.1` is
  `2.0.0` already. The ZIP of a beta stays on its GitHub release, and testers install the file
  (Settings | Plugins | Install Plugin from Disk).
- `version` in `build.gradle.kts` equals the core version of `Cargo.toml` (`2.0.0` for
  `2.0.0-beta.1`); `distribution/package.sh` refuses anything else.

## Supported IDEs

`sinceBuild` is `243` (2024.3) and there is no upper limit. `oldestIde`, `newestIde` and
`newestIdeBuild` in `build.gradle.kts` are the versions that are tested. When a new IDE comes out,
raise the newest two together and run `./gradlew testNewestIde verifyPlugin`.

## Build and check it by hand

JDK 21 runs the build. The first run downloads the IDEs, several GB.

```bash
cd editors/jetbrains
./gradlew buildPlugin        # build/distributions/veld-jetbrains-2.0.0.zip
./gradlew test               # in IntelliJ IDEA 2024.3
./gradlew testNewestIde      # in IntelliJ IDEA 2026.1; -PnewestIdePath=DIR uses an installed one
./gradlew verifyPlugin
```

Set `VELD_BIN` to a built `veld`, or the tests that start it are skipped. The ZIP must not contain
`kotlin-stdlib`: the IDE has its own (`distribution/tests/editor-plugins.test.sh` checks this).

## Publish

Upload the ZIP of the GitHub release at <https://plugins.jetbrains.com/plugin/add> (the first time)
or on the page of the plugin, after comparing it with `SHA256SUMS`. JetBrains reviews an upload
before it is listed.

The build has no signing key and no publishing token, and needs none for a manual upload.
