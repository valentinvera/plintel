// Installs the Lefthook Git hooks. Skips quietly in CI and before `git init`,
// so `bun install` keeps working in a folder without `.git`.
import { spawnSync } from "node:child_process"
import { existsSync } from "node:fs"
import { dirname, join, resolve } from "node:path"
import { fileURLToPath } from "node:url"

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..")

if (process.env.CI) {
  console.info("hooks: skipped in CI")
} else if (existsSync(join(root, ".git"))) {
  const result = spawnSync("lefthook", ["install"], {
    cwd: root,
    stdio: "inherit",
  })
  if (result.error) {
    throw result.error
  }
  process.exitCode = result.status ?? 1
} else {
  console.info("hooks: no .git yet; run `just hooks` after `git init`")
}
