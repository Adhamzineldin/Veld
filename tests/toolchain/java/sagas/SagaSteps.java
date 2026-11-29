package veldtest;

import com.sun.net.httpserver.HttpServer;
import gen.b.runtime.ClientOptions;
import gen.b.runtime.Json;
import gen.b.runtime.MemorySagaStore;
import gen.b.runtime.SagaHooks;
import gen.b.runtime.SagaState;
import gen.b.runtime.VeldHandler;
import gen.b.runtime.VeldRequest;
import gen.b.runtime.VeldResponse;
import gen.b.runtimeconfig.GenBClients;
import gen.b.runtimeconfig.GenBRuntime;
import gen.b.shop.server.ShopHooks;
import gen.s.runtime.MemoryIdempotencyStore;
import gen.s.runtime.RequestContext;
import gen.s.shop.server.ChargeRequest;
import gen.s.shop.server.ConfirmRequest;
import gen.s.shop.server.HoldRequest;
import gen.s.shop.server.PaymentsHandler;
import gen.s.shop.server.PaymentsHooks;
import gen.s.shop.server.PaymentsService;
import gen.s.shop.server.RefundRequest;
import gen.s.shop.server.ReleaseRequest;
import gen.s.shop.server.RoomsHandler;
import gen.s.shop.server.RoomsHooks;
import gen.s.shop.server.RoomsService;
import gen.s.shop.shop.Booking;
import gen.s.shop.shop.Charge;
import gen.s.shop.shop.Hold;
import gen.s.shop.shop.PaymentDeclined;
import gen.s.shop.shop.RoomFull;
import gen.s.prelude.NotFound;
import java.io.IOException;
import java.net.InetSocketAddress;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.concurrent.CountDownLatch;

/**
 * The two services a saga calls, served for real (spec/platform.md section 18): {@code Rooms} and
 * {@code Payments} of tests/toolchain/contract/sagas/shop.veld from the generated server in {@code
 * gen.s}, over HTTP on one port, with a ledger of what they did. Each effect is counted once per
 * idempotency key, because the generated handler of an {@code @idempotent} endpoint answers a key it
 * has seen from its store; a test reads the ledger to see that an effect is present once or undone
 * once. The {@code Shop} server and its orchestrator are {@code gen.b}.
 */
final class SagaSteps {
  private SagaSteps() {}

  /** One request a step service received. */
  record Seen(String op, String key, String authorization) {}

  /** What the step services did, and what they are told to refuse. */
  static final class Ledger {
    final List<Seen> seen = Collections.synchronizedList(new ArrayList<>());
    /** Effects: the keys under which each took place. */
    final List<String> holds = Collections.synchronizedList(new ArrayList<>());

    final List<String> releases = Collections.synchronizedList(new ArrayList<>());
    final List<String> charges = Collections.synchronizedList(new ArrayList<>());
    final List<String> refunds = Collections.synchronizedList(new ArrayList<>());
    final List<String> confirms = Collections.synchronizedList(new ArrayList<>());
    volatile boolean failHold;
    volatile boolean failCharge;
    volatile boolean failConfirm;
    volatile boolean failRefund;
    /** Counted down when a {@code hold} call arrives. */
    volatile CountDownLatch entered = new CountDownLatch(1);
    /** Held until counted down: a call that must still be running when another request arrives. */
    volatile CountDownLatch gate;

    /** Rooms held and not released. */
    int openRooms() {
      return holds.size() - releases.size();
    }

    /** Charges not refunded. */
    int openCharged() {
      return charges.size() - refunds.size();
    }

    List<String> ops() {
      List<String> out = new ArrayList<>();
      synchronized (seen) {
        seen.forEach(s -> out.add(s.op()));
      }
      return out;
    }
  }

  private static String note(Ledger ledger, String op, RequestContext ctx) {
    String key = ctx.header("idempotency-key");
    ledger.seen.add(new Seen(op, key == null ? "" : key, ctx.header("authorization")));
    return key == null ? "" : key;
  }

  private static final class Rooms implements RoomsService {
    private final Ledger ledger;

    Rooms(Ledger ledger) {
      this.ledger = ledger;
    }

    @Override
    public Hold hold(HoldRequest request, RequestContext ctx) throws Exception {
      String key = note(ledger, "hold", ctx);
      ledger.entered.countDown();
      CountDownLatch gate = ledger.gate;
      if (gate != null) {
        gate.await();
      }
      if (ledger.failHold) {
        throw new RoomFull(new RoomFull.Data(0));
      }
      ledger.holds.add(key);
      return new Hold("h-" + ledger.holds.size(), "b-" + ledger.holds.size());
    }

    @Override
    public void release(ReleaseRequest request, RequestContext ctx) {
      ledger.releases.add(note(ledger, "release", ctx));
    }
  }

  private static final class Payments implements PaymentsService {
    private final Ledger ledger;

    Payments(Ledger ledger) {
      this.ledger = ledger;
    }

    @Override
    public Charge charge(ChargeRequest request, RequestContext ctx) {
      String key = note(ledger, "charge", ctx);
      if (ledger.failCharge) {
        throw new PaymentDeclined(new PaymentDeclined.Data("funds"));
      }
      ledger.charges.add(key);
      return new Charge("c-" + ledger.charges.size());
    }

    @Override
    public void refund(RefundRequest request, RequestContext ctx) {
      String key = note(ledger, "refund", ctx);
      if (ledger.failRefund) {
        throw new NotFound(new NotFound.Data(null));
      }
      ledger.refunds.add(key);
    }

    @Override
    public Booking confirm(ConfirmRequest request, RequestContext ctx) {
      String key = note(ledger, "confirm", ctx);
      if (ledger.failConfirm) {
        throw new NotFound(new NotFound.Data(null));
      }
      ledger.confirms.add(key);
      return new Booking(request.id());
    }
  }

  /** A running server of the step services. */
  static final class Running implements AutoCloseable {
    final HttpServer server;
    final String url;

    Running(HttpServer server) {
      this.server = server;
      this.url = "http://127.0.0.1:" + server.getAddress().getPort();
    }

    @Override
    public void close() {
      server.stop(0);
    }
  }

  /** Serves both step services on one port. The handlers are the production ones, with a memory store for their keys. */
  static Running serve(Ledger ledger) throws IOException {
    gen.s.runtime.VeldHandler rooms = RoomsHandler.create(new Rooms(ledger), new RoomsHooks(new MemoryIdempotencyStore()));
    gen.s.runtime.VeldHandler payments =
        PaymentsHandler.create(new Payments(ledger), new PaymentsHooks(new MemoryIdempotencyStore()));
    gen.s.runtime.VeldHandler both = request -> {
      Optional<gen.s.runtime.VeldResponse> answer = rooms.handle(request);
      return answer.isPresent() ? answer : payments.handle(request);
    };
    return new Running(gen.s.adapters.JdkHttpServerAdapter.listen(both, new InetSocketAddress("127.0.0.1", 0)));
  }

  /** What the orchestrator is given: the clients of the step services, with its own credentials. */
  static GenBClients orchestratorClients(String url) {
    ClientOptions options = ClientOptions.builder().headers(Map.of("Authorization", "Bearer orchestrator")).build();
    return GenBClients.create(GenBRuntime.builder().shopUrl(url).build(), options);
  }

  /** The runtime config of the {@code Shop} handler: its clients are the ones the orchestrator is given, so the address is never used. */
  static GenBRuntime runtime() {
    return GenBRuntime.builder().shopUrl("http://127.0.0.1:1").build();
  }

  /** The hooks of the {@code Shop} handler: the callers are {@code alice} and {@code bob}, whose token is their name. */
  static ShopHooks shopHooks(SagaHooks<GenBClients> sagas) {
    return new ShopHooks((token, ctx) -> token, (principal, ctx) -> String.valueOf(principal), sagas);
  }

  /** The hooks of the orchestrator over the memory store, with the stuck sagas it reports. */
  static SagaHooks<GenBClients> sagaHooks(
      gen.b.runtime.SagaStore store, String url, List<SagaState> stuck) {
    return new SagaHooks<GenBClients>(store, orchestratorClients(url), stuck::add, null);
  }

  static MemorySagaStore memory() {
    return new MemorySagaStore();
  }

  /** {@code POST /shop/book} through the handler, as {@code token}, with the key. */
  static VeldResponse book(VeldHandler handler, String token, String key, String roomId, int amount) {
    Map<String, List<String>> headers = new HashMap<>();
    headers.put("content-type", List.of("application/json"));
    if (token != null) {
      headers.put("authorization", List.of("Bearer " + token));
    }
    if (key != null) {
      headers.put("idempotency-key", List.of(key));
    }
    String body = Json.object()
        .put("roomId", Json.of(roomId))
        .put("amount", Json.of((long) amount))
        .build()
        .write();
    return handler.handle(new VeldRequest("POST", "/shop/book", null, headers, body, null))
        .orElseThrow(() -> new AssertionError("no route"));
  }
}
