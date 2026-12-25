package com.flarellm.desk.phone

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class ScreenTest {
  private fun node(id: Int, parent: Int?, text: String? = null, clickable: Boolean = false, top: Int = 0) = NodeDump(
    id = id, parent = parent, depth = 0, `class` = "View", text = text, description = null, resourceId = null,
    hint = null, bounds = BoundsDump(0, top, 100, top + 100), clickable = clickable, longClickable = false,
    editable = false, focusable = false, focused = false, scrollable = false, checkable = false, checked = false,
    selected = false, enabled = true, password = false,
  )

  /** Two rows, each a clickable box around a label. */
  private val list = listOf(
    node(0, null),
    node(1, 0, clickable = true),
    node(2, 1, "Alice"),
    node(3, 0, clickable = true, top = 100),
    node(4, 3, "Bob", top = 100),
  )

  @Test
  fun aPressGoesToTheNearestClickableNodeAbove() {
    assertEquals(1, pressTarget(list, 2, false))
    assertEquals(3, pressTarget(list, 3, false))
    assertNull(pressTarget(list, 0, false))
    assertNull("nothing takes a long press", pressTarget(list, 2, true))
  }

  @Test
  fun aSubtreeStopsAtTheNextRow() {
    assertEquals(listOf(1, 2), subtree(list, 1).map { it.id })
    assertEquals(5, subtree(list, 0).size)
    assertEquals(listOf(0, 3, 4), under(list.map { if (it.id == 0) it.copy(bounds = BoundsDump(0, 0, 100, 200)) else it }, 50, 150).map { it.id })
  }

  @Test
  fun aReboundRowIsNotTheRowThatWasRead() {
    val moved = list.map { it.copy(id = it.id + 7, parent = it.parent?.plus(7), focused = true) }
    requireSame(list, moved)
    val rebound = list.map { if (it.id == 2) it.copy(text = "Mallory") else it }
    assertThrows(PhoneException::class.java) { requireSame(subtree(list, 1), subtree(rebound, 1)) }
    requireSame(subtree(list, 3), subtree(rebound, 3))
    // Something new appeared inside the row.
    assertThrows(PhoneException::class.java) { requireSame(subtree(list, 1), subtree(list, 1) + node(9, 1, "Send")) }
  }

  @Test
  fun aPointIsCheckedAgainstTheWholeRowAroundIt() {
    // The label covers only the left end of a row that is pressed at its right end.
    val row = listOf(
      node(0, null).copy(bounds = BoundsDump(0, 0, 1000, 100), clickable = true),
      node(1, 0, "Alice"),
    )
    val reused = listOf(row[0], row[1].copy(text = "Delete account"))
    assertEquals(listOf(0), under(row, 900, 50).map { it.id })
    requireSame(touched(row, 900, 50), touched(row, 900, 50))
    assertThrows(PhoneException::class.java) { requireSame(touched(row, 900, 50), touched(reused, 900, 50)) }
    // A container that takes no press does not tie the point to what is elsewhere in it.
    val plain = row.map { it.copy(clickable = false) }
    requireSame(touched(plain, 900, 50), touched(plain.map { if (it.id == 1) it.copy(text = "12:01") else it }, 900, 50))
  }

  @Test
  fun revealedPasswordFieldsStaySecret() {
    // text|textPassword, |textVisiblePassword, |textWebPassword, number|numberPassword
    for (type in listOf(0x81, 0x91, 0xe1, 0x12)) assertTrue(isPasswordInput(type))
    // text, |textEmailAddress, number, number|signed+decimal, phone, none
    for (type in listOf(0x1, 0x21, 0x2, 0x3002, 0x3, 0)) assertFalse(isPasswordInput(type))
    for (name in listOf("password", "etPin", "pin_code", "Enter your Passcode", "card-cvv", "userPwd")) {
      assertTrue(name, namesSecret(name))
    }
    for (name in listOf("search", "spinner", "shipping", "compass_heading", null)) assertFalse("$name", namesSecret(name))
  }
}
