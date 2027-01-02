package dev.valentinvera.plintel

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.CompositionLocalProvider
import dev.valentinvera.plintel.ui.LocalAppContainer
import dev.valentinvera.plintel.ui.PlintelApp
import dev.valentinvera.plintel.ui.theme.PlintelTheme

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val container = (application as PlintelApplication).container
        setContent {
            PlintelTheme {
                CompositionLocalProvider(LocalAppContainer provides container) {
                    PlintelApp()
                }
            }
        }
    }
}
