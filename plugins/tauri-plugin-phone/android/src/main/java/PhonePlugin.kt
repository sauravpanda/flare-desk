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

@InvokeArg
class TreeArgs {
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
  var generation: Long? = null
}

@InvokeArg
class TapArgs {
  var target: TargetArgs? = null
  var longPress: Boolean = false
}

@InvokeArg
class TypeTextArgs {
  var text: String = ""
  var node: Int? = null
  var append: Boolean = false
}

@InvokeArg
class PointArgs {
  var x: Int = 0
  var y: Int = 0
}

@InvokeArg
class SwipeArgs {
  var from: PointArgs? = null
  var to: PointArgs? = null
  var durationMs: Long = 300
}

@InvokeArg
class PressArgs {
  var key: String = ""
}

@InvokeArg
class LaunchArgs {
  var `package`: String = ""
}

@InvokeArg
class ScreenshotArgs {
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
 */
@TauriPlugin
class PhonePlugin(private val activity: Activity) : Plugin(activity) {
  private fun service(invoke: Invoke): PhoneAccessibilityService? {
    val service = PhoneAccessibilityService.instance
    if (service == null) {
      invoke.reject(
        "Flare Desk's accessibility service is off. Turn it on under Settings > Accessibility > Flare Desk, then try again.",
        "serviceNotEnabled",
      )
    }
    return service
  }

  private fun fail(invoke: Invoke, error: Throwable) {
    if (error is PhoneException) invoke.reject(error.message, error.code)
    else invoke.reject(error.message ?: "The phone action failed.", "failed")
  }

  private inline fun guarded(invoke: Invoke, block: () -> Unit) {
    try {
      block()
    } catch (e: Throwable) {
      fail(invoke, e)
    }
  }

  private fun <T : Any> complete(invoke: Invoke): (Result<T>) -> Unit = { result ->
    result.fold({ invoke.resolveObject(it) }, { fail(invoke, it) })
  }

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
  fun requestPermission(invoke: Invoke) = guarded(invoke) {
    val intent = Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)
    intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    activity.startActivity(intent)
    invoke.resolve()
  }

  @Command
  fun tree(invoke: Invoke) = guarded(invoke) {
    val args = invoke.parseArgs(TreeArgs::class.java)
    val service = service(invoke) ?: return
    invoke.resolveObject(service.dumpTree(args.maxDepth, args.maxNodes, args.maxTextChars, args.visibleOnly))
  }

  @Command
  fun screenshot(invoke: Invoke) = guarded(invoke) {
    val args = invoke.parseArgs(ScreenshotArgs::class.java)
    val service = service(invoke) ?: return
    service.screenshot(args.maxDimension, args.quality, complete(invoke))
  }

  @Command
  fun tap(invoke: Invoke) = guarded(invoke) {
    val args = invoke.parseArgs(TapArgs::class.java)
    val target = args.target ?: throw PhoneException("invalid", "\"target\" is required.")
    val service = service(invoke) ?: return
    when (target.kind) {
      "point" -> service.tapAt(
        (target.x ?: throw PhoneException("invalid", "\"x\" is required.")).toFloat(),
        (target.y ?: throw PhoneException("invalid", "\"y\" is required.")).toFloat(),
        args.longPress,
        complete(invoke),
      )
      "node" -> service.tapNode(
        target.id ?: throw PhoneException("invalid", "\"id\" is required."),
        target.generation,
        args.longPress,
        complete(invoke),
      )
      else -> throw PhoneException("invalid", "\"target.kind\" must be point or node.")
    }
  }

  @Command
  fun typeText(invoke: Invoke) = guarded(invoke) {
    val args = invoke.parseArgs(TypeTextArgs::class.java)
    val service = service(invoke) ?: return
    invoke.resolveObject(service.typeText(args.text, args.node, args.append))
  }

  @Command
  fun swipe(invoke: Invoke) = guarded(invoke) {
    val args = invoke.parseArgs(SwipeArgs::class.java)
    val from = args.from ?: throw PhoneException("invalid", "\"from\" is required.")
    val to = args.to ?: throw PhoneException("invalid", "\"to\" is required.")
    val service = service(invoke) ?: return
    service.swipe(from.x.toFloat(), from.y.toFloat(), to.x.toFloat(), to.y.toFloat(), args.durationMs, complete(invoke))
  }

  @Command
  fun press(invoke: Invoke) = guarded(invoke) {
    val args = invoke.parseArgs(PressArgs::class.java)
    val service = service(invoke) ?: return
    invoke.resolveObject(service.press(args.key))
  }

  @Command
  fun launch(invoke: Invoke) = guarded(invoke) {
    val args = invoke.parseArgs(LaunchArgs::class.java)
    val service = service(invoke) ?: return
    invoke.resolveObject(service.launch(args.`package`))
  }
}
