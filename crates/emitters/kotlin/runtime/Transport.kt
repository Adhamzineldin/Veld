package dev.veld.runtime

import java.io.Closeable
import java.io.IOException
import java.io.InputStream
import java.lang.reflect.InvocationTargetException
import java.net.HttpURLConnection
import java.net.ProtocolException
import java.net.URI
import java.time.Duration
import java.util.concurrent.CancellationException
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ExecutionException
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SSLContext

/** One HTTP request, ready to send. */
public class TransportRequest internal constructor(
    public val method: String,
    public val url: String,
    public val headers: Map<String, String>,
    public val body: ByteArray?,
    /** The time to connect and, unless [streaming], to wait for data. */
    public val timeoutMillis: Long,
    /** Whether the body is a stream that stays open: there is no limit on the time between its bytes. */
    public val streaming: Boolean,
    /** Tells the transport to close the connection. */
    public val cancel: Cancel,
) {
    /** Runs [action] when the call is given up; the result removes it again. */
    public fun onCancel(action: () -> Unit): () -> Unit = cancel.onCancel(action)
}

/** The answer to a [TransportRequest]. Header names are in lower case; close it to free the connection. */
public class TransportResponse(
    public val status: Int,
    public val headers: Map<String, String>,
    public val body: InputStream,
    private val onClose: () -> Unit = {},
) : Closeable {
    override fun close() {
        try {
            body.close()
        } finally {
            onClose()
        }
    }
}

/**
 * Sends requests. An implementation blocks until the headers of the answer are there, follows no
 * redirect, never repeats a request by itself and reports a failure as an [IOException].
 */
public interface Transport {
    @Throws(IOException::class)
    public fun execute(request: TransportRequest): TransportResponse
}

/**
 * The transport of the platform: `HttpURLConnection`. On a JVM two things go through the HTTP client
 * of the JDK 11 instead, because `HttpURLConnection` cannot do them there: `PATCH`, which it
 * refuses, and streams, which it cannot close while they are idle. Android needs neither.
 */
public class UrlConnectionTransport @JvmOverloads constructor(
    /** The TLS settings, for a private certificate authority or a client certificate. */
    private val sslContext: SSLContext? = null,
) : Transport {
    private val jdk by lazy { JdkHttp.find(sslContext) }

    override fun execute(request: TransportRequest): TransportResponse {
        if (request.streaming) jdk?.let { return it.execute(request) }
        return try {
            send(request, buffered = false)
        } catch (e: ProtocolException) {
            // Raised before anything is sent: this HttpURLConnection does not know the method.
            val client = jdk ?: throw IOException("this platform cannot send ${request.method} requests", e)
            client.execute(request)
        }
    }

    private fun send(request: TransportRequest, buffered: Boolean): TransportResponse {
        val connection = open(request)
        val forget = request.onCancel(connection::disconnect)
        try {
            if (request.body != null) {
                connection.doOutput = true
                // Without a fixed length the JDK keeps the body and silently repeats a POST that failed.
                if (!buffered) connection.setFixedLengthStreamingMode(request.body.size)
                connection.outputStream.use { it.write(request.body) }
            }
            val status = connection.responseCode
            if (status < 100) throw IOException("the answer is not HTTP")
            val body = if (status >= 400) connection.errorStream else connection.inputStream
            if (status == 401 && body == null && request.body != null && !buffered) {
                // The JDK drops the body of a 401 it cannot answer by resending. The server refused the
                // request before it did anything, so asking once more, buffered, is safe.
                forget()
                return send(request, buffered = true)
            }
            return TransportResponse(status, headers(connection), body ?: ByteArray(0).inputStream(), forget)
        } catch (e: IOException) {
            forget()
            connection.disconnect()
            throw e
        }
    }

    private fun open(request: TransportRequest): HttpURLConnection {
        val connection = URI(request.url).toURL().openConnection() as HttpURLConnection
        if (sslContext != null && connection is HttpsURLConnection) connection.sslSocketFactory = sslContext.socketFactory
        connection.requestMethod = request.method
        connection.instanceFollowRedirects = false
        connection.useCaches = false
        val millis = request.timeoutMillis.coerceIn(1, Int.MAX_VALUE.toLong()).toInt()
        connection.connectTimeout = millis
        connection.readTimeout = if (request.streaming) 0 else millis
        for ((name, value) in request.headers) connection.setRequestProperty(name, value)
        return connection
    }

    private fun headers(connection: HttpURLConnection): Map<String, String> {
        val out = LinkedHashMap<String, String>()
        // The status line has the key null.
        for ((name: String?, values) in connection.headerFields) {
            if (name != null) out[name.lowercase()] = values.joinToString(", ")
        }
        return out
    }
}

/** `java.net.http`, called by reflection: Android does not have it, and must not see its name. */
private class JdkHttp private constructor(private val sslContext: SSLContext?) {
    private val client = type("HttpClient").getMethod("newBuilder").invoke(null).let { builder ->
        val api = type("HttpClient\$Builder")
        val version = type("HttpClient\$Version")
        api.getMethod("version", version).invoke(builder, constant(version, "HTTP_1_1"))
        val redirect = type("HttpClient\$Redirect")
        api.getMethod("followRedirects", redirect).invoke(builder, constant(redirect, "NEVER"))
        if (sslContext != null) api.getMethod("sslContext", SSLContext::class.java).invoke(builder, sslContext)
        api.getMethod("build").invoke(builder)
    }

    fun execute(request: TransportRequest): TransportResponse = try {
        exchange(request)
    } catch (e: InvocationTargetException) {
        throw IOException("the request could not be sent", e.cause)
    }

    private fun exchange(request: TransportRequest): TransportResponse {
        val handler = type("HttpResponse\$BodyHandlers").getMethod("ofInputStream").invoke(null)
        val sent = type("HttpClient")
            .getMethod("sendAsync", type("HttpRequest"), type("HttpResponse\$BodyHandler"))
            .invoke(client, build(request), handler) as CompletableFuture<*>
        // Java 16 gives the request up with its future. Before, the answer still comes: close it then.
        val pending = sent.thenApply { it }
        val giveUp = {
            sent.whenComplete { late, _ -> if (late != null) body(late).close() }
            pending.cancel(true)
            Unit
        }
        val forget = request.onCancel(giveUp)
        val response = try {
            pending.get()
        } catch (e: ExecutionException) {
            throw e.cause as? IOException ?: IOException("the request failed", e.cause)
        } catch (e: CancellationException) {
            throw IOException("the request was cancelled", e)
        } catch (e: InterruptedException) {
            giveUp()
            throw e
        } finally {
            forget()
        }
        val api = type("HttpResponse")
        val body = body(response)
        return TransportResponse(
            status = api.getMethod("statusCode").invoke(response) as Int,
            headers = headers(api.getMethod("headers").invoke(response)),
            body = body,
            onClose = request.onCancel(body::close),
        )
    }

    private fun body(response: Any): InputStream = type("HttpResponse").getMethod("body").invoke(response) as InputStream

    private fun build(request: TransportRequest): Any {
        val api = type("HttpRequest\$Builder")
        val publishers = type("HttpRequest\$BodyPublishers")
        val publisher = if (request.body == null) {
            publishers.getMethod("noBody").invoke(null)
        } else {
            publishers.getMethod("ofByteArray", ByteArray::class.java).invoke(null, request.body)
        }
        val builder = type("HttpRequest").getMethod("newBuilder", URI::class.java).invoke(null, URI.create(request.url))
        api.getMethod("method", String::class.java, type("HttpRequest\$BodyPublisher"))
            .invoke(builder, request.method, publisher)
        api.getMethod("timeout", Duration::class.java)
            .invoke(builder, Duration.ofMillis(request.timeoutMillis.coerceAtLeast(1)))
        val setHeader = api.getMethod("setHeader", String::class.java, String::class.java)
        for ((name, value) in request.headers) setHeader.invoke(builder, name, value)
        return api.getMethod("build").invoke(builder)
    }

    private fun headers(headers: Any): Map<String, String> {
        val map = type("HttpHeaders").getMethod("map").invoke(headers) as Map<*, *>
        return map.entries.associate { (name, values) ->
            name.toString().lowercase() to (values as List<*>).joinToString(", ")
        }
    }

    companion object {
        private fun type(name: String): Class<*> = Class.forName("java.net.http.$name")

        private fun constant(type: Class<*>, name: String): Any? =
            type.enumConstants.first { (it as Enum<*>).name == name }

        /** The client, or `null` on a platform without `java.net.http`. */
        fun find(sslContext: SSLContext?): JdkHttp? = try {
            JdkHttp(sslContext)
        } catch (_: ClassNotFoundException) {
            null
        } catch (_: InvocationTargetException) {
            null
        }
    }
}
