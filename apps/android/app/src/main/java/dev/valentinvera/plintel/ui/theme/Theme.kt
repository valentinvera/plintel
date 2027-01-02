package dev.valentinvera.plintel.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

internal val LightColors = lightColorScheme(
  primary = ColorLightPrimary,
  onPrimary = ColorLightOnPrimary,
  secondary = ColorLightSurfaceVariant,
  onSecondary = ColorLightForeground,
  surfaceTint = Color.Transparent,
  scrim = Color.Black,
  primaryContainer = ColorLightSurfaceVariant,
  onPrimaryContainer = ColorLightForeground,
  secondaryContainer = ColorLightSurfaceVariant,
  onSecondaryContainer = ColorLightForeground,
  tertiary = ColorLightPrimary,
  onTertiary = ColorLightOnPrimary,
  tertiaryContainer = ColorLightSurfaceVariant,
  onTertiaryContainer = ColorLightForeground,
  surfaceBright = ColorLightSurface,
  surfaceDim = ColorLightBorder,
  surfaceContainerLowest = ColorLightSurface,
  surfaceContainerLow = ColorLightOnPrimary,
  surfaceContainer = ColorLightSurfaceVariant,
  surfaceContainerHigh = ColorLightOnPrimary,
  surfaceContainerHighest = ColorLightBorder,
  inverseSurface = ColorDarkSurface,
  inverseOnSurface = ColorDarkForeground,
  inversePrimary = ColorDarkPrimary,
  errorContainer = ColorLightErrorContainer,
  onErrorContainer = ColorLightOnErrorContainer,
  primaryFixed = ColorLightBorder,
  primaryFixedDim = ColorNeutral300,
  onPrimaryFixed = ColorLightForeground,
  onPrimaryFixedVariant = ColorNeutral700,
  secondaryFixed = ColorLightBorder,
  secondaryFixedDim = ColorNeutral300,
  onSecondaryFixed = ColorLightForeground,
  onSecondaryFixedVariant = ColorNeutral700,
  tertiaryFixed = ColorLightBorder,
  tertiaryFixedDim = ColorNeutral300,
  onTertiaryFixed = ColorLightForeground,
  onTertiaryFixedVariant = ColorNeutral700,
  background = ColorLightBackground,
  onBackground = ColorLightForeground,
  surface = ColorLightSurface,
  onSurface = ColorLightForeground,
  surfaceVariant = ColorLightSurfaceVariant,
  onSurfaceVariant = ColorLightMutedForeground,
  outline = ColorLightBorder,
  outlineVariant = ColorLightBorder,
  error = ColorDestructive,
  onError = Color(0xFFFFFFFF),
)

internal val DarkColors = darkColorScheme(
  primary = ColorDarkPrimary,
  onPrimary = ColorDarkOnPrimary,
  secondary = ColorDarkSurfaceVariant,
  onSecondary = ColorDarkForeground,
  surfaceTint = Color.Transparent,
  scrim = Color.Black,
  primaryContainer = ColorDarkSurfaceVariant,
  onPrimaryContainer = ColorDarkForeground,
  secondaryContainer = ColorDarkSurfaceVariant,
  onSecondaryContainer = ColorDarkForeground,
  tertiary = ColorDarkPrimary,
  onTertiary = ColorDarkOnPrimary,
  tertiaryContainer = ColorDarkSurfaceVariant,
  onTertiaryContainer = ColorDarkForeground,
  surfaceBright = ColorNeutral700,
  surfaceDim = ColorDarkBackground,
  surfaceContainerLowest = ColorDarkBackground,
  surfaceContainerLow = ColorDarkSurface,
  surfaceContainer = ColorDarkSurfaceVariant,
  surfaceContainerHigh = ColorDarkSurfaceVariant,
  surfaceContainerHighest = ColorNeutral700,
  inverseSurface = ColorLightSurface,
  inverseOnSurface = ColorLightForeground,
  inversePrimary = ColorLightPrimary,
  errorContainer = ColorDarkErrorContainer,
  onErrorContainer = ColorDarkOnErrorContainer,
  primaryFixed = ColorLightBorder,
  primaryFixedDim = ColorNeutral300,
  onPrimaryFixed = ColorLightForeground,
  onPrimaryFixedVariant = ColorNeutral700,
  secondaryFixed = ColorLightBorder,
  secondaryFixedDim = ColorNeutral300,
  onSecondaryFixed = ColorLightForeground,
  onSecondaryFixedVariant = ColorNeutral700,
  tertiaryFixed = ColorLightBorder,
  tertiaryFixedDim = ColorNeutral300,
  onTertiaryFixed = ColorLightForeground,
  onTertiaryFixedVariant = ColorNeutral700,
  background = ColorDarkBackground,
  onBackground = ColorDarkForeground,
  surface = ColorDarkSurface,
  onSurface = ColorDarkForeground,
  surfaceVariant = ColorDarkSurfaceVariant,
  onSurfaceVariant = ColorDarkMutedForeground,
  outline = ColorDarkBorder,
  outlineVariant = ColorDarkBorder,
  error = ColorDestructive,
  onError = Color(0xFFFFFFFF),
)

/**
* The neutral shadcn theme. Material You dynamic color is deliberately disabled
* so the shadcn neutral palette is always used, matching the desktop app.
*/
@Composable
fun PlintelTheme(
  darkTheme: Boolean = isSystemInDarkTheme(),
  content: @Composable () -> Unit,
) {
  MaterialTheme(
    colorScheme = if (darkTheme) DarkColors else LightColors,
    content = content,
  )
}
