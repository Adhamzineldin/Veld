package veldtest;

import com.sun.net.httpserver.HttpServer;
import gen.b.runtime.Json;
import gen.b.runtime.MemorySagaStore;
import gen.b.runtime.SagaState;
import gen.b.runtime.Sagas;
import gen.b.runtime.VeldHandler;
import gen.b.runtime.VeldRequest;
import gen.b.runtime.VeldResponse;
import gen.b.shop.server.ShopHandler;
import gen.b.shop.server.ShopService;
import java.net.InetSocketAddress;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;
import java.util.regex.Pattern;

/**
 * A saga over real requests (spec/platform.md sections 17 and 18): the generated {@code Shop} server
 * ({@code gen.b}) and its orchestrator with the memory store, and the generated {@code Rooms} and
 * {@code Payments} ({@code gen.s}) served for real ({@link SagaSteps}); the orchestrator calls them
 * through the generated clients over HTTP. Covered: a saga that completes; one that fails at each step
 * and is compensated in reverse order; a compensation that is refused ends {@code STUCK} and calls the
 * hook; the same key again replays, {@code SagaFailed} included; another body with the key is {@code
 * 409}; a saga that still runs is {@code 409}; the keys of two callers do not meet; a missing key is
 * {@code 422}; the step services see the keys of 18.1 and the credentials of the orchestrator, never
 * the caller's; the generated client ({@code gen.c}) calls the saga like any {@code post}. Prints
 * {@code OK}.
 */
public final class SagaHttp {
  private SagaHttp() {}

  private static final String OTHER = "this idempotency key was used with other parameters";
  private static final String RUNNING = "a request with this idempotency key is still running";

  private static void check(boolean ok, String what) {
    if (!ok) {
      throw new AssertionError(what);
    }
  }

  private static void equal(Object expected, Object actual, String what) {
    if (!expected.equals(actual)) {
      throw new AssertionError(what + ": expected " + expected + ", found " + actual);
    }
  }

  /** What one answer says. */
  private record Out(int status, String type, Json data, boolean replay) {}

  private static Out out(VeldResponse res) {
    Json body = res.body() == null ? null : Json.parse(res.body());
    boolean problem = "application/problem+json".equals(res.headers().get("content-type"));
    return new Out(
        res.status(),
        problem ? body.asObject().get("title").asString() : null,
        problem ? body.asObject().get("data") : body,
        "true".equals(res.headers().get("veld-idempotent-replay")));
  }

  private static String data(Json json) {
    return json == null ? "null" : json.canonical();
  }

  /** The steps, the orchestrator and the {@code Shop} handler over one memory store. */
  private static final class Rig implements AutoCloseable {
    final SagaSteps.Ledger ledger = new SagaSteps.Ledger();
    final SagaSteps.Running steps;
    final MemorySagaStore store = new MemorySagaStore();
    final List<SagaState> stuck = new java.util.concurrent.CopyOnWriteArrayList<>();
    final VeldHandler handler;

    Rig() throws Exception {
      this.steps = SagaSteps.serve(ledger);
      this.handler = ShopHandler.create(
          new ShopService() {}, SagaSteps.shopHooks(SagaSteps.sagaHooks(store, steps.url, stuck)), SagaSteps.runtime());
    }

    VeldResponse book(String token, String key) {
      return SagaSteps.book(handler, token, key, "r-1", 100);
    }

    @Override
    public void close() {
      steps.close();
    }
  }

  private static void completes() throws Exception {
    try (Rig r = new Rig()) {
      Out out = out(r.book("alice", "k-1"));
      equal(201, out.status(), "status");
      equal("{\"id\":\"b-1\"}", data(out.data()), "the answer is the last value");
      equal(List.of(1, 1, 1), List.of(r.ledger.holds.size(), r.ledger.charges.size(), r.ledger.confirms.size()), "effects");
      // The id of the saga is the key in the scope of the caller: 16 hex characters of the digest, a dot, the key.
      equal(0, r.store.unfinished(10).size(), "nothing is left unfinished");
      String id = Sagas.sagaId("alice", "k-1");
      SagaState state = r.store.load(id);
      check(state != null, "the saga is in the store");
      equal(SagaState.Status.COMPLETED, state.status, "state");
      equal("alice", state.scope, "scope");
      check(Pattern.matches("[0-9a-f]{16}\\.k-1", state.id), "the id is " + state.id);
      // The step services saw the keys of section 18.1 and the credentials of the orchestrator.
      equal(List.of("hold", "charge", "confirm"), r.ledger.ops(), "calls in order");
      equal(List.of(id + ".hold", id + ".charge", id + ".confirm"), keys(r), "keys");
      check(
          r.ledger.seen.stream().allMatch(s -> "Bearer orchestrator".equals(s.authorization())),
          "never the caller's credentials");
    }
  }

  private static List<String> keys(Rig r) {
    List<String> out = new ArrayList<>();
    synchronized (r.ledger.seen) {
      r.ledger.seen.forEach(s -> out.add(s.key()));
    }
    return out;
  }

  private static void failsAtEachStep() throws Exception {
    // The first step is refused with an error the saga declares: it is answered as it was, nothing is undone.
    try (Rig r = new Rig()) {
      r.ledger.failHold = true;
      Out out = out(r.book("alice", "k-1"));
      equal(List.of(409, "RoomFull", "{\"capacity\":0}"), List.of(out.status(), out.type(), data(out.data())), "hold refused");
      equal(List.of("hold"), r.ledger.ops(), "calls");
    }
    // The second: the room is released, and the answer is the declared error of the step.
    try (Rig r = new Rig()) {
      r.ledger.failCharge = true;
      Out out = out(r.book("alice", "k-1"));
      equal(
          List.of(402, "PaymentDeclined", "{\"reason\":\"funds\"}"),
          List.of(out.status(), out.type(), data(out.data())),
          "charge refused");
      equal(List.of("hold", "charge", "release"), r.ledger.ops(), "calls");
      equal(0, r.ledger.openRooms() + r.ledger.openCharged(), "nothing is left open");
      check(keys(r).get(2).endsWith(".hold.undo"), "the key of an undo ends with .undo");
    }
    // The last: an error the saga does not declare is 502 SagaFailed, and both steps are undone in reverse order.
    try (Rig r = new Rig()) {
      r.ledger.failConfirm = true;
      Out out = out(r.book("alice", "k-1"));
      equal(
          List.of(502, "SagaFailed", "{\"compensated\":true,\"step\":\"confirm\"}"),
          List.of(out.status(), out.type(), data(out.data())),
          "confirm refused");
      equal(List.of("hold", "charge", "confirm", "refund", "release"), r.ledger.ops(), "calls");
      equal(0, r.ledger.openRooms() + r.ledger.openCharged(), "nothing is left open");
    }
  }

  private static void stuckCompensation() throws Exception {
    try (Rig r = new Rig()) {
      r.ledger.failConfirm = true;
      r.ledger.failRefund = true;
      Out out = out(r.book("alice", "k-1"));
      equal(
          List.of(502, "SagaFailed", "{\"compensated\":false,\"step\":\"confirm\"}"),
          List.of(out.status(), out.type(), data(out.data())),
          "stuck");
      equal(1, r.stuck.size(), "onSagaStuck is called once");
      equal(SagaState.Status.STUCK, r.stuck.get(0).status, "the hook gets the stuck state");
      SagaState state = r.store.load(Sagas.sagaId("alice", "k-1"));
      equal(SagaState.Status.STUCK, state.status, "the state stays in the store");
      // The room is not released: the saga stops where the compensation failed.
      equal(List.of(1, 1), List.of(r.ledger.openRooms(), r.ledger.openCharged()), "what is left open");
      // Again: the saved answer, SagaFailed included, with the replay header.
      Out again = out(r.book("alice", "k-1"));
      equal(
          List.of(502, "SagaFailed", "{\"compensated\":false,\"step\":\"confirm\"}", true),
          List.of(again.status(), again.type(), data(again.data()), again.replay()),
          "replayed");
      equal(1, r.stuck.size(), "the hook is not called again");
    }
  }

  private static void keysBehave() throws Exception {
    try (Rig r = new Rig()) {
      Out first = out(r.book("alice", "k-1"));
      check(!first.replay(), "the first answer is no replay");
      int calls = r.ledger.seen.size();
      // The same key and body: the answer again, no call.
      Out again = out(r.book("alice", "k-1"));
      equal(List.of(201, data(first.data()), true), List.of(again.status(), data(again.data()), again.replay()), "replay");
      equal(calls, r.ledger.seen.size(), "no call for a replay");
      // The same key and another body: 409 Conflict with the message of 11.10.
      Out other = out(SagaSteps.book(r.handler, "alice", "k-1", "r-2", 100));
      equal(
          List.of(409, "Conflict", "{\"message\":\"" + OTHER + "\"}"),
          List.of(other.status(), other.type(), data(other.data())),
          "other parameters");
      // Another caller with the same key starts a saga of its own.
      Out bob = out(r.book("bob", "k-1"));
      equal(List.of(201, false), List.of(bob.status(), bob.replay()), "another caller");
      equal(calls * 2, r.ledger.seen.size(), "the saga of bob made its calls");
      // No key, no saga: 422.
      equal(422, out(r.book("alice", null)).status(), "no key");
      // No credentials: 401, and the store is not touched.
      VeldResponse anonymous = r.handler
          .handle(new VeldRequest(
              "POST",
              "/shop/book",
              null,
              Map.of("idempotency-key", List.of("k-9"), "content-type", List.of("application/json")),
              "{\"roomId\":\"r-1\",\"amount\":100}",
              null))
          .orElseThrow();
      equal(401, anonymous.status(), "anonymous");
      check(r.store.load("k-9") == null, "the store is not touched");
    }
  }

  private static void stillRunning() throws Exception {
    try (Rig r = new Rig()) {
      java.util.concurrent.CountDownLatch gate = new java.util.concurrent.CountDownLatch(1);
      r.ledger.gate = gate;
      CompletableFuture<VeldResponse> running = CompletableFuture.supplyAsync(() -> r.book("alice", "k-1"));
      check(r.ledger.entered.await(10, TimeUnit.SECONDS), "the first request reached the step service");
      Out conflict = out(r.book("alice", "k-1"));
      equal(
          List.of(409, "Conflict", "{\"message\":\"" + RUNNING + "\"}"),
          List.of(conflict.status(), conflict.type(), data(conflict.data())),
          "still running");
      gate.countDown();
      equal(201, out(running.get(20, TimeUnit.SECONDS)).status(), "the first request ends");
    }
  }

  private static void throughTheClient() throws Exception {
    try (Rig r = new Rig()) {
      HttpServer server = gen.b.adapters.JdkHttpServerAdapter.listen(r.handler, new InetSocketAddress("127.0.0.1", 0));
      try {
        String url = "http://127.0.0.1:" + server.getAddress().getPort();
        gen.c.shop.client.ShopClient client = new gen.c.shop.client.ShopClient(
            gen.c.runtime.ClientOptions.builder().baseUrl(url).bearer(() -> "alice").build());
        // To a client the saga is an ordinary post with a required key.
        gen.c.shop.shop.Booking booked =
            client.book(new gen.c.shop.client.BookRequest(new gen.c.shop.shop.Order("r-1", 100), "k-client"));
        equal("b-1", booked.id(), "booked");
        gen.c.shop.shop.Booking again =
            client.book(new gen.c.shop.client.BookRequest(new gen.c.shop.shop.Order("r-1", 100), "k-client"));
        equal("b-1", again.id(), "booked again");
        equal(1, r.ledger.holds.size(), "one hold");
        r.ledger.failCharge = true;
        try {
          client.book(new gen.c.shop.client.BookRequest(new gen.c.shop.shop.Order("r-1", 100), "k-declined"));
          throw new AssertionError("the declined payment must be an error");
        } catch (RuntimeException e) {
          check(gen.c.shop.shop.PaymentDeclined.matches(e), "a declared PaymentDeclined, not " + e);
        }
      } finally {
        server.stop(0);
      }
    }
  }

  public static void main(String[] args) throws Exception {
    completes();
    failsAtEachStep();
    stuckCompensation();
    keysBehave();
    stillRunning();
    throughTheClient();
    System.out.println("OK");
  }
}
