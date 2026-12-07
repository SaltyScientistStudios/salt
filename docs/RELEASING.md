# Releasing salt

0. CI on pull requests and on main runs Linux and Windows only, since macOS runners cost ten
   times as much. Before tagging, run it by hand on main once, which adds the macOS job (tests
   and the C smoke test): `gh workflow run ci.yml --ref main`.
1. Set the new version in `Cargo.toml` and in both `version` fields of `server.json` (the MCP
   Registry lists the version `server.json` names). The npm package takes its version from the
   tag, so `bindings/web/package.json` can stay as it is. Commit, and push a tag such as `v1.0.4`.
2. The Release workflow (`.github/workflows/release.yml`) then:
   - builds the `salt-lang` program for macOS (Apple silicon and Intel), Linux and Windows;
   - builds `salt.wasm`, runs `examples/wasm_smoke.mjs` against it, and packs
     `salt-lang-<tag>-web.zip` (the wasm, `bindings/web`'s scripts and README, a `package.json`
     with the tag's version, and the licenses);
   - creates the GitHub release with all of these attached;
   - stages the web zip's folder on npm as `salt-lang`.
3. Approve the staged npm version (below).
4. Publish the crate with `cargo publish`, then run the MCP Registry workflow by hand:
   `gh workflow run mcp-registry.yml --ref v1.0.4` (the tag you pushed).

## npm

The `npm` job stages the version with npm's trusted publishing: npm checks the workflow's GitHub
OIDC token against the package's settings, so no npm token is stored in the repository. A staged
version is not public until a maintainer approves it, with 2FA: on npmjs.com (the package's
staged versions), or from a terminal with npm 11 or later (npm 10 has no `stage` command:
`npm install -g npm@11`):

```
npm stage list
npm stage approve <stage-id>
```

So a workflow on its own can never put a version live. The trusted publisher on npmjs.com
(organization `SaltyScientistStudios`, repository `salt`, workflow `release.yml`) allows only
`npm stage publish`; leave `npm publish` off.

npm expires a new trusted publisher configuration that hasn't completed a publish within two days
of being created. If the configuration shows as expired when you release, delete it on npmjs.com,
add it again with the same values, and tag the release the same day.

1.0.4 was published by hand, to create the package.
