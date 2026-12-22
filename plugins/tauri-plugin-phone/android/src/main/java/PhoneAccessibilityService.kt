package com.flarellm.desk.phone

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Path
import android.graphics.Rect
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Base64
import android.view.Display
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import java.io.ByteArrayOutputStream
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/** A failure the plugin reports to Rust with a stable code. */
class PhoneException(val code: String, message: String) : Exception(message)

class NodeDump(
  val id: Int,
  val parent: Int?,
  val depth: Int,
  val `class`: String,
  val text: String?,
  val description: String?,
  val resourceId: String?,
  val bounds: BoundsDump,
  val clickable: Boolean,
  val longClickable: Boolean,
  val editable: Boolean,
  val focusable: Boolean,
  val focused: Boolean,
  val scrollable: Boolean,
  val checkable: Boolean,
  val checked: Boolean,
  val selected: Boolean,
  val enabled: Boolean,
  val password: Boolean,
)

class BoundsDump(val left: Int, val top: Int, val right: Int, val bottom: Int)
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

/**
 * The actuator. Android binds it after the user turns it on under Settings >
 * Accessibility, and unbinds it when they turn it off; `instance` is set for
 * exactly that span. It performs no work on its own: every method here runs
 * because the Rust host asked through [PhonePlugin].
 */
class PhoneAccessibilityService : AccessibilityService() {
  companion object {
    @Volatile
    var instance: PhoneAccessibilityService? = null
      private set

    private fun clip(text: CharSequence?, max: Int): String? {
      if (text == null) return null
      val s = text.toString()
      return if (s.length <= max) s else s.substring(0, max) + "…"
    }
  }

  private val main = Handler(Looper.getMainLooper())

  /** Nodes of the last read, by id. Only that read's ids are valid. */
  private var lastNodes: Map<Int, AccessibilityNodeInfo> = emptyMap()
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

  private fun screenSize(): SizeDump {
    val metrics = resources.displayMetrics
    return SizeDump(metrics.widthPixels, metrics.heightPixels)
  }

  /** The window in front, pre-order, bounded by depth and count. */
  @Synchronized
  fun dumpTree(maxDepth: Int, maxNodes: Int, maxTextChars: Int, visibleOnly: Boolean): TreeDump {
    val root = rootInActiveWindow
      ?: throw PhoneException("failed", "No window is in front to read. Unlock the phone or open an app first.")
    generation += 1
    val registry = HashMap<Int, AccessibilityNodeInfo>()
    val nodes = ArrayList<NodeDump>()
    var truncated = false

    class Frame(val node: AccessibilityNodeInfo, val parent: Int?, val depth: Int)
    val stack = ArrayDeque<Frame>()
    stack.addLast(Frame(root, null, 0))
    while (stack.isNotEmpty()) {
      val frame = stack.removeLast()
      if (nodes.size >= maxNodes) {
        truncated = true
        break
      }
      val n = frame.node
      var id: Int? = null
      if (!visibleOnly || n.isVisibleToUser) {
        id = nodes.size
        val rect = Rect()
        n.getBoundsInScreen(rect)
        val password = n.isPassword
        nodes.add(
          NodeDump(
            id = id,
            parent = frame.parent,
            depth = frame.depth,
            `class` = (n.className?.toString() ?: "View").substringAfterLast('.'),
            text = if (password) null else clip(n.text, maxTextChars),
            description = clip(n.contentDescription, maxTextChars),
            resourceId = n.viewIdResourceName,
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
            password = password,
          )
        )
        registry[id] = n
      }
      if (frame.depth + 1 >= maxDepth) {
        if (n.childCount > 0) truncated = true
        continue
      }
      // Push in reverse so children come out in document order.
      for (i in n.childCount - 1 downTo 0) {
        val child = n.getChild(i) ?: continue
        stack.addLast(Frame(child, id ?: frame.parent, frame.depth + 1))
      }
    }
    lastNodes = registry
    return TreeDump(generation, root.packageName?.toString(), screenSize(), nodes, truncated)
  }

  @Synchronized
  private fun node(id: Int, expectedGeneration: Long?): AccessibilityNodeInfo {
    if (expectedGeneration != null && expectedGeneration != generation) {
      throw PhoneException("failed", "The screen was read again since that node id; read it and pick the node again.")
    }
    val node = lastNodes[id]
      ?: throw PhoneException("failed", "Node $id is not in the last screen read. Read the screen first.")
    if (!node.refresh()) {
      throw PhoneException("failed", "Node $id is gone from the screen. Read the screen again.")
    }
    return node
  }

  private fun dispatch(gesture: GestureDescription, done: (Result<Unit>) -> Unit) {
    main.post {
      val accepted = dispatchGesture(
        gesture,
        object : GestureResultCallback() {
          override fun onCompleted(g: GestureDescription?) = done(Result.success(Unit))
          override fun onCancelled(g: GestureDescription?) =
            done(Result.failure(PhoneException("failed", "The system cancelled the gesture.")))
        },
        main,
      )
      if (!accepted) done(Result.failure(PhoneException("failed", "The system refused the gesture.")))
    }
  }

  fun tapAt(x: Float, y: Float, longPress: Boolean, done: (Result<ActionDump>) -> Unit) {
    val screen = screenSize()
    if (x < 0 || y < 0 || x >= screen.width || y >= screen.height) {
      done(Result.failure(PhoneException("failed", "(${x.toInt()}, ${y.toInt()}) is off the ${screen.width}×${screen.height} screen.")))
      return
    }
    val path = Path().apply { moveTo(x, y) }
    val duration = if (longPress) 600L else 60L
    val gesture = GestureDescription.Builder()
      .addStroke(GestureDescription.StrokeDescription(path, 0, duration))
      .build()
    dispatch(gesture) { done(it.map { ActionDump(true, "gesture") }) }
  }

  /**
   * Taps a node from the last read: its own click action if it or an ancestor
   * is clickable, otherwise a gesture at its center.
   */
  fun tapNode(id: Int, expectedGeneration: Long?, longPress: Boolean, done: (Result<ActionDump>) -> Unit) {
    val node = node(id, expectedGeneration)
    val action = if (longPress) AccessibilityNodeInfo.ACTION_LONG_CLICK else AccessibilityNodeInfo.ACTION_CLICK
    var target: AccessibilityNodeInfo? = node
    while (target != null && !(if (longPress) target.isLongClickable else target.isClickable)) {
      target = target.parent
    }
    if (target != null && target.performAction(action)) {
      done(Result.success(ActionDump(true, "click action")))
      return
    }
    val rect = Rect()
    node.getBoundsInScreen(rect)
    if (rect.isEmpty) {
      done(Result.failure(PhoneException("failed", "Node $id has no bounds to tap.")))
      return
    }
    tapAt(rect.exactCenterX(), rect.exactCenterY(), longPress, done)
  }

  fun typeText(text: String, nodeId: Int?, append: Boolean): ActionDump {
    val node = if (nodeId != null) {
      node(nodeId, null)
    } else {
      focusedEditable()
        ?: throw PhoneException("failed", "No text field has focus. Tap a field first, or pass its node id.")
    }
    if (!node.isEditable) {
      throw PhoneException("failed", "Node $nodeId is not an editable field.")
    }
    val value = if (append) (node.text?.toString() ?: "") + text else text
    val args = Bundle()
    args.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, value)
    if (!node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)) {
      throw PhoneException("failed", "The field did not accept the text.")
    }
    return ActionDump(true, "set text")
  }

  /**
   * The field that has input focus. A WebView reports itself as focused and
   * keeps the real field underneath, so search down from the focused node for
   * a focused editable descendant before giving up.
   */
  private fun focusedEditable(): AccessibilityNodeInfo? {
    val root = rootInActiveWindow ?: return null
    val focused = root.findFocus(AccessibilityNodeInfo.FOCUS_INPUT) ?: return null
    if (focused.isEditable) return focused
    val stack = ArrayDeque<AccessibilityNodeInfo>()
    stack.addLast(focused)
    var visited = 0
    while (stack.isNotEmpty() && visited < 2000) {
      val n = stack.removeLast()
      visited += 1
      if (n.isEditable && n.isFocused) return n
      for (i in 0 until n.childCount) n.getChild(i)?.let { stack.addLast(it) }
    }
    return null
  }

  fun swipe(x1: Float, y1: Float, x2: Float, y2: Float, durationMs: Long, done: (Result<ActionDump>) -> Unit) {
    val path = Path().apply {
      moveTo(x1, y1)
      lineTo(x2, y2)
    }
    val gesture = GestureDescription.Builder()
      .addStroke(GestureDescription.StrokeDescription(path, 0, durationMs))
      .build()
    dispatch(gesture) { done(it.map { ActionDump(true, "gesture") }) }
  }

  fun press(key: String): ActionDump {
    val action = when (key) {
      "back" -> GLOBAL_ACTION_BACK
      "home" -> GLOBAL_ACTION_HOME
      "recents" -> GLOBAL_ACTION_RECENTS
      else -> throw PhoneException("invalid", "\"key\" must be back, home or recents.")
    }
    if (!performGlobalAction(action)) {
      throw PhoneException("failed", "The system refused the $key button.")
    }
    return ActionDump(true, null)
  }

  fun launch(pkg: String): ActionDump {
    val intent = packageManager.getLaunchIntentForPackage(pkg)
      ?: throw PhoneException("failed", "No launchable app with package \"$pkg\" is installed.")
    intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    startActivity(intent)
    return ActionDump(true, null)
  }

  fun screenshot(maxDimension: Int, quality: Int, done: (Result<ScreenshotDump>) -> Unit) {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
      done(Result.failure(PhoneException("unsupported", "Screenshots need Android 11 or newer.")))
      return
    }
    takeScreenshot(
      Display.DEFAULT_DISPLAY,
      mainExecutor,
      object : TakeScreenshotCallback {
        override fun onSuccess(result: ScreenshotResult) {
          try {
            val buffer = result.hardwareBuffer
            val hardware = Bitmap.wrapHardwareBuffer(buffer, result.colorSpace)
              ?: throw PhoneException("failed", "The screenshot buffer could not be read.")
            val bitmap = hardware.copy(Bitmap.Config.ARGB_8888, false)
            hardware.recycle()
            buffer.close()
            val longest = max(bitmap.width, bitmap.height).toFloat()
            val scale = min(1f, maxDimension / longest)
            val scaled = if (scale < 1f) {
              Bitmap.createScaledBitmap(
                bitmap,
                max(1, (bitmap.width * scale).roundToInt()),
                max(1, (bitmap.height * scale).roundToInt()),
                true,
              )
            } else bitmap
            val out = ByteArrayOutputStream()
            scaled.compress(Bitmap.CompressFormat.JPEG, quality, out)
            done(
              Result.success(
                ScreenshotDump(scaled.width, scaled.height, "image/jpeg", Base64.encodeToString(out.toByteArray(), Base64.NO_WRAP))
              )
            )
          } catch (e: Exception) {
            done(Result.failure(e))
          }
        }

        override fun onFailure(errorCode: Int) {
          val why = when (errorCode) {
            ERROR_TAKE_SCREENSHOT_INTERVAL_TIME_SHORT -> "Screenshots are rate limited; wait a moment and try again."
            ERROR_TAKE_SCREENSHOT_NO_ACCESSIBILITY_ACCESS -> "The service may not take screenshots."
            ERROR_TAKE_SCREENSHOT_INVALID_DISPLAY -> "The display is not available."
            else -> "The screenshot failed (code $errorCode)."
          }
          done(Result.failure(PhoneException("failed", why)))
        }
      },
    )
  }
}
