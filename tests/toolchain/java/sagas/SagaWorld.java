package veldtest;

import gen.b.checkout.server.CheckoutHandler;
import gen.b.checkout.server.CheckoutHooks;
import gen.b.checkout.server.CheckoutSagas;
import gen.b.checkout.server.CheckoutService;
import gen.b.runtime.ClientOptions;
import gen.b.runtime.Json;
import gen.b.runtime.MemorySagaStore;
import gen.b.runtime.SagaHooks;
import gen.b.runtime.SagaOptions;
import gen.b.runtime.SagaPlan;
import gen.b.runtime.SagaState;
import gen.b.runtime.SagaStore;
import gen.b.runtime.SagaTimeout;
import gen.b.runtime.VeldHandler;
import gen.b.runtime.VeldRequest;
import gen.b.runtime.VeldResponse;
import gen.b.runtimeconfig.GenBClients;
import gen.b.runtimeconfig.GenBRuntime;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.net.Authenticator;
import java.net.CookieHandler;
import java.net.ProxySelector;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpHeaders;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.time.Duration;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.Executor;
import java.util.concurrent.Flow;
import java.util.concurrent.TimeUnit;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLParameters;

/**
 * The world a generated orchestrator is run in for the script cases of the sagas
 * (tests/rules/sagas/orchestrator.json, and the saga examples as the reference runs them): a clock
 * that moves only when the orchestrator waits or a scripted answer takes time, a sleeper that does
 * not wait, the real generated clients over an {@link HttpClient} that answers by the script, and a
 * store that can kill the "process" after the n-th save or the n-th call. A kill is an {@link Error}
 * that unwinds the orchestrator (nothing in the runtime catches an {@code Error}): the save or the
 * call never returns normally. The "restart" is a second store object over the same data and a call
 * of {@code CheckoutSagas.resume}.
 *
 * <p>Expects {@code gen.b} generated from a contract with the services {@code Rooms}, {@code
 * Payments}, {@code Bookings} and {@code Checkout} with the sagas {@code checkout}, {@code review},
 * {@code quick} and {@code split} of tests/rules/sagas/checkout.veld ({@code HoldRequest} and {@code
 * ChargeRequest} renamed), with the target option {@code sagas = "experimental"}.
 */
final class SagaWorld {

  /** The process dies. */
  static final class Crash extends Error {
    private static final long serialVersionUID = 1L;

    Crash() {
      super("the process was stopped", null, false, false);
    }
  }

  /** One call of a step or of an undo, as the world saw it. */
  record Call(
      int n, String phase, String step, String service, String endpoint, String key, int attempt, Json args, long atMs) {
    Json toJson() {
      return Json.object()
          .put("n", Json.of((long) n))
          .put("phase", Json.of(phase))
          .put("step", Json.of(step))
          .put("service", Json.of(service))
          .put("endpoint", Json.of(endpoint))
          .put("key", Json.of(key))
          .put("attempt", Json.of((long) attempt))
          .put("args", args)
          .put("at_ms", Json.of(atMs))
          .build();
    }
  }

  /** What a run came to. */
  record Outcome(SagaWorld world, VeldResponse response, SagaState state) {}

  private static final GenBRuntime RUNTIME = GenBRuntime.builder().checkoutUrl("http://checkout.test").build();

  final Json.Obj c;
  final long startMs;
  volatile long now;
  final List<Call> calls = new ArrayList<>();
  final List<String> saveStatuses = new ArrayList<>();
  final List<String> compensated = new ArrayList<>();
  final List<SagaState> stuck = new ArrayList<>();
  int restarts;
  int saves;
  /** The most the call that is being made may take: the end of its window, as the orchestrator says. */
  long limitMs = Long.MAX_VALUE;
  /** The last state that was saved. */
  SagaState last;
  final MemorySagaStore mem;
  final SagaOptions options;
  final GenBClients clients;
  private final Map<String, Integer> attempts = new HashMap<>();
  private final List<Json.Obj> stopsSave = new ArrayList<>();
  private final List<Json.Obj> stopsCall = new ArrayList<>();
  private View view;
  private long down;
  volatile boolean crashed;

  SagaWorld(Json.Obj c) {
    this.c = c;
    this.startMs = c.get("start_ms") instanceof Json.Num n ? (long) n.value() : 0L;
    this.now = startMs;
    this.mem = new MemorySagaStore(() -> this.now);
    Json script = c.get("script");
    if (script instanceof Json.Obj s && s.get("stops") instanceof Json.Arr stops) {
      for (Json stop : stops.items()) {
        Json.Obj o = stop.asObject();
        (o.has("after_save") ? stopsSave : stopsCall).add(o);
      }
    }
    this.options = SagaOptions.defaults()
        .withClock(() -> this.now)
        .withSleeper(ms -> this.now += ms)
        .withLimit((ms, call) -> {
          this.limitMs = ms;
          return call.call();
        })
        .withLeaseMs(1000);
    this.clients = GenBClients.create(RUNTIME, ClientOptions.builder().httpClient(new Fake()).build());
    this.view = new View();
  }

  static String str(Json json) {
    return json instanceof Json.Str s ? s.value() : null;
  }

  static long num(Json json, long otherwise) {
    return json instanceof Json.Num n ? (long) n.value() : otherwise;
  }

  /** The hooks of the handler: the store of a process, the clients of the world, the hook of a stuck saga. */
  CheckoutHooks hooks(SagaStore store) {
    return new CheckoutHooks(new SagaHooks<GenBClients>(store, clients, stuck::add, options));
  }

  CheckoutHooks currentHooks() {
    return hooks(view);
  }

  /** The store of one "process": the data is the world's, the identity is this object's. */
  final class View implements SagaStore {
    @Override
    public Created create(SagaState state) throws Exception {
      if (c.get("script") instanceof Json.Obj s && s.get("existing") instanceof Json.Obj e && last == null && saves == 0) {
        seed(e, state);
      }
      Created made = mem.create(state);
      if (made == Created.CREATED) {
        saved(state);
      }
      return made;
    }

    @Override
    public void save(SagaState state) throws Exception {
      mem.save(state);
      saved(state);
    }

    @Override
    public SagaState load(String id) throws Exception {
      return mem.load(id);
    }

    @Override
    public List<SagaState> unfinished(int limit) throws Exception {
      return mem.unfinished(limit);
    }

    @Override
    public boolean claim(String id, String owner, long untilMs) throws Exception {
      return SagaWorld.this.claim(id, owner, untilMs);
    }
  }

  /**
   * The claims of the process that is alive: a process that dies takes its claims with it (they
   * lapse), so a restart forgets them without moving the clock.
   */
  private final Map<String, Claim> claims = new HashMap<>();

  private record Claim(String owner, long until) {}

  /** {@code claim} of the store: one orchestrator holds a saga until its lease ends, the same one renews it. */
  private synchronized boolean claim(String id, String owner, long untilMs) {
    Claim held = claims.get(id);
    if (held != null && !held.owner().equals(owner) && held.until() > now) {
      return false;
    }
    claims.put(id, new Claim(owner, untilMs));
    return true;
  }

  /** A saga with the id of the case already in the store: the fingerprint {@code $same} is the one of the request. */
  private void seed(Json.Obj e, SagaState request) throws Exception {
    SagaState existing = new SagaState();
    existing.id = request.id;
    existing.operation = request.operation;
    existing.scope = request.scope;
    String fingerprint = str(e.get("fingerprint"));
    existing.fingerprint = "$same".equals(fingerprint) ? request.fingerprint : fingerprint;
    existing.status = status(str(e.get("status")));
    existing.deadline = 0L;
    if (e.get("answer") instanceof Json.Obj a) {
      Json body = a.get("body");
      existing.answer = new SagaState.Answer(
          (int) num(a.get("status"), 0), str(a.get("error")), body == null || body.isNull() ? null : body);
    }
    mem.create(existing);
  }

  private static SagaState.Status status(String wire) {
    for (SagaState.Status s : SagaState.Status.values()) {
      if (s.wire().equals(wire)) {
        return s;
      }
    }
    throw new IllegalArgumentException("unknown status " + wire);
  }

  /** The process dies: whoever called goes on never. */
  private Crash crash(long downMs) {
    this.down = downMs;
    this.crashed = true;
    return new Crash();
  }

  /** The process is started again: the clock moves on, and a new store object over the same data answers. */
  void restart() {
    now += down;
    restarts += 1;
    claims.clear();
    view = new View();
    crashed = false;
  }

  /** A save was made: counted, remembered, and maybe the last one the process makes. */
  private void saved(SagaState state) {
    saves += 1;
    saveStatuses.add(state.status.wire());
    last = state.copy();
    for (Json.Obj stop : stopsSave) {
      if (num(stop.get("after_save"), -1) == saves) {
        stopsSave.remove(stop);
        throw crash(num(stop.get("down_ms"), 0));
      }
    }
  }

  // -- the answers of the services -----------------------------------------------------------

  private record Key(String step, boolean undo) {}

  private Key parse(String key) {
    String id = str(c.get("id"));
    String rest = key.startsWith(id + ".") ? key.substring(id.length() + 1) : null;
    if (rest == null) {
      throw new IllegalStateException("a call with the key " + key + ", which is no step of " + str(c.get("endpoint")));
    }
    return rest.endsWith(".undo") ? new Key(rest.substring(0, rest.length() - 5), true) : new Key(rest, false);
  }

  /** The request a client made, as the service, the endpoint and the arguments the reference writes. */
  private record Seen(String service, String endpoint, Json.Obj args) {}

  private static Seen seen(HttpRequest request, String body) {
    String path = request.uri().getPath();
    String[] parts = path.substring(1).split("/");
    String service = Character.toUpperCase(parts[0].charAt(0)) + parts[0].substring(1);
    String endpoint = parts[1];
    Json.Builder args = Json.object();
    if (parts.length > 2) {
      args.put("id", Json.of(java.net.URLDecoder.decode(parts[2], StandardCharsets.UTF_8)));
    } else if (!body.isEmpty()) {
      args.put("body", Json.parse(body));
    }
    return new Seen(service, endpoint, args.build());
  }

  private HttpResponse<String> answer(HttpRequest request) throws IOException {
    String key = request.headers().firstValue("idempotency-key").orElseThrow();
    Key parsed = parse(key);
    int attempt = attempts.merge(key, 1, Integer::sum);
    Json.Obj script = c.get("script") instanceof Json.Obj s ? s : Json.object().build();
    boolean learning = !parsed.undo()
        && last != null
        && last.steps.stream().anyMatch(s -> s.name.equals(parsed.step()) && s.status == SagaState.StepStatus.UNKNOWN);
    Seen seen = seen(request, bodyOf(request));
    calls.add(new Call(
        calls.size() + 1,
        parsed.undo() ? "undo" : learning ? "learn" : "step",
        parsed.step(),
        seen.service(),
        seen.endpoint(),
        key,
        attempt,
        seen.args(),
        now - startMs));
    for (Json.Obj stop : stopsCall) {
      if (num(stop.get("after_call"), -1) == calls.size()) {
        stopsCall.remove(stop);
        throw crash(num(stop.get("down_ms"), 0));
      }
    }
    Json.Arr list = script.get(parsed.undo() ? "undos" : "steps") instanceof Json.Obj by
            && by.get(parsed.step()) instanceof Json.Arr a
        ? a
        : Json.array();
    Json.Obj answer = list.items().isEmpty()
        ? Json.object().put("kind", Json.of("ok")).build()
        : list.items().get(Math.min(attempt - 1, list.items().size() - 1)).asObject();
    long after = num(answer.get("after_ms"), 0);
    if (after > limitMs) {
      now += limitMs;
      throw new SagaTimeout();
    }
    now += after;
    switch (str(answer.get("kind"))) {
      case "ok" -> {
        if (parsed.undo()) {
          compensated.add(parsed.step());
        }
        Json value = answer.get("value");
        return value == null ? new Fake.Response(204, Map.of(), "") : new Fake.Response(200, Map.of(), value.write());
      }
      case "none" -> throw new IOException("no answer");
      case "error" -> {
        return problem(answer);
      }
      default -> throw new IllegalStateException("the script answers " + answer.write());
    }
  }

  /** The problem document of an error of the contract: its signature is read from the generated class. */
  private static HttpResponse<String> problem(Json.Obj answer) {
    String decl = str(answer.get("decl"));
    Class<?> type = errorClass(decl);
    try {
      String sig = (String) type.getField("VELD_SIG").get(null);
      int status = (int) num(answer.get("status"), (Integer) type.getField("DEFAULT_STATUS").get(null));
      Json data = answer.get("data") == null ? Json.object().build() : answer.get("data");
      Json body = Json.object()
          .put("type", Json.of(sig))
          .put("title", Json.of(decl))
          .put("status", Json.of((long) status))
          .put("operation", Json.of("veld:test/Operation"))
          .put("data", data)
          .build();
      return new Fake.Response(status, Map.of("content-type", "application/problem+json"), body.write());
    } catch (ReflectiveOperationException e) {
      throw new IllegalStateException("the script answers " + decl + ", which is no error of the contract", e);
    }
  }

  private static Class<?> errorClass(String decl) {
    for (String pkg : new String[] {"gen.b.checkout.checkout.", "gen.b.prelude."}) {
      try {
        return Class.forName(pkg + decl);
      } catch (ClassNotFoundException e) {
        // The next package.
      }
    }
    throw new IllegalStateException("the script answers " + decl + ", which is no error of the contract");
  }

  static String bodyOf(HttpRequest request) {
    Optional<HttpRequest.BodyPublisher> publisher = request.bodyPublisher();
    if (publisher.isEmpty()) {
      return "";
    }
    CompletableFuture<String> done = new CompletableFuture<>();
    publisher.get().subscribe(new Flow.Subscriber<ByteBuffer>() {
      private final ByteArrayOutputStream out = new ByteArrayOutputStream();

      @Override
      public void onSubscribe(Flow.Subscription subscription) {
        subscription.request(Long.MAX_VALUE);
      }

      @Override
      public void onNext(ByteBuffer item) {
        byte[] bytes = new byte[item.remaining()];
        item.get(bytes);
        out.write(bytes, 0, bytes.length);
      }

      @Override
      public void onError(Throwable error) {
        done.completeExceptionally(error);
      }

      @Override
      public void onComplete() {
        done.complete(out.toString(StandardCharsets.UTF_8));
      }
    });
    try {
      return done.get(5, TimeUnit.SECONDS);
    } catch (Exception e) {
      throw new IllegalStateException("cannot read the body of the request", e);
    }
  }

  /** An {@link HttpClient} that is the world: every request is a call of a step or of an undo. */
  private final class Fake extends HttpClient {
    /** A response the world gives. */
    private record Response(int status, Map<String, String> fields, String body) implements HttpResponse<String> {
      @Override
      public int statusCode() {
        return status;
      }

      @Override
      public HttpRequest request() {
        throw new UnsupportedOperationException();
      }

      @Override
      public Optional<HttpResponse<String>> previousResponse() {
        return Optional.empty();
      }

      @Override
      public HttpHeaders headers() {
        Map<String, List<String>> all = new LinkedHashMap<>();
        fields.forEach((k, v) -> all.put(k, List.of(v)));
        return HttpHeaders.of(all, (a, b) -> true);
      }

      @Override
      public Optional<javax.net.ssl.SSLSession> sslSession() {
        return Optional.empty();
      }

      @Override
      public URI uri() {
        return URI.create("http://checkout.test/");
      }

      @Override
      public HttpClient.Version version() {
        return HttpClient.Version.HTTP_1_1;
      }
    }

    @Override
    public Optional<CookieHandler> cookieHandler() {
      return Optional.empty();
    }

    @Override
    public Optional<Duration> connectTimeout() {
      return Optional.empty();
    }

    @Override
    public Redirect followRedirects() {
      return Redirect.NEVER;
    }

    @Override
    public Optional<ProxySelector> proxy() {
      return Optional.empty();
    }

    @Override
    public SSLContext sslContext() {
      throw new UnsupportedOperationException();
    }

    @Override
    public SSLParameters sslParameters() {
      return new SSLParameters();
    }

    @Override
    public Optional<Authenticator> authenticator() {
      return Optional.empty();
    }

    @Override
    public Version version() {
      return Version.HTTP_1_1;
    }

    @Override
    public Optional<Executor> executor() {
      return Optional.empty();
    }

    @Override
    @SuppressWarnings("unchecked")
    public <T> HttpResponse<T> send(HttpRequest request, HttpResponse.BodyHandler<T> handler) throws IOException {
      return (HttpResponse<T>) answer(request);
    }

    @Override
    public <T> CompletableFuture<HttpResponse<T>> sendAsync(
        HttpRequest request, HttpResponse.BodyHandler<T> handler) {
      throw new UnsupportedOperationException();
    }

    @Override
    public <T> CompletableFuture<HttpResponse<T>> sendAsync(
        HttpRequest request,
        HttpResponse.BodyHandler<T> handler,
        HttpResponse.PushPromiseHandler<T> pushPromiseHandler) {
      throw new UnsupportedOperationException();
    }
  }

  // -- running a case ------------------------------------------------------------------------

  private static String pathOf(String endpoint) {
    return switch (endpoint) {
      case "checkout" -> "/checkout";
      case "review" -> "/checkout/review";
      case "quick" -> "/checkout/quick";
      case "split" -> "/checkout/split";
      default -> throw new IllegalArgumentException("no saga " + endpoint);
    };
  }

  /** Runs one case through the generated handler, with the stops and restarts its script asks for. */
  static Outcome run(Json.Obj c) throws Exception {
    SagaWorld world = new SagaWorld(c);
    String[] named = str(c.get("endpoint")).split("\\.");
    if (!named[0].equals("Checkout")) {
      throw new IllegalArgumentException("the case " + str(c.get("name")) + " is for " + str(c.get("endpoint")));
    }
    VeldHandler handler = CheckoutHandler.create(new CheckoutService() {}, world.hooks(world.view), RUNTIME);
    Json params = c.get("params");
    String body = params instanceof Json.Obj p && p.get("body") != null ? p.get("body").write() : null;
    VeldRequest request = new VeldRequest(
        "POST",
        pathOf(named[1]),
        null,
        Map.of("idempotency-key", List.of(str(c.get("id"))), "content-type", List.of("application/json")),
        body,
        null);
    VeldResponse response;
    try {
      response = handler.handle(request).orElseThrow(() -> new IllegalStateException("no route"));
    } catch (Crash stopped) {
      // The process died before it could answer.
      response = null;
    }
    while (world.crashed) {
      world.restart();
      try {
        CheckoutSagas.resume(world.currentHooks(), world.options);
      } catch (Crash again) {
        // It stopped again, and is started again.
      }
    }
    return new Outcome(world, response, world.mem.load(str(c.get("id"))));
  }

  /** The operation signature of the saga called {@code name}. */
  static String operationOf(String name) {
    for (SagaPlan<?, ?, ?> plan : CheckoutSagas.PLANS.values()) {
      if (plan.operation().contains("." + name + "@")) {
        return plan.operation();
      }
    }
    throw new IllegalArgumentException("no saga " + name);
  }

  /** The answer of a response as the reference writes it: the status, the name of the error and the body. */
  static Json answerOf(VeldResponse res) {
    Json body = res.body() == null ? Json.NULL : Json.parse(res.body());
    boolean problem = "application/problem+json".equals(res.headers().get("content-type"));
    Json.Builder out = Json.object().put("status", Json.of((long) res.status()));
    if (problem) {
      Json.Obj doc = body.asObject();
      return out.put("error", doc.get("title")).put("body", doc.get("data")).build();
    }
    return out.put("error", Json.NULL).put("body", body).build();
  }

  static Json answerOf(SagaState.Answer answer) {
    if (answer == null) {
      return Json.NULL;
    }
    return Json.object()
        .put("status", Json.of((long) answer.status()))
        .put("error", answer.error() == null ? Json.NULL : Json.of(answer.error()))
        .put("body", answer.body() == null ? Json.NULL : answer.body())
        .build();
  }

  private static boolean same(Json a, Json b) {
    return (a == null ? Json.NULL : a).canonical().equals((b == null ? Json.NULL : b).canonical());
  }

  /** What differs between a run and what its case expects: the calls with their keys, arguments and virtual times, the saves, the final state and the answer. */
  static List<String> differences(Json.Obj c, Outcome out) {
    Json.Obj want = c.get("expect").asObject();
    List<String> problems = new ArrayList<>();
    SagaWorld world = out.world();
    SagaState state = out.state();
    boolean existing = c.get("script") instanceof Json.Obj s && s.has("existing");
    check(problems, "status", state != null && state.status.wire().equals(str(want.get("status"))), want.get("status"),
        state == null ? Json.NULL : Json.of(state.status.wire()));
    if (want.get("answer") != null) {
      // A request that went through is answered by its response; one that was stopped and resumed, by the saved answer.
      Json reply = existing || (world.restarts == 0 && out.response() != null)
          ? answerOf(out.response())
          : answerOf(state == null ? null : state.answer);
      check(problems, "answer", same(reply, want.get("answer")), want.get("answer"), reply);
      if (!existing) {
        Json saved = answerOf(state == null ? null : state.answer);
        check(problems, "saved answer", same(saved, want.get("answer")), want.get("answer"), saved);
      }
    }
    Json expectedCompensated = want.get("compensated") == null ? Json.array() : want.get("compensated");
    Json actualCompensated = strings(world.compensated);
    check(problems, "compensated", same(actualCompensated, expectedCompensated), expectedCompensated, actualCompensated);
    boolean hook = want.get("stuck_hook") != null && want.get("stuck_hook").asBoolean();
    check(problems, "stuck_hook", world.stuck.isEmpty() == !hook, Json.of(hook), Json.of(!world.stuck.isEmpty()));
    long restarts = num(want.get("restarts"), 0);
    check(problems, "restarts", world.restarts == restarts, Json.of(restarts), Json.of((long) world.restarts));
    boolean replayed = out.response() != null && "true".equals(out.response().headers().get("veld-idempotent-replay"));
    boolean wantReplayed = want.get("replayed") != null && want.get("replayed").asBoolean();
    check(problems, "replayed", replayed == wantReplayed, Json.of(wantReplayed), Json.of(replayed));
    if (want.get("save_statuses") != null) {
      Json saved = strings(world.saveStatuses);
      check(problems, "saves", same(saved, want.get("save_statuses")), want.get("save_statuses"), saved);
    }
    if (want.get("step_statuses") != null) {
      Json.Builder actual = Json.object();
      if (state != null) {
        state.steps.forEach(s -> actual.put(s.name, Json.of(s.status.wire())));
      }
      Json found = actual.build();
      check(problems, "steps", same(found, want.get("step_statuses")), want.get("step_statuses"), found);
    }
    calls(problems, want.get("calls").asArray(), world);
    return problems;
  }

  private static Json strings(List<String> values) {
    List<Json> out = new ArrayList<>();
    values.forEach(v -> out.add(Json.of(v)));
    return Json.array(out);
  }

  private static void calls(List<String> problems, Json.Arr expected, SagaWorld world) {
    if (expected.items().size() != world.calls.size()) {
      List<Json> found = new ArrayList<>();
      world.calls.forEach(k -> found.add(Json.of(k.step() + " " + k.key())));
      check(problems, "calls", false, Json.of(expected.items().size() + " calls"), Json.array(found));
      return;
    }
    for (int i = 0; i < expected.items().size(); i++) {
      Json.Obj want = expected.items().get(i).asObject();
      Json.Obj actual = world.calls.get(i).toJson().asObject();
      for (Map.Entry<String, Json> member : want.fields().entrySet()) {
        Json found = actual.get(member.getKey());
        check(problems, "call " + (i + 1) + " `" + member.getKey() + "`", same(found, member.getValue()), member.getValue(), found);
      }
    }
  }

  private static void check(List<String> problems, String what, boolean ok, Json expected, Json actual) {
    if (!ok) {
      problems.add(what + ": expected " + expected.write() + ", found " + actual.write());
    }
  }
}
