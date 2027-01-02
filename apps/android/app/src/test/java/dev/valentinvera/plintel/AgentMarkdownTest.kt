package dev.valentinvera.plintel

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import dev.valentinvera.plintel.ui.conversation.MarkdownBlock
import dev.valentinvera.plintel.ui.conversation.inlineMarkdown
import dev.valentinvera.plintel.ui.conversation.markdownBlocks
import org.junit.Assert.assertEquals
import org.junit.Test

class AgentMarkdownTest {
  @Test
  fun codeFencesPreserveIndentationAndAllowUnfinishedStreams() {
    val source = "Start\n```kt\n  val x = 1"
    val blocks = listOf(MarkdownBlock("Start", false), MarkdownBlock("  val x = 1", true))
    assertEquals(blocks, markdownBlocks(source))
    assertEquals(blocks + MarkdownBlock("Done", false), markdownBlocks("$source\n```\nDone"))
  }

  @Test
  fun inlineStylesLeaveUnpairedMarkersAndCodeContentAlone() {
    val result = inlineMarkdown("**Ready** `**plain**` **unfinished", Color.Gray)
    assertEquals("Ready **plain** **unfinished", result.text)
    assertEquals(FontWeight.Bold, result.spanStyles[0].item.fontWeight)
    assertEquals(FontFamily.Monospace, result.spanStyles[1].item.fontFamily)
  }
}
