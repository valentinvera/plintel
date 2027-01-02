# Plintel — entry point for agents

Commands run from the root.

## Agent rules

Do not initialize Git, add, commit, push, or create or change remotes without explicit authorization. Do not invent test results or GPUI APIs.

## Closed stack and code structure

- One monorepo: a Cargo workspace with `apps/desktop`, `apps/host`, `crates/core`, `crates/ui`, `crates/agents`, `crates/acp`, `crates/client`, and `crates/mobile`. **No Turborepo, pnpm, or npm as package managers.** Do not add lockfiles from other package managers.
- Rust **1.101.0**, 2024 edition; `gpui-kit = "=1.1.0"`, snapshot aligned by Kit. No Zed git GPUI and no mixing snapshots.
- `apps/desktop` (`plintel-app`): desktop startup, main window, and all GPUI views; the binary remains `plintel`.
- `apps/android` is the Kotlin/Compose client. Run `just android-core` after UniFFI changes. Keep generated bindings and native libraries out of version control.
- `apps/host` (`plintel-host`) runs the headless HTTP and WebSocket daemon and handles pairing and status. Only `apps/host` is authorized to use Tokio. Use the current-thread runtime.
- `crates/core` (`plintel-core`) shares recent projects, agent launch configuration, and the wire protocol. Keep it independent of GPUI, Tokio, and Axum.
- `crates/ui` (`plintel-ui`): the design system. shadcn/ui **Nova** style with the exact shadcn neutral tokens, the Geist font, and thin Plintel-API components that delegate to the four UI libraries. All GPUI code sits behind the `desktop` feature. Application code imports UI only from `plintel_ui`.
- `crates/agents` (`plintel-agents`): headless agent detection only. No GPUI; blocking calls run off the GPUI main thread.
- `crates/acp` (`plintel-acp`): headless ACP client over stdio; no GPUI; runs on its own thread.
- `crates/client` (`plintel-client`): headless host protocol client, no GPUI, no Tokio, blocking I/O on a caller-owned thread.
- `crates/mobile` (`plintel-mobile`): UniFFI core for Android. Rust owns host requests, streaming, reconnect, replay and transcript reduction. Call blocking methods off the UI thread. Android owns credential storage.
- Never block the GPUI main thread. Do not simulate connections.
- Downloads via public GitHub Releases, with no releases created. Windows 11 25H2+, Ubuntu 24.04+/Fedora 44+, x86_64; runtime support still to be verified. Windows signing later. No product license: all rights reserved.

### Commands from root

```sh
bun install --frozen-lockfile
just check          # fmt-check + headless Rust/Clippy + JS/JSON lint
just check-desktop  # separate: depends on native libraries
just test           # Rust tests: headless + plintel-ui desktop tests
just android-core   # build plintel-mobile and generate Kotlin bindings (x86_64 by default)
just android-debug  # build the core, test, lint and assemble the debug APK
just fmt-check
just lint
```

### UI libraries, vendor, and licenses

- Four component libraries are mandatory and must share the single `gpui` 0.3.0 that gpui-kit brings: `gpui-kit` (Longbridge, `=1.1.0`), `ruxtui` (`=0.4.1`), `gpuicn` (`=0.18.3`), and `ely-gpui-component` (git, pinned rev, allowed in `deny.toml`). Do not add other UI frameworks or a second `gpui`; before bumping any of them, verify all four still resolve to one `gpui`.
- Before porting a component from another library, check whether one of the four already has it.
- Vendored code (copied from a library and modified) lives in `crates/ui/src/components/vendor/<library>/`. Keep the upstream license header and a "Modified for Plintel" note listing the changes; update that note whenever the file changes.
- Keep upstream license files in `crates/ui/licenses/<library>/` (MIT: copyright and license; Apache-2.0: also `NOTICE` and the change notes). Fonts live in `assets/fonts/` with `OFL.txt`. Releases must ship a third-party licenses file or screen.

## Code Standards

Rust uses rustfmt and Clippy (see [Rust](#rust)).

### Quick reference

- **Format code**: `just fmt` (rustfmt + Ultracite)
- **Check for issues**: `just fmt-check` and `just lint` (both also run in `just check`)

### Formatting rules

- 2-space indentation everywhere, Rust included ([.editorconfig](.editorconfig), [rustfmt.toml](rustfmt.toml)).
- Rust keeps its semicolons.

### Core principles

Write code that is **accessible, performant, type-safe, and maintainable**. Focus on clarity and explicit intent over brevity.

#### Code organization

- Keep functions focused and under reasonable cognitive complexity limits
- Extract complex conditions into well-named boolean variables
- Use early returns to reduce nesting
- Prefer simple conditionals over nested ternary operators
- Group related code together and separate concerns

### Rust

- Format with rustfmt (2-space indent via `rustfmt.toml`); `just fmt-check` runs `cargo fmt --all -- --check`.
- Clippy must pass with `-D warnings` (`just lint`, part of `just check`). Workspace lints forbid `unsafe_code` and deny `dbg_macro`; do not silence lints with `allow` without a stated reason.
- Only `crates/mobile` sets `unsafe_code = "allow"` for UniFFI proc-macro scaffolding. No hand-written `unsafe` is permitted. Keep `dbg_macro` denied.
- Use `--locked` for cargo commands and keep the exact `=x.y.z` pins in `Cargo.toml`.
- Propagate errors with `?`; avoid `unwrap()`/`expect()` outside tests. Add an error crate such as `anyhow` only when code needs it.
- Logging with `tracing`, redacted: never prompts or keys. Never block on network or SQLite inside GPUI render.
- `just check` is headless; run `just check-desktop` when touching `apps/desktop` or `crates/ui`.

## Git Workflow

### Branches

- Every task gets its own branch, and each branch holds exactly one task. Never commit or push directly to `main`.
- Start from an up-to-date `main`:

  ```sh
  git switch main
  git pull --ff-only
  git switch -c <type>/<scope>-<summary>
  ```

- Name branches with a Conventional Commit type plus a short, kebab-case summary:
  - `<type>/<scope>-<summary>` when the scope adds clarity: `feat/app-main-window`, `fix/app-startup`.
  - `<type>/<summary>` for cross-cutting work: `chore/deps-bump`, `docs/readme-setup`.
- Allowed types: `build`, `chore`, `ci`, `docs`, `feat`, `fix`, `perf`, `refactor`, `revert`, `style`, `test`. Lowercase only, no spaces.

### Commits

- Commit atomically: **one logical change per commit**. Split by concern:
  - dependency update + lockfile
  - refactor with no behavior change
  - feature/fix behavior
  - tests
  - docs
- Stage selectively (`git add -p` or explicit files) so unrelated changes never end up in the same commit.
- Never mix formatting-only changes with behavior changes. Run `bunx ultracite fix` first and commit formatting separately when needed.
- Each commit must be self-contained and must not intentionally leave the tree broken.
- Use Conventional Commits: `<type>(<scope>): <subject>`.
  - Imperative mood, lowercase subject, no trailing period.
  - The header (first line) must be **at most 100 characters** - hard limit.
  - Keep body and footer lines at 100 characters or less.
  - The subject explains **what**; the body explains **why**.
  - Mark breaking changes with `!` and a `BREAKING CHANGE:` footer.
- Scopes: use the package/app name (`acp`, `agents`, `app`, `ci`, `client`, `core`, `deps`, `docs`, `host`, `mobile`, `repo`, `tools`, `ui`). Omit the scope for cross-cutting changes.
- Examples:

  ```text
  feat(app): add main window layout
  fix(app): handle window creation errors
  refactor(app): split startup into its own module
  chore(deps): bump gpui-kit
  ```

### Pre-push gates

Both Lefthook jobs must pass; never bypass them with `--no-verify`:

- `pre-commit` -> `bunx ultracite fix {staged_files}` for JS/TS/Astro/JSON/CSS and `rustfmt --edition 2024 {staged_files}` for `.rs` files (both with `stage_fixed: true`). Review any rewritten files and re-stage if necessary.
- `commit-msg` -> `bunx commitlint --edit {1}` (Conventional Commits via `@commitlint/config-conventional`).

Hooks install with `bun install` once the folder is a Git repository (after `git init`), or with `just hooks`.

If a hook fails, fix the cause and commit again. Do not push a branch whose hooks failed.

Before pushing, also run the full checks from the root:

```sh
just check
just test
just check-desktop  # only when touching apps/desktop or crates/ui
```

Add targeted tests when the change affects behavior. Rebase the branch on the latest `main` and keep the history linear and free of WIP or merge commits. Only force-push your own unmerged branch, never a shared branch.

### Pull requests

**Never open a pull request unless the developer explicitly asks for it.** Without that request, stop at the pushed branch and report what is ready.

- Target `main`. Push the branch first, then open the PR.
- Title: Conventional Commits, `<type>(<scope>): <summary>`, at most 100 characters.
- Write the body in English. The sections depend on the PR type:
  - **Feature, refactor, chore, docs, deps, and every other non-fix PR:** `Summary`, `Changes`, `Verification`, plus `Visuals` when UI/UX changed.
  - **Fix PR:** `Problem` (replaces `Summary`), `Solution`, `Changes`, `Verification`, plus `Visuals` when it fixes UI/UX.
  - Every PR ends with the `Agent` section.

  Non-fix PR:

  ```md
  ## Summary

  <1-3 sentences: what was done and why.>

  ## Changes

  - **Added:** ...
  - **Changed:** ...
  - **Removed:** ...

  ## Verification

  - [ ] `just check`
  - [ ] `just test`
  - [ ] `just check-desktop` (only when touching apps/desktop or crates/ui)
  - [ ] <targeted test or manual verification>

  ## Visuals

  <UI/UX changes: before/after screenshots. Motion/timing changes: a short video. Otherwise delete this section.>

  | Before         | After         |
  | -------------- | ------------- |
  | <before image> | <after image> |

  ## Agent

  <Model> via <Harness>
  ```

  Fix PR:

  ```md
  ## Problem

  <Observed vs. expected behavior, impact, and steps to reproduce.>

  ## Solution

  <Root cause and how this PR fixes it, with trade-offs if any.>

  ## Changes

  - **Added:** ...
  - **Changed:** ...
  - **Removed:** ...

  ## Verification

  - [ ] `just check`
  - [ ] `just test`
  - [ ] `just check-desktop` (only when touching apps/desktop or crates/ui)
  - [ ] <regression test or manual check proving the bug no longer happens>

  ## Visuals

  <UI/UX fixes: before/after screenshots. Motion/timing fixes: a short video. Otherwise delete this section.>

  | Before         | After         |
  | -------------- | ------------- |
  | <before image> | <after image> |

  ## Agent

  <Model> via <Harness>
  ```

- `Problem` and `Solution` appear only in fix PRs; never add them to non-fix PRs.
- `Changes` must explicitly list additions, modifications, and removals.
- `Verification` must reflect the checks actually run, with commands and results.
- Visuals:
  - UI changes: **before and after** images.
  - Motion/timing changes: a **short video** (15 seconds or less).
  - Upload media with **GitHub user attachments** (drag-and-drop or paste into the PR editor) and use the generated `https://github.com/user-attachments/assets/...` URL. Do not commit media to the repo, use third-party hosts, or embed base64.
  - If the harness cannot upload, leave placeholders in the PR body and hand the files to the developer with exact placement instructions.
- End the body with the model and harness that performed the task, in the `## Agent` section, for example:

  ```text
  Grok 4.7 via Grok Build | GPT 6.1 Sol via Codex
  ```

  List every model/harness that contributed, separated by `|`.

- Link related issues (`Closes #123`) when applicable. Never include secrets, tokens, or private environment values in the PR.

### Merging

- **Never delete the branch after a PR is merged**, neither the remote branch nor the local one. Keep both for reference and recovery.
- **Always merge with squash.** Do **not** pass `--subject`. Let GitHub generate the default commit title (`<PR title> (#<number>)`) so the PR stays linked and its number is shown in the commit list.

### PR checklist

- [ ] Branch uses a Conventional Commit type
- [ ] Commits are atomic and split by concern
- [ ] Every commit header is at most 100 characters
- [ ] Both Lefthook jobs passed without `--no-verify`
- [ ] `just check` and `just test` passed (plus `just check-desktop` for apps/desktop or crates/ui changes)
- [ ] Title follows Conventional Commits
- [ ] Body matches the PR type: non-fix has Summary, Changes, Verification; fix has Problem, Solution, Changes, Verification
- [ ] UI: before/after images; motion: short video, attached via GitHub user attachments
- [ ] Agent section names the model and harness
- [ ] The developer explicitly requested the PR
- [ ] Branch kept after merge (local and remote)
- [ ] Merged with squash, using GitHub's default title (no `--subject`)

## When the linters can't help

Biome, rustfmt, and Clippy catch most mechanical issues automatically. Focus your attention on:

1. **Business logic correctness** - linters can't validate your algorithms
2. **Meaningful naming** - Use descriptive names for functions, variables, and types
3. **Architecture decisions** - Crate boundaries, data flow, and API design
4. **Edge cases** - Handle boundary conditions and error states
5. **User experience** - Accessibility, performance, and usability considerations
6. **Documentation** - Add comments for complex logic, but prefer self-documenting code

---

Most formatting and common issues are fixed automatically by `just fmt` and the pre-commit hook. Run `just check` before pushing.
