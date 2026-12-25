package com.flarellm.desk.phone

import android.app.Activity
import android.content.Intent
import android.os.Build
import android.provider.Settings
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin
import java.util.concurrent.Executors

/** Rust adds `startByMs` to every call; missing, the call is already too late. */
@InvokeArg
open class TimedArgs {
  var startByMs: Long = 0
}

@InvokeArg
class TreeArgs : TimedArgs() {
  var maxDepth: Int = 24
  var maxNodes: Int = 300
  var maxTextChars: Int = 120
  var visibleOnly: Boolean = true
}

@InvokeArg
class TargetArgs {
  var kind: String = ""
  var x: Int? = null
  var y: Int? = null
  var id: Int? = null
}

@InvokeArg
class TapArgs : TimedArgs() {
  var target: TargetArgs? = null
  var generation: Long? = null
  var longPress: Boolean = false
}

@InvokeArg
class TypeTextArgs : TimedArgs() {
  var text: String = ""
  var node: Int? = null
  var generation: Long? = null
  var append: Boolean = false
}

@InvokeArg
class PointArgs {
  var x: Int = 0
  var y: Int = 0
}

@InvokeArg
class SwipeArgs : TimedArgs() {
  var from: PointArgs? = null
  var to: PointArgs? = null
  var generation: Long? = null
  var durationMs: Long = 300
}

@InvokeArg
class PressArgs : TimedArgs() {
  var key: String = ""
  var generation: Long? = null
}

@InvokeArg
class LaunchArgs : TimedArgs() {
  var `package`: String = ""
}

@InvokeArg
class ScreenshotArgs : TimedArgs() {
  var maxDimension: Int = 720
  var quality: Int = 70
}

class StatusDump(
  val supported: Boolean,
  val serviceEnabled: Boolean,
  val apiLevel: Int,
  val canScreenshot: Boolean,
  val foregroundPackage: String?,
)

/**
 * The bridge Rust calls (`run_mobile_plugin("tree", …)`). Argument ranges are
 * checked in Rust before they get here; this side only refuses to act while
 * the service is off and reports what the phone did.
 *
 * Tauri runs commands on the UI thread. All but the two that only look
 * something up move to one worker thread, which also keeps them in order.
 */
@TauriPlugin
class PhonePlugin(private val activity: Activity) : Plugin(activity) {
  private val worker = Executors.newSingleThreadExecutor { Thread(it, "phone-control") }

  private fun fail(invoke: Invoke, error: Throwable) {
    val code = (error as? PhoneException)?.code ?: "failed"
    invoke.reject(error.message ?: "The phone action failed.", code)
  }

  /** Runs a call on the worker and answers with what it returns. */
  private fun <A : TimedArgs> answer(invoke: Invoke, type: Class<A>, work: PhoneAccessibilityService.(A, Deadline) -> Any) {
    worker.execute {
      try {
        val args = invoke.parseArgs(type)
        val due = Deadline(args.startByMs)
        due.check()
        val service = PhoneAccessibilityService.instance ?: throw PhoneException(
          "serviceNotEnabled",
          "Flare Desk's accessibility service is off. Turn it on under Settings > Accessibility > Flare Desk, then try again.",
        )
        invoke.resolveObject(service.work(args, due))
      } catch (e: Throwable) {
        fail(invoke, e)
      }
    }
  }

  private fun <T : Any> required(value: T?, name: String): T =
    value ?: throw PhoneException("invalid", "\"$name\" is required.")

  @Command
  fun status(invoke: Invoke) {
    val service = PhoneAccessibilityService.instance
    invoke.resolveObject(
      StatusDump(
        supported = true,
        serviceEnabled = service != null,
        apiLevel = Build.VERSION.SDK_INT,
        canScreenshot = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R,
        foregroundPackage = service?.foregroundPackage,
      )
    )
  }

  /** Android has no in-app grant for accessibility services: send the user to the system page. */
  @Command
  fun requestPermission(invoke: Invoke) {
    val intent = Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)
    intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    try {
      activity.startActivity(intent)
      invoke.resolve()
    } catch (e: Exception) {
      fail(invoke, e)
    }
  }

  @Command
  fun tree(invoke: Invoke) = answer(invoke, TreeArgs::class.java) { args, _ ->
    dumpTree(PhoneAccessibilityService.ReadOptions(args.maxDepth, args.maxNodes, args.maxTextChars, args.visibleOnly))
  }

  @Command
  fun screenshot(invoke: Invoke) = answer(invoke, ScreenshotArgs::class.java) { args, _ ->
    screenshot(args.maxDimension, args.quality)
  }

  @Command
  fun tap(invoke: Invoke) = answer(invoke, TapArgs::class.java) { args, due ->
    val target = required(args.target, "target")
    val generation = required(args.generation, "generation")
    when (target.kind) {
      "point" -> tapPoint(required(target.x, "x"), required(target.y, "y"), generation, args.longPress, due)
      "node" -> tapNode(required(target.id, "id"), generation, args.longPress, due)
      else -> throw PhoneException("invalid", "\"target.kind\" must be point or node.")
    }
  }

  @Command
  fun typeText(invoke: Invoke) = answer(invoke, TypeTextArgs::class.java) { args, due ->
    typeText(args.text, required(args.node, "node"), required(args.generation, "generation"), args.append, due)
  }

  @Command
  fun swipe(invoke: Invoke) = answer(invoke, SwipeArgs::class.java) { args, due ->
    val from = required(args.from, "from")
    val to = required(args.to, "to")
    swipe(from.x, from.y, to.x, to.y, args.durationMs, required(args.generation, "generation"), due)
  }

  @Command
  fun press(invoke: Invoke) = answer(invoke, PressArgs::class.java) { args, due ->
    press(args.key, args.generation, due)
  }

  @Command
  fun launch(invoke: Invoke) = answer(invoke, LaunchArgs::class.java) { args, due -> launch(args.`package`, due) }
}
