package veldtest

/**
 * Runs the `main` of the class named first, and ends the process. An app of Android never returns from
 * its `main`: when a program does, the runtime is taken down under the threads that still work.
 */
object OnAndroid {
    @JvmStatic
    fun main(args: Array<String>) {
        val main = Class.forName(args[0]).getMethod("main", Array<String>::class.java)
        main.invoke(null, args.copyOfRange(1, args.size))
        System.out.flush()
        Runtime.getRuntime().halt(0)
    }
}
