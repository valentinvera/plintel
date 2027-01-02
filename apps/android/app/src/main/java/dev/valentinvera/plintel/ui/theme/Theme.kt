package dev.valentinvera.plintel.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

private val LightColors = lightColorScheme(
    primary = ColorLightPrimary,
    onPrimary = ColorLightOnPrimary,
    secondary = ColorLightSurfaceVariant,
    onSecondary = ColorLightForeground,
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

private val DarkColors = darkColorScheme(
    primary = ColorDarkPrimary,
    onPrimary = ColorDarkOnPrimary,
    secondary = ColorDarkSurfaceVariant,
    onSecondary = ColorDarkForeground,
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
