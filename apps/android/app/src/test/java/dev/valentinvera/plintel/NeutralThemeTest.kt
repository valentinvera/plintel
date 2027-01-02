package dev.valentinvera.plintel

import androidx.compose.ui.graphics.Color
import dev.valentinvera.plintel.ui.theme.DarkColors
import dev.valentinvera.plintel.ui.theme.LightColors
import org.junit.Assert.assertEquals
import org.junit.Test

class NeutralThemeTest {
  @Test
  fun dialogAndContainerColorsStayNeutralInBothModes() {
    for (colors in listOf(LightColors, DarkColors)) {
      with(colors) {
        assertEquals(Color.Transparent, surfaceTint)
        val roles = listOf(
          surface, onSurface, surfaceVariant, onSurfaceVariant, surfaceBright, surfaceDim,
          surfaceContainerLowest, surfaceContainerLow, surfaceContainer, surfaceContainerHigh,
          surfaceContainerHighest, primaryContainer, onPrimaryContainer, secondary, onSecondary,
          secondaryContainer, onSecondaryContainer, tertiary, onTertiary, tertiaryContainer,
          onTertiaryContainer, inverseSurface, inverseOnSurface, inversePrimary,
        )
        roles.forEach {
          assertEquals(it.red, it.green, 0f)
          assertEquals(it.green, it.blue, 0f)
        }
      }
    }
  }
}
