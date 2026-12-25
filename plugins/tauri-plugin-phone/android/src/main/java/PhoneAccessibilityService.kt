package com.flarellm.desk.phone

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Path
import android.graphics.Point
import android.graphics.Rect
import android.graphics.Region
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Base64
import android.view.Display
import android.view.ViewConfiguration
import android.view.WindowManager
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import java.io.ByteArrayOutputStream
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ExecutionException
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

class SizeDump(val width: Int, val height: Int)
class TreeDump(
  val generation: Long,
  val `package`: String?,
  val screen: SizeDump,
  val nodes: List<NodeDump>,
  val truncated: Boolean,
)
class ScreenshotDump(val width: Int, val height: Int, val mime: String, val base64: String)
class ActionDump(val performed: Boolean, val detail: String?)

/** When Rust gives up on a call that has not started to act. */
class Deadline(private val startByMs: Long) {
  fun check() {
    if (System.currentTimeMillis() > startByMs) {
      throw PhoneException("timedOut", "The phone was too busy to act in time; nothing was done.")
    }
  }
}

/**
 * The actuator. Android binds it after the user turns it on under Settings >
 * Accessibility, and unbinds it when they turn it off; `instance` is set for
 * exactly that span. It performs no work on its own: every method here runs
 * because the Rust host asked through [PhonePlugin].
 *
 * The plugin calls it from one worker thread, never the UI thread: each call
 * waits for the phone (IPC per node, a gesture's end, a screenshot).
 *
 * Every action on the screen names the read it was decided from. It runs only
 * if that is the latest read, nothing was done since, the same window is still
 * in front, and a second look finds the target as it was read.
 */
class PhoneAccessibilityService : AccessibilityService() {
  companion object {
    @Volatile
    var instance: PhoneAccessibilityService? = null
      private set

    /** Nodes one read may visit, reported or not. */
    private const val MAX_VISITED = 8000
    /** Time one look may take before it stops short; Rust allows a call 10 s. */
    private const val MAX_LOOK_MS = 4000

    private fun clip(text: CharSequence?, max: Int): String? {
      if (text == null) return null
      val s = text.toString()
      return if (s.length <= max) s else s.substring(0, max) + "…"
    }
  }

  private val main = Handler(Looper.getMainLooper())

  class ReadOptions(val maxDepth: Int, val maxNodes: Int, val maxTextChars: Int, val visibleOnly: Boolean)

  /** One look at the window in front: `infos[i]` is the live node behind `nodes[i]`. */
  private class Look(
    val windowId: Int,
    val pkg: String?,
    val nodes: List<NodeDump>,
    val infos: List<AccessibilityNodeInfo>,
    val truncated: Boolean,
  )
  private class Read(val options: ReadOptions, val look: Look)

  /** The latest read, until an action uses it up. */
  private var read: Read? = null
  private var generation: Long = 0

  @Volatile
  var foregroundPackage: String? = null
    private set

  override fun onServiceConnected() {
    super.onServiceConnected()
    instance = this
  }

  override fun onAccessibilityEvent(event: AccessibilityEvent?) {
    if (event?.eventType == AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED) {
      event.packageName?.let { foregroundPackage = it.toString() }
    }
  }

  override fun onInterrupt() {}

  override fun onUnbind(intent: Intent?): Boolean {
    instance = null
    return super.onUnbind(intent)
  }

  override fun onDestroy() {
    instance = null
    super.onDestroy()
  }

  /** The whole display, including the parts behind the system bars. */
  private fun screenSize(): SizeDump {
    val windows = getSystemService(WINDOW_SERVICE) as WindowManager
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      val bounds = windows.maximumWindowMetrics.bounds
      return SizeDump(bounds.width(), bounds.height())
    }
    val size = Point()
    @Suppress("DEPRECATION")
    windows.defaultDisplay.getRealSize(size)
    return SizeDump(size.x, size.y)
  }

  /** Reads the window in front for the caller, and remembers it for the action that follows. */
  @Synchronized
  fun dumpTree(options: ReadOptions): TreeDump {
    read = null
    val look = look(options)
    generation += 1
    read = Read(options, look)
    return TreeDump(generation, look.pkg, screenSize(), look.nodes, look.truncated)
  }

  /** The window in front, pre-order, bounded by depth and count. */
  private fun look(options: ReadOptions): Look {
    // Android answers from a cache that trails the screen. Drop it, or before
    // Android 13 ask for each node again.
    val refreshEach = Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || !clearCache()
    val root = rootInActiveWindow
      ?: throw PhoneException("failed", "No window is in front to read. Unlock the phone or open an app first.")
    val nodes = ArrayList<NodeDump>()
    val infos = ArrayList<AccessibilityNodeInfo>()
    var truncated = false
    var visited = 0
    val started = SystemClock.elapsedRealtime()

    /** A visited node whose children are fetched one by one, so a limit stops the work too. */
    class Frame(val node: AccessibilityNodeInfo, val id: Int?, val depth: Int, val secret: Boolean) {
      val count = node.childCount
      var next = 0
    }
    val stack = ArrayDeque<Frame>()

    fun visit(n: AccessibilityNodeInfo, parent: Int?, depth: Int, insideSecret: Boolean) {
      visited += 1
      if (refreshEach && !n.refresh()) {
        truncated = true
        return
      }
      var id = parent
      // Some toolkits put a field's text in children of the field.
      val secret = insideSecret || isSecret(n)
      if (!options.visibleOnly || n.isVisibleToUser) {
        id = nodes.size
        nodes.add(dump(n, id, parent, depth, secret, options.maxTextChars))
        infos.add(n)
      }
      if (depth + 1 < options.maxDepth) stack.addLast(Frame(n, id, depth, secret))
      else if (n.childCount > 0) truncated = true
    }

    visit(root, null, 0, false)
    while (stack.isNotEmpty()) {
      val frame = stack.last()
      if (frame.next >= frame.count) {
        stack.removeLast()
        continue
      }
      if (nodes.size >= options.maxNodes || visited >= MAX_VISITED || SystemClock.elapsedRealtime() - started > MAX_LOOK_MS) {
        truncated = true
        break
      }
      val child = frame.node.getChild(frame.next++)
      if (child == null) {
        // Gone or not answering: whatever it was is missing from this look.
        truncated = true
        continue
      }
      visit(child, frame.id, frame.depth + 1, frame.secret)
    }
    return Look(root.windowId, root.packageName?.toString(), nodes, infos, truncated)
  }

  private fun hint(n: AccessibilityNodeInfo): CharSequence? =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) n.hintText else null

  /**
   * A password field, even while its "show password" toggle is on: the
   * password flag goes away then, but the input type or the name often stays.
   */
  private fun isSecret(n: AccessibilityNodeInfo): Boolean =
    n.isPassword || isPasswordInput(n.inputType) ||
      (n.isEditable && listOf(n.viewIdResourceName?.substringAfter(":id/"), hint(n), n.contentDescription).any { namesSecret(it?.toString()) })

  private fun dump(n: AccessibilityNodeInfo, id: Int, parent: Int?, depth: Int, secret: Boolean, maxTextChars: Int): NodeDump {
    val rect = Rect()
    n.getBoundsInScreen(rect)
    fun shown(text: CharSequence?) = if (secret) null else clip(text, maxTextChars)
    return NodeDump(
      id = id,
      parent = parent,
      depth = depth,
      `class` = (n.className?.toString() ?: "View").substringAfterLast('.'),
      text = shown(n.text),
      description = shown(n.contentDescription),
      resourceId = n.viewIdResourceName,
      hint = shown(hint(n)),
      bounds = BoundsDump(rect.left, rect.top, rect.right, rect.bottom),
      clickable = n.isClickable,
      longClickable = n.isLongClickable,
      editable = n.isEditable,
      focusable = n.isFocusable,
      focused = n.isFocused,
      scrollable = n.isScrollable,
      checkable = n.isCheckable,
      checked = n.isChecked,
      selected = n.isSelected,
      enabled = n.isEnabled,
      password = secret,
    )
  }

  /**
   * Uses up the read an action names and looks at the screen again. Returns
   * the look the action was decided from and the one now.
   */
  private fun recheck(expected: Long): Pair<Look, Look> {
    val last = read.takeIf { expected == generation }
      ?: throw PhoneException("failed", "That screen read is out of date. Read the screen again and pick from the new result.")
    read = null
    val now = look(last.options)
    if (now.windowId != last.look.windowId || now.pkg != last.look.pkg) {
      throw PhoneException("failed", "Another window came to the front since the screen was read. Read the screen again.")
    }
    // The caller knew about a cut in the first look, not about one in this.
    if (now.truncated && !last.look.truncated) {
      throw PhoneException("failed", "The screen could not be read in full again. Read the screen again.")
    }
    return last.look to now
  }

  /** Where a node of the earlier look is now. */
  private fun find(id: Int, before: Look, now: Look): Int {
    val info = before.infos.getOrNull(id)
      ?: throw PhoneException("failed", "Node $id is not in the last screen read.")
    // Equal means the same view, whatever it shows now; callers compare that.
    val at = now.infos.indexOf(info)
    if (at < 0) throw PhoneException("failed", "Node $id is gone from the screen. Read the screen again.")
    return at
  }

  /** A touch lands on the topmost window, which may be the keyboard, a bubble or a system bar. */
  private fun requireReachable(x: Int, y: Int, before: Look, now: Look) {
    val screen = screenSize()
    if (x < 0 || y < 0 || x >= screen.width || y >= screen.height) {
      throw PhoneException("failed", "($x, $y) is off the ${screen.width}×${screen.height} screen.")
    }
    val top = windows.sortedByDescending { it.layer }.firstOrNull { window ->
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        Region().also { window.getRegionInScreen(it) }.contains(x, y)
      } else {
        Rect().also { window.getBoundsInScreen(it) }.contains(x, y)
      }
    }
    if (top?.id != now.windowId) {
      throw PhoneException("failed", "Something else covers ($x, $y), such as the keyboard or a system bar.")
    }
    requireSame(touched(before.nodes, x, y), touched(now.nodes, x, y))
  }

  /** Sends a gesture and waits for it to end. */
  private fun dispatch(path: Path, durationMs: Long): ActionDump {
    val gesture = GestureDescription.Builder()
      .addStroke(GestureDescription.StrokeDescription(path, 0, durationMs))
      .build()
    val done = CompletableFuture<Boolean>()
    val accepted = dispatchGesture(
      gesture,
      object : GestureResultCallback() {
        override fun onCompleted(g: GestureDescription?) { done.complete(true) }
        override fun onCancelled(g: GestureDescription?) { done.complete(false) }
      },
      main,
    )
    if (!accepted) throw PhoneException("failed", "The system refused the gesture.")
    if (!await(done, durationMs + 2000)) throw PhoneException("failed", "The system cancelled the gesture.")
    return ActionDump(true, "gesture")
  }

  private fun <T> await(future: CompletableFuture<T>, limitMs: Long): T =
    try {
      future.get(limitMs, TimeUnit.MILLISECONDS)
    } catch (e: TimeoutException) {
      future.cancel(false)
      throw PhoneException("timedOut", "The phone did not finish in time.")
    } catch (e: ExecutionException) {
      throw e.cause ?: e
    }

  private fun tapAt(x: Int, y: Int, longPress: Boolean, before: Look, now: Look, due: Deadline): ActionDump {
    requireReachable(x, y, before, now)
    due.check()
    return dispatch(Path().apply { moveTo(x.toFloat(), y.toFloat()) }, if (longPress) 600L else 60L)
  }

  @Synchronized
  fun tapPoint(x: Int, y: Int, generation: Long, longPress: Boolean, due: Deadline): ActionDump {
    val (before, now) = recheck(generation)
    return tapAt(x, y, longPress, before, now, due)
  }

  /**
   * Taps a node from the last read: the click action of the nearest clickable
   * node at or above it, otherwise a gesture at its center. The approval rule
   * in the host looks at the same target.
   */
  @Synchronized
  fun tapNode(id: Int, generation: Long, longPress: Boolean, due: Deadline): ActionDump {
    val (before, now) = recheck(generation)
    val at = find(id, before, now)
    val target = pressTarget(before.nodes, id, longPress)
    if (target == null) {
      requireSame(listOf(before.nodes[id]), listOf(now.nodes[at]))
      val bounds = before.nodes[id].bounds
      if (bounds.right <= bounds.left || bounds.bottom <= bounds.top) {
        throw PhoneException("failed", "Node $id has no bounds to tap.")
      }
      return tapAt((bounds.left + bounds.right) / 2, (bounds.top + bounds.bottom) / 2, longPress, before, now, due)
    }
    val targetNow = find(target, before, now)
    requireSame(subtree(before.nodes, target), subtree(now.nodes, targetNow))
    due.check()
    val action = if (longPress) AccessibilityNodeInfo.ACTION_LONG_CLICK else AccessibilityNodeInfo.ACTION_CLICK
    if (!now.infos[targetNow].performAction(action)) {
      throw PhoneException("failed", "The app did not accept the tap on node $id.")
    }
    return ActionDump(true, "click action")
  }

  @Synchronized
  fun typeText(text: String, id: Int, generation: Long, append: Boolean, due: Deadline): ActionDump {
    val (before, now) = recheck(generation)
    val at = find(id, before, now)
    val field = now.nodes[at]
    requireSame(listOf(before.nodes[id]), listOf(field))
    if (!field.editable) throw PhoneException("failed", "Node $id is not an editable field.")
    val node = now.infos[at]
    val value = if (append) {
      // What a password field reports is dots, not its text.
      if (field.password) throw PhoneException("failed", "A password field can only be replaced, not added to.")
      val hinting = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && node.isShowingHintText
      (if (hinting) "" else node.text?.toString() ?: "") + text
    } else text
    val args = Bundle()
    args.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, value)
    due.check()
    if (!node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)) {
      throw PhoneException("failed", "The field did not accept the text.")
    }
    return ActionDump(true, "set text")
  }

  @Synchronized
  fun swipe(x1: Int, y1: Int, x2: Int, y2: Int, durationMs: Long, generation: Long, due: Deadline): ActionDump {
    // Rust applies fixed limits; these are the device's own.
    val slop = ViewConfiguration.get(this).scaledTouchSlop
    val distance = hypot((x2 - x1).toDouble(), (y2 - y1).toDouble())
    val moved = distance * min(1.0, ViewConfiguration.getLongPressTimeout() / 2.0 / durationMs)
    if (distance < 4 * slop || moved < 1.5 * slop) {
      throw PhoneException("invalid", "The swipe is too short or too slow and would act as a tap.")
    }
    val (before, now) = recheck(generation)
    requireReachable(x1, y1, before, now)
    due.check()
    return dispatch(
      Path().apply {
        moveTo(x1.toFloat(), y1.toFloat())
        lineTo(x2.toFloat(), y2.toFloat())
      },
      durationMs,
    )
  }

  @Synchronized
  fun press(key: String, generation: Long?, due: Deadline): ActionDump {
    val action = when (key) {
      "back" -> GLOBAL_ACTION_BACK
      "home" -> GLOBAL_ACTION_HOME
      "recents" -> GLOBAL_ACTION_RECENTS
      else -> throw PhoneException("invalid", "\"key\" must be back, home or recents.")
    }
    // Back acts on the window in front, so it has to be the one that was read.
    if (key == "back") recheck(generation ?: throw PhoneException("invalid", "\"generation\" is required for back."))
    read = null
    due.check()
    if (!performGlobalAction(action)) {
      throw PhoneException("failed", "The system refused the $key button.")
    }
    return ActionDump(true, null)
  }

  @Synchronized
  fun launch(pkg: String, due: Deadline): ActionDump {
    read = null
    val intent = packageManager.getLaunchIntentForPackage(pkg)
      ?: throw PhoneException("failed", "No launchable app with package \"$pkg\" is installed.")
    intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    due.check()
    startActivity(intent)
    return ActionDump(true, null)
  }

  fun screenshot(maxDimension: Int, quality: Int): ScreenshotDump {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
      throw PhoneException("unsupported", "Screenshots need Android 11 or newer.")
    }
    val taken = CompletableFuture<ScreenshotResult>()
    takeScreenshot(
      Display.DEFAULT_DISPLAY,
      { it.run() },
      object : TakeScreenshotCallback {
        override fun onSuccess(result: ScreenshotResult) {
          // Nobody is waiting any more: the buffer is ours to close.
          if (!taken.complete(result)) result.hardwareBuffer.close()
        }

        override fun onFailure(errorCode: Int) {
          val why = when (errorCode) {
            ERROR_TAKE_SCREENSHOT_INTERVAL_TIME_SHORT -> "Screenshots are rate limited; wait a moment and try again."
            ERROR_TAKE_SCREENSHOT_NO_ACCESSIBILITY_ACCESS -> "The service may not take screenshots."
            ERROR_TAKE_SCREENSHOT_INVALID_DISPLAY -> "The display is not available."
            else -> "The screenshot failed (code $errorCode)."
          }
          taken.completeExceptionally(PhoneException("failed", why))
        }
      },
    )
    val result = await(taken, 4000)
    val bitmap = result.hardwareBuffer.use { buffer ->
      val hardware = Bitmap.wrapHardwareBuffer(buffer, result.colorSpace)
        ?: throw PhoneException("failed", "The screenshot buffer could not be read.")
      try {
        hardware.copy(Bitmap.Config.ARGB_8888, false)
      } finally {
        hardware.recycle()
      }
    } ?: throw PhoneException("failed", "The screenshot could not be copied.")
    val scale = min(1f, maxDimension / max(bitmap.width, bitmap.height).toFloat())
    val scaled = if (scale < 1f) {
      Bitmap.createScaledBitmap(
        bitmap,
        max(1, (bitmap.width * scale).roundToInt()),
        max(1, (bitmap.height * scale).roundToInt()),
        true,
      ).also { bitmap.recycle() }
    } else bitmap
    val out = ByteArrayOutputStream()
    scaled.compress(Bitmap.CompressFormat.JPEG, quality, out)
    val dump = ScreenshotDump(scaled.width, scaled.height, "image/jpeg", Base64.encodeToString(out.toByteArray(), Base64.NO_WRAP))
    scaled.recycle()
    return dump
  }
}
