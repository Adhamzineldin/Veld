# Mobile clients: Kotlin and Swift

A contract gives an Android app and an iOS app the same typed client, the same errors and the same rules as every other caller. Both are clients only: `emitter = "kotlin"` and `emitter = "swift"` have no server role.

What each one can do is the table of [`spec/targets/mobile.md`](../../spec/targets/mobile.md). How it looks in the language is [`kotlin.md`](../../spec/targets/kotlin.md) and [`swift.md`](../../spec/targets/swift.md).

**What has been tested.** The Kotlin client runs on a JVM, from Java 8 with Kotlin 2.0 to Java 21 with Kotlin 2.5, and in Android emulators with Android 8.0 (API 26) and Android 15 (API 35), without an app around it. It has not been run on a real phone. CI builds the Swift client and runs it on macOS and Linux, from Swift 5.9; it has also been run on Windows, for development only. CI also builds it for iOS 15 and runs it in the iOS simulator, without an app around it. It has not been run on a real iPhone, nor on iOS 15 itself: the simulator has the iOS of the CI machine.

## Set it up

```toml
# apps/android/veld.toml
[app]
name = "android"
uses = ["orders", "iam"]        # the services the app calls; all when absent

[client]
emitter = "kotlin"
framework = "okhttp"            # only for WebSockets, or when the app uses OkHttp already

[client.options]
package = "com.example.shop"    # default: dev.veld.generated.<service package>
```

```toml
# apps/ios/veld.toml
[app]
name = "ios"

[client]
emitter = "swift"

[client.options]
module = "ShopAPI"              # default: VeldGenerated
```

`veld init --client kotlin:okhttp --client swift` writes both for a new project.

- **Kotlin** goes to `src/main/kotlin`, which Gradle compiles already. It needs the standard library and nothing else, on Android from API 26; below that, turn on core library desugaring. The app needs the permission `android.permission.INTERNET`.
- **Swift** goes to `generated`, a Swift package. Add the folder in Xcode with *File > Add Package Dependencies > Add Local*. It needs iOS 15 or macOS 12.

## Call an endpoint

```kotlin
val orders = OrdersClient(ClientOptions(baseUrl = "https://api.example.com", bearer = { session.token }))

try {
    val order = orders.createOrder(CreateOrderRequest(body))   // suspend, safe on the main thread
} catch (e: OutOfStock) {
    show("${e.data.sku} is sold out")
} catch (e: VeldTransportError) {
    showOffline()
}
```

```swift
let orders = OrdersClient(ClientOptions(baseURL: "https://api.example.com", bearer: { session.token }))

do {
    let order = try await orders.createOrder(.init(body: body))
} catch let e as OutOfStock {
    show("\(e.data.sku) is sold out")
} catch is VeldTransportError {
    showOffline()
}
```

A declared error is its own type. Any other answer that is not a success is `VeldHttpError`; no answer, or one that breaks the contract, is `VeldTransportError`. A request that breaks the contract fails before anything is sent.

A Swift task that is cancelled cancels its call. Kotlin's standard library has no job, so pass a handle: `CallOptions(cancel = cancel)`, then `cancel.cancel()`. The generated `README.md` has a function that does it for a coroutine, and complete examples with the endpoints of your contract.

## Rules without a network

The rules of the contract run on the device, so a form can say what is wrong while it is being filled in, with the message the server would send.

| | Kotlin | Swift |
|---|---|---|
| broken rules of a value | `Booking.check(value)` | `value.check()` |
| of an unfinished form | `Booking.checkDraft(json)` | `Booking.Draft(...).check()` |
| derived fields | `Cart.derive(value)` | `draft.derive()` |
| legal next states | `status.nextStates()`, `status.canTransition(to)` | `status.nextStates`, `status.canTransition(to:)` |
| may this user do it? | `BookingsClient.canPayBooking(booking, user)` | `BookingsClient.canPayBooking(...)` |

The server decides in the end: it checks every request again. When its rules are not the ones the app was built with, the client notices from the `Veld-Rules` header, stops refusing requests on its own and tells `onContractMismatch`. That is the moment to ask for an update of the app.

`require` rules read data that only the server has, so `can...` does not answer them.

## Streams

Server-Sent Events work in both without a library. WebSockets work in Swift, and in Kotlin with `framework = "okhttp"`, because the platform library of Android has none; without it a `ws` endpoint is `E0801`. Add OkHttp 4 or 5 to the app: `implementation("com.squareup.okhttp3:okhttp:5.5.1")`. Neither connects again by itself unless you pass a `Reconnect`. Leaving the loop, `close()` and every error close the connection.
