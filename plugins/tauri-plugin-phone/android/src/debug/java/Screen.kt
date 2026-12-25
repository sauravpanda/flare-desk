package com.flarellm.desk.phone

// What one screen read holds, and the comparisons that decide whether the
// screen still is what was read. Nothing here touches Android, so it runs in
// plain JVM tests.

/** A failure the plugin reports to Rust with a stable code. */
class PhoneException(val code: String, message: String) : Exception(message)

data class BoundsDump(val left: Int, val top: Int, val right: Int, val bottom: Int) {
  fun contains(x: Int, y: Int) = x in left until right && y in top until bottom
}

data class NodeDump(
  /** The node's position in the read. */
  val id: Int,
  val parent: Int?,
  val depth: Int,
  val `class`: String,
  val text: String?,
  val description: String?,
  val resourceId: String?,
  val hint: String?,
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
) {
  /** Everything but its place in the read, which shifts when something else changes, and focus. */
  fun identity() = copy(id = 0, parent = null, depth = 0, focused = false)
}

/** The nearest node at or above [id] that takes the press itself, if any. */
fun pressTarget(nodes: List<NodeDump>, id: Int, longPress: Boolean): Int? {
  var at: Int? = id
  while (at != null) {
    val node = nodes[at]
    if (if (longPress) node.longClickable else node.clickable) return at
    at = node.parent
  }
  return null
}

/** The node and everything inside it, in order. */
fun subtree(nodes: List<NodeDump>, root: Int): List<NodeDump> {
  val inside = hashSetOf(root)
  return nodes.filter { node ->
    node.id == root || (node.parent != null && node.parent in inside && inside.add(node.id))
  }
}

/** Every node that covers a point, in order. */
fun under(nodes: List<NodeDump>, x: Int, y: Int): List<NodeDump> = nodes.filter { it.bounds.contains(x, y) }

/**
 * What a touch at a point is decided from: every node that covers it, and
 * everything inside those that take a press. The label of a wide row may sit
 * well away from the point.
 */
fun touched(nodes: List<NodeDump>, x: Int, y: Int): List<NodeDump> =
  under(nodes, x, y).flatMap { if (it.clickable || it.longClickable) subtree(nodes, it.id) else listOf(it) }

fun requireSame(read: List<NodeDump>, now: List<NodeDump>) {
  if (read.map { it.identity() } != now.map { it.identity() }) {
    throw PhoneException("failed", "That part of the screen changed since it was read. Read the screen again.")
  }
}

/**
 * Android's `inputType` for a password, including the "visible password" kind
 * a field switches to when the user reveals it.
 */
fun isPasswordInput(inputType: Int): Boolean {
  val variation = inputType and 0xff0 // TYPE_MASK_VARIATION
  return when (inputType and 0xf) { // TYPE_MASK_CLASS
    1 -> variation == 0x80 || variation == 0x90 || variation == 0xe0 // text: password, visible, web
    2 -> variation == 0x10 // number: password
    else -> false
  }
}

private val SECRET_PART = Regex("passw|passcode|passphrase|kennwort|contrase|senha|secret", RegexOption.IGNORE_CASE)
private val SECRET_WORD = setOf("pin", "pwd", "pass", "cvv", "cvc", "otp")
private val WORD_BREAK = Regex("[^A-Za-z0-9]+|(?<=[a-z])(?=[A-Z])")

/** Whether a field's id or label says it holds a secret, for one whose password flag is off. */
fun namesSecret(name: String?): Boolean =
  name != null && (SECRET_PART.containsMatchIn(name) || name.split(WORD_BREAK).any { it.lowercase() in SECRET_WORD })
