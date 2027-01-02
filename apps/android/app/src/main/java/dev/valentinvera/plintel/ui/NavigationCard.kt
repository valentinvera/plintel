package dev.valentinvera.plintel.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.interaction.InteractionSource
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.interaction.collectIsHoveredAsState
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

@Composable
internal fun InteractionSource.isHoveredOrFocused(): Boolean {
  val hovered by collectIsHoveredAsState()
  val focused by collectIsFocusedAsState()
  return hovered || focused
}

@Composable
internal fun NavigationCard(
  onClick: () -> Unit,
  modifier: Modifier = Modifier,
  isSelected: Boolean? = null,
  content: @Composable ColumnScope.() -> Unit,
) {
  val interactions = remember { MutableInteractionSource() }
  val highlighted = interactions.isHoveredOrFocused()
  val colors = MaterialTheme.colorScheme
  Card(
    onClick = onClick,
    modifier = modifier.semantics { if (isSelected != null) selected = isSelected },
    interactionSource = interactions,
    colors = CardDefaults.cardColors(
      containerColor = if (isSelected == true) colors.surfaceContainerHigh else colors.surface,
      contentColor = colors.onSurface,
    ),
    border = when {
      isSelected == true -> BorderStroke(1.5.dp, colors.primary)
      highlighted -> BorderStroke(1.dp, colors.onSurfaceVariant.copy(alpha = 0.55f))
      else -> null
    },
    content = content,
  )
}
