const ERROR = 2
const WARNING = 1
const MAX_LINE_LENGTH = 100

export default {
  extends: ["@commitlint/config-conventional"],
  rules: {
    "body-max-line-length": [ERROR, "always", MAX_LINE_LENGTH],
    "footer-max-line-length": [ERROR, "always", MAX_LINE_LENGTH],
    "header-max-length": [ERROR, "always", MAX_LINE_LENGTH],
    "scope-enum": [
      WARNING,
      "always",
      [
        "acp",
        "agents",
        "app",
        "ci",
        "client",
        "core",
        "deps",
        "docs",
        "host",
        "mobile",
        "repo",
        "tools",
        "ui",
      ],
    ],
    "subject-case": [ERROR, "always", "lower-case"],
    "type-enum": [
      ERROR,
      "always",
      [
        "build",
        "chore",
        "ci",
        "docs",
        "feat",
        "fix",
        "perf",
        "refactor",
        "revert",
        "style",
        "test",
      ],
    ],
  },
}
