# Releasing salt

1. Set the new version in `Cargo.toml` (the npm package takes its version from the tag, so
   `bindings/web/package.json` can stay as it is), commit, and push a tag such as `v1.0.4`.
2. The Release workflow (`.github/workflows/release.yml`) then:
   - builds the `salt-lang` program for macOS (Apple silicon and Intel), Linux and Windows;
   - builds `salt.wasm`, runs `examples/wasm_smoke.mjs` against it, and packs
     `salt-lang-<tag>-web.zip` (the wasm, `bindings/web`'s scripts and README, a `package.json`
     with the tag's version, and the licenses);
   - creates the GitHub release with all of these attached;
   - publishes the web zip's folder to npm as `salt-lang`.
3. Publish the crate with `cargo publish`, then run the MCP Registry workflow by hand.

## npm

The npm job uses npm's trusted publishing: npm checks the workflow's GitHub OIDC token against
the package's settings, so no npm token is stored in the repository. npm can only trust a
workflow for a package that exists, so the first version is published by hand, once:

1. Let the first release with a web zip run. Its `npm` job fails, because npm doesn't trust the
   workflow yet; the GitHub release itself is complete.
2. Download that release's `salt-lang-<tag>-web.zip`, unzip it, and from inside its folder run
   `npm login` and `npm publish --access public`.
3. On npmjs.com, open the `salt-lang` package's settings, and under Trusted publishing add GitHub
   Actions with organization `SaltyScientistStudios`, repository `salt` and workflow
   `release.yml`.
4. Optionally, in the same settings, require two-factor authentication and disallow tokens, so
   only the workflow (and you, with 2FA) can publish.

From the next tag on, the Release workflow publishes to npm by itself.
