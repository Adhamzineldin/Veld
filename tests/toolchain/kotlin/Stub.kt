package veldtest

import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.concurrent.thread

/** A request as it came over the wire. */
class Seen(val method: String, val target: String, val headers: Map<String, String>, val body: String)

/**
 * An HTTP server that answers by hand, so that a test sees every byte of a request and can break an
 * answer anywhere. [answer] writes to the socket itself; the connection closes after it.
 */
class Stub(private val answer: (Seen, Socket) -> Unit) : AutoCloseable {
    private val server = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
    val seen = CopyOnWriteArrayList<Seen>()
    val url = "http://127.0.0.1:${server.localPort}"

    init {
        thread(isDaemon = true) {
            while (!server.isClosed) {
                val socket = try {
                    server.accept()
                } catch (_: java.io.IOException) {
                    break
                }
                thread(isDaemon = true) { serve(socket) }
            }
        }
    }

    private fun serve(socket: Socket): Unit = socket.use {
        try {
            val request = read(it.getInputStream()) ?: return
            seen.add(request)
            answer(request, it)
        } catch (_: java.io.IOException) {
            // The client went away, which some tests are about.
        }
    }

    private fun read(input: InputStream): Seen? {
        val (method, target) = line(input)?.split(' ') ?: return null
        val headers = generateSequence { line(input)?.ifEmpty { null } }
            .associate { it.substringBefore(':').lowercase() to it.substringAfter(':').trim() }
        val body = ByteArrayOutputStream()
        if (headers["transfer-encoding"] == "chunked") {
            while (true) {
                val size = checkNotNull(line(input)).toInt(16)
                repeat(size) { body.write(input.read()) }
                line(input)
                if (size == 0) break
            }
        } else {
            repeat(headers["content-length"]?.toInt() ?: 0) { body.write(input.read()) }
        }
        return Seen(method, target, headers, body.toString("UTF-8"))
    }

    private fun line(input: InputStream): String? {
        val out = StringBuilder()
        while (true) {
            val c = input.read()
            if (c < 0) return null
            if (c == '\n'.code) return out.toString().trimEnd('\r')
            out.append(c.toChar())
        }
    }

    override fun close() = server.close()
}

/** Writes an answer with a body and closes the connection. */
fun Socket.reply(status: Int, body: String = "", vararg headers: Pair<String, String>) {
    val bytes = body.toByteArray()
    val head = StringBuilder("HTTP/1.1 $status Status\r\nconnection: close\r\ncontent-length: ${bytes.size}\r\n")
    for ((name, value) in headers) head.append("$name: $value\r\n")
    getOutputStream().apply {
        write(head.append("\r\n").toString().toByteArray())
        write(bytes)
        flush()
    }
}
