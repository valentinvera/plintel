package dev.valentinvera.plintel.ui

import dev.valentinvera.plintel.domain.AgentKind
import dev.valentinvera.plintel.domain.SessionState

internal fun agentLabel(agent: AgentKind): String = when (agent) {
  AgentKind.CODEX -> "Codex"
  AgentKind.OPEN_CODE -> "OpenCode"
  AgentKind.CLAUDE_CODE -> "Claude Code"
}

internal fun stateLabel(state: SessionState): String = when (state) {
  SessionState.STARTING -> "Starting"
  SessionState.LOADING -> "Loading"
  SessionState.READY -> "Ready"
  SessionState.RUNNING -> "Running"
  SessionState.EXITED -> "Exited"
}
