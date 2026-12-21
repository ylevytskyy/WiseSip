package org.wisesip.shrunk

import org.wisesip.Accounts
import org.wisesip.MediaOptions

/** Starts an [Accounts], which loads the library, and prints what that threw (see `FreshJvmTest`). */
fun main() {
    val outcome = try {
        Accounts(MediaOptions.Custom).close()
        "started"
    } catch (e: Throwable) {
        "${e.javaClass.name}: ${e.message}"
    }
    println("RESULT load=$outcome")
    System.out.flush()
    Runtime.getRuntime().halt(0)
}
