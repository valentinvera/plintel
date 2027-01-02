@file:OptIn(ExperimentalMaterial3Api::class)

package dev.valentinvera.plintel.ui.hostdetail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.valentinvera.plintel.R
import dev.valentinvera.plintel.domain.ActiveSession
import dev.valentinvera.plintel.domain.Project
import dev.valentinvera.plintel.navigation.Screen
import dev.valentinvera.plintel.ui.NavigationCard
import dev.valentinvera.plintel.ui.agentLabel
import dev.valentinvera.plintel.ui.stateLabel

@Composable
fun HostDetailScreen(
    viewModel: HostDetailViewModel,
    onBack: () -> Unit,
    hostId: String,
    onOpenConversation: (Screen.Conversation) -> Unit,
    selectedProjectPath: String? = null,
    selectedHostSessionId: String? = null,
) {
    val uiState = viewModel.uiState.collectAsStateWithLifecycle().value
    val createProjectState by viewModel.createProjectState.collectAsStateWithLifecycle()
    val openPathState by viewModel.openPathState.collectAsStateWithLifecycle()

    var showCreateProject by remember { mutableStateOf(false) }
    var showOpenPath by remember { mutableStateOf(false) }

    // The retained detail model may predate a session started or stopped in chat.
    LaunchedEffect(viewModel) {
        if (!uiState.isLoading) viewModel.load()
    }
    LaunchedEffect(createProjectState.completed) {
        if (createProjectState.completed) {
            viewModel.resetCreateProject()
            showCreateProject = false
        }
    }
    LaunchedEffect(openPathState.completed) {
        if (openPathState.completed) {
            viewModel.resetOpenPath()
            showOpenPath = false
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(uiState.hostName) },
                navigationIcon = {
                    IconButton(
                        onClick = onBack,
                        modifier = Modifier.testTag("back"),
                    ) {
                        Icon(
                            Icons.AutoMirrored.Filled.ArrowBack,
                            contentDescription = stringResource(R.string.back),
                        )
                    }
                },
                actions = {
                    IconButton(
                        onClick = { viewModel.load() },
                        modifier = Modifier.testTag("refresh_host_detail"),
                    ) {
                        Icon(
                            Icons.Filled.Refresh,
                            contentDescription = stringResource(R.string.refresh),
                        )
                    }
                },
            )
        },
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding),
        ) {
            when {
                uiState.isLoading -> {
                    DetailLoadingState()
                }
                uiState.error != null -> {
                    DetailErrorState(message = uiState.error, onRetry = { viewModel.load() })
                }
                else -> {
                    DetailContent(
                        uiState = uiState,
                        selectedProjectPath = selectedProjectPath,
                        selectedHostSessionId = selectedHostSessionId,
                        onCreateProject = { showCreateProject = true },
                        onOpenPath = { showOpenPath = true },
                        onOpenProject = { project ->
                            onOpenConversation(Screen.Conversation(hostId, project.path, project.name))
                        },
                        onOpenSession = { session ->
                            onOpenConversation(
                                Screen.Conversation(
                                    hostId, session.project, projectNameFromPath(session.project),
                                    hostSessionId = session.hostSessionId,
                                    agent = session.agent,
                                ),
                            )
                        },
                    )
                }
            }
        }
    }

    if (showCreateProject) {
        CreateProjectDialog(
            state = createProjectState,
            onDismiss = {
                showCreateProject = false
                viewModel.resetCreateProject()
            },
            onSubmit = { name -> viewModel.createProject(name) },
        )
    }

    if (showOpenPath) {
        OpenPathDialog(
            state = openPathState,
            onDismiss = {
                showOpenPath = false
                viewModel.resetOpenPath()
            },
            onSubmit = { path -> viewModel.openPath(path) },
        )
    }
}

@Composable
private fun DetailLoadingState() {
    Column(
        modifier = Modifier.fillMaxSize(),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        CircularProgressIndicator()
        Spacer(Modifier.height(16.dp))
        Text(
            text = stringResource(R.string.loading),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun DetailErrorState(message: String, onRetry: () -> Unit) {
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Text(
            text = message,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Spacer(Modifier.height(16.dp))
        Button(onClick = onRetry, modifier = Modifier.testTag("retry_load")) {
            Text(stringResource(R.string.refresh))
        }
    }
}

@Composable
private fun DetailContent(
    uiState: HostDetailUiState,
    selectedProjectPath: String?,
    selectedHostSessionId: String?,
    onCreateProject: () -> Unit,
    onOpenPath: () -> Unit,
    onOpenProject: (Project) -> Unit,
    onOpenSession: (ActiveSession) -> Unit,
) {
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = androidx.compose.foundation.layout.PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        item {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(onClick = onCreateProject, modifier = Modifier.testTag("create_project")) {
                    Text(stringResource(R.string.create_project))
                }
                OutlinedButton(onClick = onOpenPath, modifier = Modifier.testTag("open_path")) {
                    Text(stringResource(R.string.open_path))
                }
            }
        }

        item {
            SectionHeader(stringResource(R.string.projects))
        }

        if (uiState.projects.isEmpty()) {
            item { EmptySectionText(stringResource(R.string.projects_empty)) }
        } else {
            items(uiState.projects, key = { it.path }) { project ->
                ProjectRow(
                    project = project,
                    isSelected = selectedHostSessionId == null && project.path == selectedProjectPath,
                    onClick = { onOpenProject(project) },
                )
            }
        }

        item {
            Spacer(Modifier.height(8.dp))
            HorizontalDivider(color = MaterialTheme.colorScheme.outline)
            Spacer(Modifier.height(8.dp))
            SectionHeader(stringResource(R.string.active_sessions))
        }

        if (uiState.sessions.isEmpty()) {
            item { EmptySectionText(stringResource(R.string.sessions_empty)) }
        } else {
            items(uiState.sessions, key = { it.hostSessionId }) { session ->
                SessionRow(
                    session = session,
                    isSelected = session.hostSessionId == selectedHostSessionId,
                    onClick = { onOpenSession(session) },
                )
            }
        }
    }
}

@Composable
private fun SectionHeader(title: String) {
    Text(
        text = title,
        style = MaterialTheme.typography.titleMedium,
        modifier = Modifier.padding(top = 8.dp),
    )
}

@Composable
private fun EmptySectionText(message: String) {
    Text(
        text = message,
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(vertical = 8.dp),
    )
}

@Composable
private fun ProjectRow(project: Project, isSelected: Boolean, onClick: () -> Unit) {
    NavigationCard(
        isSelected = isSelected,
        onClick = onClick,
        modifier = Modifier
            .fillMaxWidth()
            .testTag("project_${project.path}"),
    ) {
        Column(modifier = Modifier.padding(16.dp)) {
            Text(text = project.name, style = MaterialTheme.typography.titleSmall)
            Spacer(Modifier.height(2.dp))
            Text(
                text = project.path,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun SessionRow(session: ActiveSession, isSelected: Boolean, onClick: () -> Unit) {
    NavigationCard(
        isSelected = isSelected,
        onClick = onClick,
        modifier = Modifier
            .fillMaxWidth()
            .testTag("session_${session.hostSessionId}"),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(text = session.project, style = MaterialTheme.typography.titleSmall)
                Spacer(Modifier.height(2.dp))
                Text(
                    text = sessionSubtitle(session),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (session.pendingPermissions > 0uL) {
                val count = session.pendingPermissions.toInt()
                Text(
                    text = if (count == 1) {
                        stringResource(R.string.pending_permission)
                    } else {
                        stringResource(R.string.pending_permissions, count)
                    },
                    style = MaterialTheme.typography.labelMedium,
                    color = dev.valentinvera.plintel.ui.theme.ColorWarning,
                )
            }
        }
    }
}

private fun sessionSubtitle(session: ActiveSession): String =
    "${agentLabel(session.agent)} · ${stateLabel(session.status)}"

internal fun projectNameFromPath(path: String): String =
    path.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\').ifBlank { path }

@Composable
private fun CreateProjectDialog(
    state: ActionUiState,
    onDismiss: () -> Unit,
    onSubmit: (String) -> Unit,
) {
    var name by remember { mutableStateOf("") }

    AlertDialog(
        onDismissRequest = { if (!state.isSubmitting) onDismiss() },
        title = { Text(stringResource(R.string.create_project_title)) },
        text = {
            Column {
                OutlinedTextField(
                    value = name,
                    onValueChange = { name = it },
                    modifier = Modifier.fillMaxWidth(),
                    label = { Text(stringResource(R.string.project_name_label)) },
                    singleLine = true,
                    enabled = !state.isSubmitting,
                )
                if (!state.error.isNullOrBlank()) {
                    Spacer(Modifier.height(8.dp))
                    Text(
                        text = state.error,
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
            }
        },
        confirmButton = {
            TextButton(
                onClick = { onSubmit(name) },
                enabled = !state.isSubmitting && name.isNotBlank(),
            ) {
                if (state.isSubmitting) {
                    CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                } else {
                    Text(stringResource(R.string.create))
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !state.isSubmitting) {
                Text(stringResource(R.string.cancel))
            }
        },
    )
}

@Composable
private fun OpenPathDialog(
    state: ActionUiState,
    onDismiss: () -> Unit,
    onSubmit: (String) -> Unit,
) {
    var path by remember { mutableStateOf("") }

    AlertDialog(
        onDismissRequest = { if (!state.isSubmitting) onDismiss() },
        title = { Text(stringResource(R.string.open_path_title)) },
        text = {
            Column {
                OutlinedTextField(
                    value = path,
                    onValueChange = { path = it },
                    modifier = Modifier.fillMaxWidth(),
                    label = { Text(stringResource(R.string.project_path_label)) },
                    singleLine = true,
                    enabled = !state.isSubmitting,
                )
                if (!state.error.isNullOrBlank()) {
                    Spacer(Modifier.height(8.dp))
                    Text(
                        text = state.error,
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
            }
        },
        confirmButton = {
            TextButton(
                onClick = { onSubmit(path) },
                enabled = !state.isSubmitting && path.isNotBlank(),
            ) {
                if (state.isSubmitting) {
                    CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                } else {
                    Text(stringResource(R.string.open))
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !state.isSubmitting) {
                Text(stringResource(R.string.cancel))
            }
        },
    )
}
