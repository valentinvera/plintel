package dev.valentinvera.plintel.ui

const val EXPANDED_MIN_WIDTH_DP = 840

enum class LayoutMode { COMPACT, EXPANDED }

fun selectLayoutMode(widthDp: Int): LayoutMode =
  if (widthDp >= EXPANDED_MIN_WIDTH_DP) LayoutMode.EXPANDED else LayoutMode.COMPACT

fun shouldSubmitComposerOnEnter(
  isKeyDown: Boolean,
  isEnterKey: Boolean,
  isShiftPressed: Boolean,
  isCtrlPressed: Boolean,
  isAltPressed: Boolean,
  isMetaPressed: Boolean,
  canSend: Boolean,
): Boolean =
  isKeyDown && isEnterKey && !isShiftPressed && !isCtrlPressed &&
    !isAltPressed && !isMetaPressed && canSend
