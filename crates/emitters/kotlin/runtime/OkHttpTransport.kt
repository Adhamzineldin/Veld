package dev.veld.runtime

import java.io.InputStream
import java.util.concurrent.TimeUnit
import okhttp3.Dispatcher
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import okhttp3.ResponseBody
// #if ws
import okhttp3.WebSocket
import okhttp3.WebSocketListener
// #endif

/**
 * Sends requests with OkHttp. Pass the application's own [client] to share its
 * connections, certificates and interceptors; redirects and silent retries are off for these calls.
 */
public class OkHttpTransport @JvmOverloads constructor(
    client: OkHttpClient = OkHttpClient.Builder().dispatcher(Dispatcher(Workers.shared)).build(),
    // #if ws
) : Transport, WebSocketTransport {
    // #endif
    // #if no_ws
) : Transport {
    // #endif
    private val base = client.newBuilder()
        .followRedirects(false)
        .followSslRedirects(false)
        .retryOnConnectionFailure(false)
        .build()

    override fun execute(request: TransportRequest): TransportResponse {
        val client = base.newBuilder()
            .connectTimeout(request.timeoutMillis.coerceAtLeast(1), TimeUnit.MILLISECONDS)
            .readTimeout(if (request.streaming) 0 else request.timeoutMillis.coerceAtLeast(1), TimeUnit.MILLISECONDS)
            .writeTimeout(request.timeoutMillis.coerceAtLeast(1), TimeUnit.MILLISECONDS)
            .callTimeout(0, TimeUnit.MILLISECONDS)
            .build()
        // OkHttp insists on a body for these methods; an empty one is what "no body" means there.
        val body = request.body ?: if (request.method in BODY_REQUIRED) ByteArray(0) else null
        val builder = Request.Builder().url(request.url).method(request.method, body?.toRequestBody())
        for ((name, value) in request.headers) builder.header(name, value)
        val call = client.newCall(builder.build())
        val forget = request.onCancel(call::cancel)
        val response = try {
            call.execute()
        } catch (e: java.io.IOException) {
            forget()
            throw e
        }
        return TransportResponse(response.code, headers(response), stream(response.body), forget)
    }

    private fun headers(response: Response): Map<String, String> =
        response.headers.names().associate { name -> name.lowercase() to response.headers(name).joinToString(", ") }

    /** OkHttp 4 calls the body nullable, OkHttp 5 does not. */
    private fun stream(body: ResponseBody?): InputStream = body?.byteStream() ?: ByteArray(0).inputStream()

    // #if ws

    override fun connect(url: String, listener: SocketListener): SocketConnection {
        // The channel gives up a socket that does not open in time, so no other limit counts here.
        val client = base.newBuilder().connectTimeout(0, TimeUnit.MILLISECONDS).readTimeout(0, TimeUnit.MILLISECONDS).build()
        val relay = Relay(listener)
        val socket = client.newWebSocket(Request.Builder().url(url).build(), relay)
        return object : SocketConnection {
            override fun send(text: String): Boolean = socket.send(text)

            override fun close(code: Int, reason: String) {
                // Before the server has answered there is nobody to say goodbye to: `close` would wait.
                if (relay.isOpen) socket.close(code, reason) else socket.cancel()
            }
        }
    }

    private class Relay(private val listener: SocketListener) : WebSocketListener() {
        @Volatile
        var isOpen = false

        override fun onOpen(webSocket: WebSocket, response: Response) {
            isOpen = true
            listener.onOpen()
        }

        override fun onMessage(webSocket: WebSocket, text: String): Unit = listener.onText(text)

        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
            webSocket.close(NORMAL, null)
            listener.onClosed(code)
        }

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?): Unit = listener.onFailure(t)
    }
    // #endif

    private companion object {
        // #if ws
        const val NORMAL = 1000
        // #endif
        val BODY_REQUIRED = setOf("POST", "PUT", "PATCH")
    }
}
