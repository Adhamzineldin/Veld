package dev.veld.runtime;

import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Base64;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Optional;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
// veld:sse
import java.util.stream.Stream;
// veld:end

/**
 * The router core. Routing is done once, from the endpoint paths: matching is exact on literal
 * segments, parameters are extracted, literal routes beat parameterised ones and HEAD is not
 * implicit.
 *
 * <p>The pipeline of a request is: match, authenticate (401), middleware in declared order, bind
 * and validate path, query, headers and body (422), call the implementation, optionally validate
 * the response, serialise with the declared success status. A declared error is answered at its
 * declared status; anything else, including an undeclared {@link VeldError}, becomes a 500
 * {@code Internal} without a message, and the original goes to the {@code onError} hook.
 */
public final class Router implements VeldHandler {

  /** Signatures of the prelude errors the router itself raises. */
  public record StdSigs(String unauthorized, String validation, String internal) {}

  private record Route(ServerEndpoint endpoint, Pattern pattern, List<String> names) {}

  private static final Pattern BEARER = Pattern.compile("^Bearer\\s+(\\S+)$", Pattern.CASE_INSENSITIVE);
  private static final Pattern BASIC = Pattern.compile("^Basic\\s+(\\S+)$", Pattern.CASE_INSENSITIVE);
  private static final Pattern NUMBER = Pattern.compile("^-?\\d+(\\.\\d+)?([eE][+-]?\\d+)?$");
  private static final Pattern PLACEHOLDER = Pattern.compile("\\{([^}]+)}");

  private final List<Route> routes;
  private final StdSigs std;
  private final HandlerHooks hooks;
  // #if conditional
  private Map<String, Conditions> conditions = Map.of();
  // #endif
  // #if audit
  /** The state of the audited requests in flight, by request: the pipeline may run on another thread. */
  private final Map<VeldRequest, Platform.State> inflight =
      Collections.synchronizedMap(new java.util.IdentityHashMap<>());
  // #endif

  private Router(List<Route> routes, StdSigs std, HandlerHooks hooks) {
    this.routes = routes;
    this.std = std;
    this.hooks = hooks;
  }

  /**
   * Builds a handler from endpoint descriptions.
   *
   * @throws IllegalStateException when a hook an endpoint needs was not provided
   */
  public static VeldHandler create(List<ServerEndpoint> endpoints, StdSigs std, HandlerHooks hooks) {
    // #if conditional
    return create(endpoints, Map.of(), std, hooks);
  }

  /**
   * Builds a handler from endpoint descriptions and the conditional headers of the endpoints that
   * have them, by operation signature.
   *
   * @throws IllegalStateException when a hook an endpoint needs was not provided
   */
  public static VeldHandler create(
      List<ServerEndpoint> endpoints, Map<String, Conditions> conditions, StdSigs std, HandlerHooks hooks) {
    assertConditions(endpoints, conditions, hooks);
    // #endif
    assertHooks(endpoints, hooks);
    // #if rules
    RuleWalk.announce(hooks.rulesOutput());
    if (!hooks.validateRequests()) {
      RuleWalk.announceUnvalidated(endpoints);
    }
    // #endif
    List<Route> routes = new ArrayList<>();
    for (ServerEndpoint e : endpoints) {
      routes.add(compile(e));
    }
    routes.sort((a, b) -> Integer.compare(a.names().size(), b.names().size()));
    // #if conditional
    Router router = new Router(List.copyOf(routes), std, hooks);
    router.conditions = Map.copyOf(conditions);
    return router;
    // #endif
    // #if plain
    return new Router(List.copyOf(routes), std, hooks);
    // #endif
  }
  // #if conditional

  /** An {@code @idempotent} endpoint needs the store, and the caller hook when its scope has one. */
  private static void assertConditions(
      List<ServerEndpoint> endpoints, Map<String, Conditions> conditions, HandlerHooks hooks) {
    for (ServerEndpoint e : endpoints) {
      Conditions c = conditions.get(e.spec().sig());
      if (c == null || c.idempotency() == null) {
        continue;
      }
      if (hooks.idempotencyStore() == null) {
        throw new IllegalStateException(e.spec().name() + ": the idempotency store is required");
      }
      if (c.idempotency().caller() && hooks.idempotencyCaller() == null) {
        throw new IllegalStateException(e.spec().name() + ": the idempotency caller hook is required");
      }
    }
  }
  // #endif

  private static void assertHooks(List<ServerEndpoint> endpoints, HandlerHooks hooks) {
    for (ServerEndpoint e : endpoints) {
      EndpointSpec.Auth auth = e.spec().auth();
      if (auth != null && !hasAuthHook(auth.kind(), hooks)) {
        throw new IllegalStateException(e.spec().name() + ": the " + auth.kind().name().toLowerCase(Locale.ROOT)
            + " auth hook is required");
      }
      for (String name : e.middleware()) {
        if (hooks.middleware(name) == null) {
          throw new IllegalStateException(e.spec().name() + ": middleware " + name + " is required");
        }
      }
      // #if flags
      if (!hooks.flagsOf(e.spec().sig()).isEmpty() && hooks.flagSource() == null) {
        throw new IllegalStateException(e.spec().name() + ": hooks.flags is required");
      }
      // #endif
      // #if limits_server
      Platform.assertHooks(hooks, e.spec());
      // #endif
      // #if sagas
      if (e.call() instanceof SagaPlan && hooks.sagas() == null) {
        throw new IllegalStateException(e.spec().name() + ": hooks.sagas is required");
      }
      // #endif
    }
  }

  private static boolean hasAuthHook(EndpointSpec.AuthKind kind, HandlerHooks hooks) {
    return switch (kind) {
      case BEARER -> hooks.bearer() != null;
      case BASIC -> hooks.basic() != null;
      case API_KEY -> hooks.apiKey() != null;
    };
  }

  private static Route compile(ServerEndpoint endpoint) {
    List<String> names = new ArrayList<>();
    StringBuilder re = new StringBuilder("^");
    String path = normalizePath(endpoint.spec().path());
    Matcher m = PLACEHOLDER.matcher(path);
    int last = 0;
    while (m.find()) {
      re.append(Pattern.quote(path.substring(last, m.start())));
      re.append("([^/]+)");
      names.add(m.group(1));
      last = m.end();
    }
    re.append(Pattern.quote(path.substring(last))).append('$');
    return new Route(endpoint, Pattern.compile(re.toString()), names);
  }

  private static String normalizePath(String p) {
    return p.length() > 1 && p.endsWith("/") ? p.substring(0, p.length() - 1) : p;
  }

  @Override
  public Optional<VeldResponse> handle(VeldRequest request) {
    String method = request.method().toUpperCase(Locale.ROOT);
    String path = normalizePath(request.path());
    for (Route r : routes) {
      if (!r.endpoint().spec().method().equals(method)) {
        continue;
      }
      Matcher m = r.pattern().matcher(path);
      if (m.matches()) {
        // #if audit
        return Optional.of(audited(r, m, request));
        // #endif
        // #if not_audit
        return Optional.of(run(r, m, request));
        // #endif
      }
    }
    return Optional.empty();
  }

  @Override
  public Optional<VeldResponse> invoke(String endpoint, VeldRequest request) {
    String path = normalizePath(request.path());
    for (Route r : routes) {
      if (r.endpoint().spec().name().equals(endpoint)) {
        Matcher m = r.pattern().matcher(path);
        // #if audit
        return m.matches() ? Optional.of(audited(r, m, request)) : Optional.empty();
        // #endif
        // #if not_audit
        return m.matches() ? Optional.of(run(r, m, request)) : Optional.empty();
        // #endif
      }
    }
    return Optional.empty();
  }

  // -- pipeline ------------------------------------------------------------------------------
  // #if audit

  /**
   * The audit log of an audited endpoint (spec/platform.md section 4): wraps everything after the
   * match, the deadline and the settlement of an idempotency key included, so that a {@code 504} and
   * a pipeline that throws are recorded, once. The event is built from the answer that is about to
   * be written and handed to the hook before it is.
   */
  private VeldResponse audited(Route route, Matcher match, VeldRequest request) {
    EndpointSpec spec = route.endpoint().spec();
    Platform.Audited info = hooks.audited(spec.sig());
    // #endif
    // #if capture
    boolean capturing = hooks.capturing(spec.sig());
    // #endif
    // #if audit_timed
    if (info == null || request.raw() instanceof DueMoves.Call) {
      // #endif
      // #if audit_plain
    if (info == null) {
      // #endif
      // #if capture_timed
    if ((info == null && !capturing) || request.raw() instanceof DueMoves.Call) {
      // #endif
      // #if capture_plain
    if (info == null && !capturing) {
      // #endif
      // #if audit
      return run(route, match, request);
    }
    Platform.State state = new Platform.State();
    Platform.recording(state);
    // #endif
    // #if capture
    if (capturing) {
      state.capture();
    }
    // #endif
    // #if audit
    inflight.put(request, state);
    VeldResponse response;
    try {
      response = run(route, match, request);
    } catch (RuntimeException | Error err) {
      // The caller gets what the adapter gives for a pipeline that throws; the event says 500.
      Platform.record(hooks, spec, info, state, problem(std.internal(), "Internal", 500, spec.sig(), Json.object().build()));
      throw err;
    } finally {
      inflight.remove(request);
    }
    Platform.record(hooks, spec, info, state, response);
    return response;
  }
  // #endif

  // #if slo
  private VeldResponse run(Route route, Matcher match, VeldRequest request) {
    long started = System.nanoTime();
    // #endif
    // #if slo_timeouts
    VeldResponse response = bounded(route, match, request);
    // #endif
    // #if slo_only
    VeldResponse response = pipeline(route, match, request);
    // #endif
    // #if slo
    measure(route.endpoint().spec(), response, started);
    return response;
  }

  /** The metrics hook, once per request that matched an endpoint, with the answer that is ready (spec/platform.md section 13). */
  private void measure(EndpointSpec spec, VeldResponse response, long started) {
    HandlerHooks.MetricsHook hook = hooks.metrics();
    if (hook == null) {
      return;
    }
    try {
      Map<String, Object> attributes = new LinkedHashMap<>();
      attributes.put("http.request.method", spec.method());
      attributes.put("http.route", spec.path());
      attributes.put("http.response.status_code", response.status());
      if (response.status() >= 500) {
        attributes.put("error.type", Integer.toString(response.status()));
      }
      String sig = spec.sig();
      attributes.put("veld.service", sig.substring("veld:".length(), sig.lastIndexOf('.')));
      attributes.put("veld.endpoint", spec.name());
      attributes.put("veld.operation", sig);
      hook.metrics(new Metric("http.server.request.duration", "s", (System.nanoTime() - started) / 1e9, attributes));
    } catch (RuntimeException | StackOverflowError ignored) {
      // A failing hook must not change the response.
    }
  }

  // #endif
  // #if timeouts
  private static final java.util.concurrent.ExecutorService WORKERS =
      java.util.concurrent.Executors.newCachedThreadPool(task -> {
        Thread worker = new Thread(task, "veld-request");
        worker.setDaemon(true);
        return worker;
      });

  /**
   * The deadline of an endpoint (spec/platform.md section 12). A request that has one runs on a
   * worker thread, which cannot be stopped: when the deadline passes first the answer is {@code 504
   * DeadlineExceeded} with {@code timeoutMs}, the answer the pipeline gives later is dropped, its
   * idempotency key is settled at the deadline and the worker's thread is interrupted once. A
   * deadline is a declared error, not a failure: nothing goes to {@code onError}.
   */
  // #endif
  // #if slo_timeouts
  private VeldResponse bounded(Route route, Matcher match, VeldRequest request) {
  // #endif
  // #if timeouts_only
  private VeldResponse run(Route route, Matcher match, VeldRequest request) {
  // #endif
  // #if timeouts
    EndpointSpec spec = route.endpoint().spec();
    long ms = hooks.timeoutMs(spec.sig());
    if (ms <= 0) {
      return pipeline(route, match, request);
    }
    Deadline bound = new Deadline(ms);
    java.util.concurrent.Future<VeldResponse> work = WORKERS.submit(() -> {
      bound.enter();
      try {
        return pipeline(route, match, request);
      } finally {
        Deadline.leave();
      }
    });
    try {
      return work.get(ms, java.util.concurrent.TimeUnit.MILLISECONDS);
    } catch (java.util.concurrent.TimeoutException e) {
      bound.fire();
      work.cancel(true);
      return deadlineExceeded(spec, ms);
    } catch (java.util.concurrent.ExecutionException e) {
      if (e.getCause() instanceof RuntimeException runtime) {
        throw runtime;
      }
      if (e.getCause() instanceof Error error) {
        throw error;
      }
      throw new IllegalStateException(e.getCause());
    } catch (InterruptedException e) {
      bound.fire();
      work.cancel(true);
      Thread.currentThread().interrupt();
      return problem(std.internal(), "Internal", 500, spec.sig(), Json.object().build());
    }
  }

  private VeldResponse deadlineExceeded(EndpointSpec spec, long ms) {
    for (EndpointSpec.Declared d : spec.errors()) {
      if (d.status() == 504) {
        Json data = Json.object().put("timeoutMs", Json.of(Long.toString(ms))).build();
        return problem(d.sig(), "DeadlineExceeded", 504, spec.sig(), data);
      }
    }
    return problem(std.internal(), "Internal", 500, spec.sig(), Json.object().build());
  }
  // #endif
  // #if wrapped_plain

  private VeldResponse pipeline(Route route, Matcher match, VeldRequest request) {
  // #endif
  // #if no_wrap_plain
  private VeldResponse run(Route route, Matcher match, VeldRequest request) {
  // #endif
  // #if wrapped_messages

  private VeldResponse pipeline(Route route, Matcher match, VeldRequest request) {
    return Catalogs.within(hooks, request, () -> localized(route, match, request));
  }

  /** The pipeline of a request, with its language in force on this thread. */
  private VeldResponse localized(Route route, Matcher match, VeldRequest request) {
  // #endif
  // #if no_wrap_messages
  private VeldResponse run(Route route, Matcher match, VeldRequest request) {
    return Catalogs.within(hooks, request, () -> localized(route, match, request));
  }

  /** The pipeline of a request, with its language in force on this thread. */
  private VeldResponse localized(Route route, Matcher match, VeldRequest request) {
  // #endif
    ServerEndpoint ep = route.endpoint();
    EndpointSpec spec = ep.spec();
    RequestContext ctx = new RequestContext(spec.method(), normalizePath(request.path()), lowerHeaders(request.headers()), request.raw());
    // #if timeouts
    ctx.setDeadline(Deadline.current());
    // #endif
    // #if flags
    Flags.View enclosing = Flags.current();
    // #endif
    // #if platform
    Platform.State enclosingState = Platform.current();
    // #endif
    // #if audit
    Platform.open(hooks, ctx, inflight.get(request));
    // #endif
    // #if platform_only
    Platform.open(hooks, ctx, null);
    // #endif
    try {
      Guarded guarded = guard(route, match, request, ctx, false);
      if (guarded.failure != null) {
        return guarded.failure;
      }
      Json.Obj params = new Json.Obj(guarded.bound.values);
      // veld:sse
      if (spec.stream()) {
        return startSse(ep, ep.sse().call(params, ctx), ctx);
      }
      // veld:end
      // #if sagas
      if (ep.call() instanceof SagaPlan<?, ?, ?> plan) {
        return saga(ep, plan, guarded.bound, ctx, params);
      }
      // #endif
      // #if conditional
      Conditions found = conditions.get(spec.sig());
      String key = found == null ? null : found.key(ctx);
      if (key != null) {
        return idempotent(route, found, key, guarded.bound, ctx, params);
      }
      // #endif
      return success(ep, ep.call().call(params, ctx));
    } catch (Exception | StackOverflowError err) {
      return failure(err, spec, ctx);
      // #if fin_flags
    } finally {
      Flags.restore(enclosing);
      // #endif
      // #if fin_platform_flags
    } finally {
      Flags.restore(enclosing);
      Platform.install(enclosingState);
      // #endif
      // #if fin_platform
    } finally {
      Platform.install(enclosingState);
      // #endif
    }
  }
  // #if conditional

  /**
   * Step 5b: a request with an idempotency key asks the store before anything else runs. A new key
   * runs the rest of the pipeline and keeps its answer when it is below 500; a key with an answer
   * sends it again; a key that is running or was used for other parameters is {@code 409}.
   */
  private VeldResponse idempotent(
      Route route, Conditions conditions, String key, Bound bound, RequestContext ctx, Json.Obj params)
      throws Exception {
    ServerEndpoint ep = route.endpoint();
    EndpointSpec spec = ep.spec();
    Conditions.Idempotency idem = conditions.idempotency();
    final String scope;
    if (idem.caller()) {
      String who = hooks.idempotencyCaller().caller(ctx.principal(), ctx);
      if (who == null) {
        throw new IllegalStateException(spec.name() + ": the idempotency caller hook returned no text");
      }
      scope = spec.sig() + "\n" + who;
    } else {
      scope = spec.sig();
    }
    IdempotencyStore store = hooks.idempotencyStore();
    IdempotencyStore.Begin begun = store.begin(scope, key, fingerprint(bound));
    if (begun instanceof IdempotencyStore.Begin.Replay replay) {
      return replayed(replay.answer());
    }
    if (!(begun instanceof IdempotencyStore.Begin.Started)) {
      String message = begun instanceof IdempotencyStore.Begin.Running
          ? Conditions.RUNNING_MESSAGE
          : Conditions.OTHER_MESSAGE;
      Json data = Json.object().put("message", Json.of(message)).build();
      return problem(idem.conflictSig(), "Conflict", idem.conflictStatus(), spec.sig(), data);
    }
    // #endif
    // #if timeouts_conditional
    Deadline deadline = Deadline.current();
    if (deadline != null) {
      // A request that hits its deadline settles its key at the deadline; what it settles later is a no-op.
      deadline.lease(() -> {
        try {
          store.release(scope, key);
        } catch (Exception | StackOverflowError err) {
          observe(err, ctx);
        }
      });
    }
    // #endif
    // #if conditional
    boolean settled = false;
    try {
      VeldResponse response;
      try {
        response = success(ep, ep.call().call(params, ctx));
      } catch (Exception | StackOverflowError err) {
        response = failure(err, spec, ctx);
      }
      settle(store, scope, key, response, ctx);
      settled = true;
      return response;
    } finally {
      // #endif
      // #if timeouts_conditional
      if (!settled && Deadline.current() != null && !Deadline.current().claim()) {
        settled = true;
      }
      // #endif
      // #if conditional
      if (!settled) {
        try {
          store.release(scope, key);
        } catch (Exception | StackOverflowError err) {
          observe(err, ctx);
        }
      }
    }
  }

  /** Keeps the answer when it is below 500 and forgets the key otherwise; a failing store is only reported. */
  private void settle(IdempotencyStore store, String scope, String key, VeldResponse response, RequestContext ctx) {
    // #endif
    // #if timeouts_conditional
    if (Deadline.current() != null && !Deadline.current().claim()) {
      return;
    }
    // #endif
    // #if conditional
    try {
      if (response.status() < 500) {
        store.complete(scope, key, stored(response));
      } else {
        store.release(scope, key);
      }
    } catch (Exception | StackOverflowError err) {
      observe(err, ctx);
    }
  }

  private void observe(Throwable err, RequestContext ctx) {
    try {
      if (hooks.onError() != null) {
        hooks.onError().onError(err, ctx);
      }
    } catch (RuntimeException ignored) {
      // A failing hook must not change the response.
    }
  }

  // #endif
  // #if conditional_not_messages
  private static StoredAnswer stored(VeldResponse response) {
    byte[] body = response.body() == null ? new byte[0] : response.body().getBytes(StandardCharsets.UTF_8);
    Map<String, String> headers = response.headers();
    return new StoredAnswer(
        response.status(), body, headers.get("content-type"), headers.get("etag"), headers.get("location"));
  }

  /** A stored answer sent again, marked with {@code Veld-Idempotent-Replay: true}. */
  private static VeldResponse replayed(StoredAnswer answer) {
    Map<String, String> headers = new LinkedHashMap<>();
    if (answer.contentType() != null) {
      headers.put("content-type", answer.contentType());
    }
    if (answer.etag() != null) {
      headers.put("etag", answer.etag());
    }
    if (answer.location() != null) {
      headers.put("location", answer.location());
    }
    headers.put("veld-idempotent-replay", "true");
    String body = answer.body().length == 0 ? null : new String(answer.body(), StandardCharsets.UTF_8);
    return new VeldResponse(answer.status(), headers, body);
  }

  // #endif
  // #if conditional_messages
  /** The language of the answer: the header when it is set, else the catalog language the request used so far. */
  private static String language(Map<String, String> headers) {
    String set = headers.get("content-language");
    return set != null ? set : Catalogs.used();
  }

  private static StoredAnswer stored(VeldResponse response) {
    byte[] body = response.body() == null ? new byte[0] : response.body().getBytes(StandardCharsets.UTF_8);
    Map<String, String> headers = response.headers();
    return new StoredAnswer(
        response.status(), body, headers.get("content-type"), headers.get("etag"), headers.get("location"), language(headers));
  }

  /** A stored answer sent again, marked with {@code Veld-Idempotent-Replay: true}. */
  private static VeldResponse replayed(StoredAnswer answer) {
    Map<String, String> headers = new LinkedHashMap<>();
    if (answer.contentType() != null) {
      headers.put("content-type", answer.contentType());
    }
    if (answer.etag() != null) {
      headers.put("etag", answer.etag());
    }
    if (answer.location() != null) {
      headers.put("location", answer.location());
    }
    if (answer.contentLanguage() != null) {
      headers.put("content-language", answer.contentLanguage());
    }
    headers.put("veld-idempotent-replay", "true");
    String body = answer.body().length == 0 ? null : new String(answer.body(), StandardCharsets.UTF_8);
    return new VeldResponse(answer.status(), headers, body);
  }

  // #endif
  // #if conditional
  /** The first 16 hex characters of the SHA-256 of the canonical JSON of the bound parameters. */
  private static String fingerprint(Bound bound) {
    try {
      byte[] digest = java.security.MessageDigest.getInstance("SHA-256")
          .digest(new Json.Obj(bound.canonical).canonical().getBytes(StandardCharsets.UTF_8));
      StringBuilder out = new StringBuilder();
      for (int i = 0; i < 8; i++) {
        out.append(Character.forDigit((digest[i] >> 4) & 0xf, 16)).append(Character.forDigit(digest[i] & 0xf, 16));
      }
      return out.toString();
    } catch (java.security.NoSuchAlgorithmException e) {
      throw new IllegalStateException("SHA-256 is not available", e);
    }
  }
  // #endif

  // #if sagas
  /**
   * Step 5b of a saga endpoint (spec/platform.md section 18): the saga store, not the idempotency
   * store, is the record of the key. A new key creates the saga and runs it; the response is written
   * when the saga ends. A key that names a saga that exists is {@code 409 Conflict} (other
   * parameters, or still running) or the saved answer, sent again with {@code Veld-Idempotent-Replay:
   * true}, {@code SagaFailed} included. A store that throws is {@code 500 Internal}, reported to
   * {@code onError}.
   */
  private VeldResponse saga(ServerEndpoint ep, SagaPlan<?, ?, ?> plan, Bound bound, RequestContext ctx, Json.Obj params) {
    EndpointSpec spec = ep.spec();
    Conditions held = conditions.get(spec.sig());
    String key = held == null ? null : held.key(ctx);
    Conditions.Idempotency idem = held == null ? null : held.idempotency();
    try {
      if (key == null || idem == null) {
        throw new IllegalStateException(spec.name() + ": a saga endpoint needs its idempotency key");
      }
      String caller = null;
      if (idem.caller()) {
        caller = hooks.idempotencyCaller().caller(ctx.principal(), ctx);
        if (caller == null) {
          throw new IllegalStateException(spec.name() + ": the idempotency caller hook returned no text");
        }
      }
      Sagas.Start start =
          Sagas.start(plan, hooks.sagas(), new Sagas.Request(spec.sig(), caller, key, params, fingerprint(bound)));
      if (start instanceof Sagas.Start.Conflict conflict) {
        String message = conflict.running() ? Conditions.RUNNING_MESSAGE : Conditions.OTHER_MESSAGE;
        Json data = Json.object().put("message", Json.of(message)).build();
        return problem(idem.conflictSig(), "Conflict", idem.conflictStatus(), spec.sig(), data);
      }
      if (start instanceof Sagas.Start.Replay replay) {
        return sagaReplayed(sagaAnswer(ep, replay.answer(), ctx));
      }
      return sagaAnswer(ep, ((Sagas.Start.Ended) start).answer(), ctx);
    } catch (InterruptedException err) {
      // The request was cancelled (its deadline passed): the saga goes on, and the answer is dropped.
      Thread.currentThread().interrupt();
      return problem(std.internal(), "Internal", 500, spec.sig(), Json.object().build());
    } catch (Exception | StackOverflowError err) {
      observe(err, ctx);
      return problem(std.internal(), "Internal", 500, spec.sig(), Json.object().build());
    }
  }

  /** The HTTP answer of a saga that has ended: the saved answer, written as any answer of the router is. */
  private VeldResponse sagaAnswer(ServerEndpoint ep, SagaState.Answer answer, RequestContext ctx) {
    EndpointSpec spec = ep.spec();
    if (answer.error() == null) {
      return success(ep, answer.body());
    }
    SagaPlan<?, ?, ?> plan = (SagaPlan<?, ?, ?>) ep.call();
    String sig = plan.errorSig(answer.error());
    for (EndpointSpec.Declared d : spec.errors()) {
      if (d.sig().equals(sig)) {
        Json data = answer.body() == null ? Json.object().build() : answer.body();
        VeldResponse written = failure(d.factory().create(data, d.status(), spec.sig()), spec, ctx);
        return withStatus(written, d.sig(), answer.status());
      }
    }
    return problem(std.internal(), "Internal", 500, spec.sig(), Json.object().build());
  }

  /**
   * A declared error that a step answered is answered with the status the step answered, not the
   * one the saga declares for it (spec/platform.md section 18.1, item 9): the status of the response
   * and the {@code status} member of its problem document.
   */
  private static VeldResponse withStatus(VeldResponse written, String sig, int status) {
    if (written.status() == status || written.body() == null) {
      return written;
    }
    Json parsed = Json.parse(written.body());
    if (!(parsed instanceof Json.Obj doc) || !(doc.get("type") instanceof Json.Str type) || !type.value().equals(sig)) {
      return written;
    }
    return new VeldResponse(status, written.headers(), doc.with("status", Json.of((long) status)).write());
  }

  private static VeldResponse sagaReplayed(VeldResponse response) {
    Map<String, String> headers = new LinkedHashMap<>(response.headers());
    headers.put("veld-idempotent-replay", "true");
    return new VeldResponse(response.status(), headers, response.body());
  }

  // #endif
  /** The outcome of the part of the pipeline every transport shares: a response, or the bound values. */
  private static final class Guarded {
    VeldResponse failure;
    Bound bound;
  }

  /** Authentication, middleware, binding and validation. */
  private Guarded guard(Route route, Matcher match, VeldRequest request, RequestContext ctx, boolean ws)
      throws Exception {
    EndpointSpec spec = route.endpoint().spec();
    Guarded out = new Guarded();
    // #if derived
    Derive.take();
    // #endif
    // #if timed
    boolean timer = request.raw() instanceof DueMoves.Call;
    if (timer) {
      // The due-moves runner: step 2 is replaced by the caller of the timer, and no middleware runs.
      if (spec.auth() != null) {
        ctx.setPrincipal(((DueMoves.Call) request.raw()).principal());
        if (ctx.principal() == null) {
          out.failure = problem(std.unauthorized(), "Unauthorized", 401, spec.sig(), Json.object().build());
          return out;
        }
      }
    }
    // #endif
    // #if timed
    if (!timer) {
    // #endif
    if (spec.auth() != null) {
      ctx.setPrincipal(authenticate(spec.auth(), ctx));
      if (ctx.principal() == null) {
        out.failure = problem(std.unauthorized(), "Unauthorized", 401, spec.sig(), Json.object().build());
        return out;
      }
    }
    // #if limits_server
    VeldResponse limited = Platform.limited(hooks, spec, ctx);
    if (limited != null) {
      out.failure = limited;
      return out;
    }
    // #endif
    for (String name : route.endpoint().middleware()) {
      hooks.middleware(name).run(ctx);
    }
    // #if timed
    }
    // #endif
    out.bound = bind(route, match, request, ctx, ws, hooks.validateRequests());
    // #if conditional
    Conditions held = conditions.get(spec.sig());
    List<Issue> header = held == null ? List.of() : held.issues(ctx);
    out.bound.issues.addAll(0, header);
    // #endif
    if (!out.bound.issues.isEmpty()) {
      out.failure = problem(std.validation(), "ValidationError", 422, spec.sig(), issuesData(out.bound.issues));
    }
    // #if audit
    if (out.failure == null) {
      // Step 4 has passed: the audit event has the parameters, also when step 5 then refuses the request.
      Platform.parameters(Platform.current(), out.bound.prepared);
    }
    // #endif
    // #if flags
    if (out.failure == null) {
      readFlags(spec, ctx);
    }
    // #endif
    // #if rules
    if (out.failure == null && hooks.validateRequests()) {
      out.failure = RuleWalk.inputFailure(spec, hooks, out.bound.values, std);
    }
    // #endif
    // #if conditional_rules
    if (!header.isEmpty() && out.bound.issues.size() == header.size() && hooks.validateRequests()) {
      VeldResponse merged = RuleWalk.inputFailure(spec, hooks, out.bound.values, std, header);
      if (merged != null) {
        out.failure = merged;
      }
    }
    // #endif
    // #if derived
    if (out.failure == null && !hooks.validateRequests()) {
      out.failure = RuleWalk.derivedFailure(spec, hooks, std);
    }
    Derive.take();
    // #endif
    return out;
  }
  // #if flags

  /**
   * Reads every flag the endpoint can reach once, after authentication, and puts the readings in
   * force for the rest of the request (spec/platform.md section 11). A provider that fails makes that
   * flag a failed reading and goes to {@code onError}.
   */
  private void readFlags(EndpointSpec spec, RequestContext ctx) {
    java.util.List<String> names = hooks.flagsOf(spec.sig());
    if (names.isEmpty()) {
      return;
    }
    Flags.View view = Flags.read(
        names,
        hooks.flagSource(),
        ctx,
        new Flags.Context(ctx.principal(), flagTenant(ctx), spec.sig()),
        error -> {
          try {
            if (hooks.onError() != null) {
              hooks.onError().onError(error, ctx);
            }
          } catch (RuntimeException ignored) {
            // A failing hook must not change the response.
          }
        });
    ctx.setFlags(view);
    Flags.install(view);
  }
  // #endif
  // #if flags_tenant

  /**
   * The tenant of the flag context (spec/platform.md section 11): the caller's tenant text, the
   * text the tenant check compares, or {@code null} for a caller without one.
   */
  private String flagTenant(RequestContext ctx) {
    Json tenant = Platform.callerTenant(hooks, ctx);
    return tenant == null ? null : Platform.tenantText(hooks.principal().tenantKind(), tenant);
  }
  // #endif
  // #if flags_no_tenant

  /** The flag context has no tenant: the service has no tenancy. */
  private String flagTenant(RequestContext ctx) {
    return null;
  }
  // #endif
  // veld:sse

  /**
   * Pulls the first event before answering, so that an error raised before any event is a normal
   * problem response. After that the status is final and a failure becomes the last event.
   */
  private VeldResponse startSse(ServerEndpoint ep, Stream<SseEvent<Json>> source, RequestContext ctx) {
    EndpointSpec spec = ep.spec();
    Stream<String> frames = SseFrames.open(
        source,
        // #if sse_flags
        event -> Flags.with(ctx.flags(), () -> sseFrame(spec, event)),
        err -> Flags.with(ctx.flags(), () -> SseEvent.frame(failure(err, spec, ctx).body(), null, "error", null)));
        // #endif
        // #if sse_no_flags
        event -> sseFrame(spec, event),
        err -> SseEvent.frame(failure(err, spec, ctx).body(), null, "error", null));
        // #endif
        // #if sse_platform_flags
        event -> Platform.with(ctx.platform(), () -> Flags.with(ctx.flags(), () -> sseFrame(spec, event))),
        err -> Platform.with(ctx.platform(), () -> Flags.with(ctx.flags(), () -> SseEvent.frame(failure(err, spec, ctx).body(), null, "error", null))));
        // #endif
        // #if sse_platform
        event -> Platform.with(ctx.platform(), () -> sseFrame(spec, event)),
        err -> Platform.with(ctx.platform(), () -> SseEvent.frame(failure(err, spec, ctx).body(), null, "error", null)));
        // #endif
    Map<String, String> headers = Map.of(
        "content-type", "text/event-stream", "cache-control", "no-cache", "x-accel-buffering", "no");
    return new VeldResponse(spec.status(), headers, null, frames);
  }

  private String sseFrame(EndpointSpec spec, SseEvent<Json> event) {
    if (spec.success() == null) {
      throw new IllegalStateException(spec.name() + ": a stream needs an item type");
    }
    Json wire = Wire.prepare(spec.success(), event.data(), Wire.Mode.RESPONSE);
    // #if derived
    wire = Derive.output(spec.success(), wire);
    // #endif
    if (hooks.validateResponses()) {
      List<Issue> issues = Wire.validate(spec.success(), wire, "$", false);
      if (!issues.isEmpty()) {
        throw new IllegalStateException(spec.name() + ": stream item failed validation: " + issues);
      }
    }
    // #if rules
    RuleWalk.checkItem(spec, hooks, wire);
    // #endif
    // #if tenancy
    Platform.tenantItem(hooks, spec, wire, Platform.current().ctx());
    // #endif
    // #if visibility
    wire = Platform.shown(spec.success(), wire, Platform.current().ctx());
    // #endif
    return SseEvent.frame(Wire.canonicalOf(spec.success(), wire), event.id(), event.event(), event.retry());
  }
  // veld:end

  // veld:ws
  @Override
  public boolean ws(VeldRequest request, WsSocket socket) {
    String path = normalizePath(request.path());
    for (Route r : routes) {
      if (!r.endpoint().spec().method().equals("WS")) {
        continue;
      }
      Matcher m = r.pattern().matcher(path);
      if (m.matches()) {
        startWs(r, m, request, socket);
        return true;
      }
    }
    return false;
  }

  private void startWs(Route route, Matcher match, VeldRequest request, WsSocket socket) {
    WsConnection conn = new WsConnection(
            route.endpoint().spec(), socket, hooks.validateResponses(), hooks.validateRequests(), std);
    // #if rules
    conn.rules(hooks);
    // #endif
    conn.attach();
    Thread thread = new Thread(() -> runWs(route, match, request, conn), "veld-ws");
    thread.setDaemon(true);
    thread.start();
  }

  private void runWs(Route route, Matcher match, VeldRequest request, WsConnection conn) {
    ServerEndpoint ep = route.endpoint();
    EndpointSpec spec = ep.spec();
    RequestContext ctx = new RequestContext(
        "WS", normalizePath(request.path()), wsHeaders(spec, request), request.raw());
    // #if flags
    Flags.View enclosing = Flags.current();
    // #endif
    // #if platform
    Platform.State enclosingState = Platform.current();
    Platform.open(hooks, ctx, null);
    // #endif
    try {
      Guarded guarded = guard(route, match, request, ctx, true);
      if (guarded.failure != null) {
        conn.fail(guarded.failure);
        return;
      }
      // #if flags
      conn.flags(Flags.current());
      // #endif
      // #if shapes
      conn.platform(hooks, ctx.platform());
      // #endif
      conn.ready();
      ep.ws().call(new Json.Obj(guarded.bound.values), ctx, conn);
      conn.finish(1000, "done");
    } catch (Exception | StackOverflowError err) {
      conn.fail(failure(err, spec, ctx));
      // #if fin_flags
    } finally {
      Flags.restore(enclosing);
      // #endif
      // #if fin_platform_flags
    } finally {
      Flags.restore(enclosing);
      Platform.install(enclosingState);
      // #endif
      // #if fin_platform
    } finally {
      Platform.install(enclosingState);
      // #endif
    }
  }

  /** The headers of a ws upgrade: `Authorization` from `access_token`, the API key from `api_key`. */
  private static Map<String, List<String>> wsHeaders(EndpointSpec spec, VeldRequest request) {
    Map<String, List<String>> headers = new LinkedHashMap<>(lowerHeaders(request.headers()));
    Map<String, List<String>> query = parseQuery(request.query());
    EndpointSpec.Auth auth = spec.auth();
    if (auth == null) {
      return Collections.unmodifiableMap(headers);
    }
    if (auth.kind() == EndpointSpec.AuthKind.BEARER && !headers.containsKey("authorization")) {
      List<String> token = query.get("access_token");
      if (token != null && !token.isEmpty()) {
        headers.put("authorization", List.of("Bearer " + token.get(0)));
      }
    }
    String keyHeader = (auth.header() == null ? "X-API-Key" : auth.header()).toLowerCase(Locale.ROOT);
    if (auth.kind() == EndpointSpec.AuthKind.API_KEY && !headers.containsKey(keyHeader)) {
      List<String> key = query.get("api_key");
      if (key != null && !key.isEmpty()) {
        headers.put(keyHeader, List.of(key.get(0)));
      }
    }
    return Collections.unmodifiableMap(headers);
  }
  // veld:end

  private static Json issuesData(List<Issue> issues) {
    List<Json> items = new ArrayList<>();
    for (Issue i : issues) {
      items.add(Json.object()
          .put("path", Json.of(i.path()))
          .put("code", Json.of(i.code()))
          .put("message", Json.of(i.message()))
          .build());
    }
    return Json.object().put("issues", Json.array(items)).build();
  }

  /**
   * The wire form of a list of issues, as the {@code data} of a {@code ValidationError}. Used by
   * clients to build their local validation error.
   */
  public static Json issuesToWire(List<Issue> issues) {
    return issuesData(issues);
  }

  private static Map<String, List<String>> lowerHeaders(Map<String, List<String>> headers) {
    Map<String, List<String>> out = new LinkedHashMap<>();
    if (headers != null) {
      for (Map.Entry<String, List<String>> e : headers.entrySet()) {
        if (e.getKey() != null) {
          out.put(e.getKey().toLowerCase(Locale.ROOT), e.getValue());
        }
      }
    }
    return Collections.unmodifiableMap(out);
  }

  private Object authenticate(EndpointSpec.Auth auth, RequestContext ctx) throws Exception {
    switch (auth.kind()) {
      case BEARER: {
        Matcher m = BEARER.matcher(orEmpty(ctx.header("authorization")));
        return m.matches() ? hooks.bearer().authenticate(m.group(1), ctx) : null;
      }
      case BASIC: {
        Matcher m = BASIC.matcher(orEmpty(ctx.header("authorization")));
        String decoded = m.matches() ? base64Text(m.group(1)) : null;
        int i = decoded == null ? -1 : decoded.indexOf(':');
        return i < 0 ? null : hooks.basic().authenticate(decoded.substring(0, i), decoded.substring(i + 1), ctx);
      }
      default: {
        String key = ctx.header(auth.header() == null ? "X-API-Key" : auth.header());
        return key == null ? null : hooks.apiKey().authenticate(key, ctx);
      }
    }
  }

  private static String orEmpty(String s) {
    return s == null ? "" : s;
  }

  private static String base64Text(String s) {
    try {
      byte[] bytes = Base64.getDecoder().decode(s);
      return StandardCharsets.UTF_8.newDecoder()
          .onMalformedInput(CodingErrorAction.REPORT)
          .onUnmappableCharacter(CodingErrorAction.REPORT)
          .decode(ByteBuffer.wrap(bytes))
          .toString();
    } catch (IllegalArgumentException | CharacterCodingException e) {
      return null;
    }
  }

  private VeldResponse success(ServerEndpoint ep, Json result) {
    EndpointSpec spec = ep.spec();
    if (spec.success() == null) {
      return new VeldResponse(spec.status(), Map.of(), null);
    }
    if (result == null) {
      throw new IllegalStateException(spec.name() + ": implementation returned no value");
    }
    Json wire = Wire.prepare(spec.success(), result, Wire.Mode.RESPONSE);
    // #if derived
    wire = Derive.output(spec.success(), wire);
    // #endif
    // #if rules
    VeldResponse broken = RuleWalk.outputFailure(spec, hooks, spec.success(), wire, true, std);
    if (broken != null) {
      return broken;
    }
    // #endif
    // #if endpoint
    VeldResponse unmet = EndpointRules.ensureFailure(spec, hooks, wire, std);
    if (unmet != null) {
      return unmet;
    }
    // #endif
    // #if tenancy
    VeldResponse foreign =
        Platform.tenantFailure(hooks, spec, spec.success(), wire, "result", Platform.current().ctx(), std);
    if (foreign != null) {
      return foreign;
    }
    // #endif
    if (hooks.validateResponses()) {
      List<Issue> issues = Wire.validate(spec.success(), wire, "$", false);
      if (!issues.isEmpty()) {
        throw new IllegalStateException(spec.name() + ": response failed validation: " + issues);
      }
    }
    // #if conditional
    Map<String, String> headers = new LinkedHashMap<>();
    headers.put("content-type", "application/json");
    Conditions owed = conditions.get(spec.sig());
    String etag = owed == null ? null : owed.etagOf(wire);
    if (etag != null) {
      headers.put("etag", etag);
    }
    // #endif
    // #if visibility
    wire = Platform.shown(spec.success(), wire, Platform.current().ctx());
    // #endif
    // #if conditional
    return new VeldResponse(spec.status(), headers, wire.write());
    // #endif
    // #if plain
    return new VeldResponse(spec.status(), Map.of("content-type", "application/json"), wire.write());
    // #endif
  }

  private VeldResponse failure(Throwable err, EndpointSpec spec, RequestContext ctx) {
    // #if endpoint
    EndpointRules.discard();
    if (err instanceof EndpointRules.Early early) {
      // #endif
      // #if shapes_endpoint
      return shaped(spec, early.response());
      // #endif
      // #if not_shapes_endpoint
      return early.response();
      // #endif
      // #if endpoint
    }
    // #endif
    // #if early
    if (err instanceof Conditions.Early early) {
      return early.response();
    }
    // #endif
    // #if platform_early
    if (err instanceof Platform.Early early) {
      return early.response();
    }
    // #endif
    // #if rules
    if (err instanceof RuleWalk.Rejected) {
      // #endif
      // #if derived
      RuleWalk.report(
          hooks, spec, RuleWalk.Position.OUTPUT, RuleWalk.Outcome.REJECTED, ((RuleWalk.Rejected) err).violations(), System.nanoTime());
      // #endif
      // #if rules
      return problem(std.internal(), "Internal", 500, spec.sig(), Json.object().build());
    }
    // #endif
    if (err instanceof VeldError ve) {
      for (EndpointSpec.Declared d : spec.errors()) {
        if (d.sig().equals(ve.sig())) {
          ve.setOp(spec.sig());
          Json data = Wire.prepare(d.schema(), ve.dataWire(), Wire.Mode.RESPONSE);
          // #if derived
          data = Derive.output(d.schema(), data);
          // #endif
          // #if rules
          VeldResponse broken = RuleWalk.outputFailure(spec, hooks, d.schema(), data, false, std);
          if (broken != null) {
            return broken;
          }
          // #endif
          // #if shapes
          return shaped(spec, problem(d.sig(), ve.title(), d.status(), spec.sig(), data));
          // #endif
          // #if not_shapes
          return problem(d.sig(), ve.title(), d.status(), spec.sig(), data);
          // #endif
        }
      }
    }
    // #if timeouts
    if (Deadline.current() != null && Deadline.current().fired()) {
      // The answer was given at the deadline: what the handler throws now is not a failure to report.
      return problem(std.internal(), "Internal", 500, spec.sig(), Json.object().build());
    }
    // #endif
    try {
      if (hooks.onError() != null) {
        hooks.onError().onError(err, ctx);
      }
    } catch (RuntimeException ignored) {
      // A failing hook must not change the response.
    }
    return problem(std.internal(), "Internal", 500, spec.sig(), Json.object().build());
  }

  // #if shapes
  /** A declared error about to be sent: its data is checked for another tenant's values and shown to the caller. */
  private VeldResponse shaped(EndpointSpec spec, VeldResponse response) {
    return Platform.errorAnswer(hooks, spec, response, std);
  }

  // #endif
  static VeldResponse problem(String sig, String title, int status, String op, Json data) {
    Json body = Json.object()
        .put("type", Json.of(sig))
        .put("title", Json.of(title))
        .put("status", Json.of((long) status))
        .put("operation", Json.of(op))
        .put("data", data)
        .build();
    return new VeldResponse(status, Map.of("content-type", "application/problem+json"), body.write());
  }
  // #if rules

  /** A problem document that also carries the {@code violations} member (spec/rules.md section 7). */
  static VeldResponse problem(
      String sig, String title, int status, String op, Json data, List<Violation> violations) {
    List<Json> listed = new ArrayList<>();
    for (Violation v : violations) {
      listed.add(v.toWire());
    }
    Json body = Json.object()
        .put("type", Json.of(sig))
        .put("title", Json.of(title))
        .put("status", Json.of((long) status))
        .put("operation", Json.of(op))
        .put("data", data)
        .put("violations", Json.array(listed))
        .build();
    return new VeldResponse(status, Map.of("content-type", "application/problem+json"), body.write());
  }
  // #endif

  // -- binding -------------------------------------------------------------------------------

  private static final class Bound {
    boolean check = true;
    final Map<String, Json> values = new LinkedHashMap<>();
    final List<Issue> issues = new ArrayList<>();
    // #if audit
    /** The parameters in wire form, with their defaults and without the placeholders of a read-only field. */
    final Map<String, Json> prepared = new LinkedHashMap<>();
    // #endif
    // #if conditional
    /** The parameters as the fingerprint of an idempotency key sees them: defaults applied, no placeholders. */
    final Map<String, Json> canonical = new LinkedHashMap<>();
    // #endif
  }

  private static Bound bind(Route r, Matcher m, VeldRequest req, RequestContext ctx, boolean ws, boolean check) {
    Bound b = new Bound();
    b.check = check;
    Map<String, List<String>> query = parseQuery(req.query());
    for (EndpointSpec.Param p : r.endpoint().spec().params()) {
      if (p.stream()) {
        continue;
      }
      switch (p.binding()) {
        case PATH -> {
          int i = r.names().indexOf(p.name());
          String decoded = i < 0 ? null : decode(m.group(i + 1).replace("+", "%2B"));
          bindSimple(p, decoded == null ? null : List.of(decoded), b);
        }
        case QUERY -> bindSimple(p, query.get(p.name()), b);
        case QUERY_OBJECT -> bindQueryObject(p, query, b);
        case HEADER -> {
          String name = p.header() == null ? p.name() : p.header();
          String h = ctx.header(name);
          if (h == null && ws && query.get(name) != null && !query.get(name).isEmpty()) {
            h = query.get(name).get(0);
          }
          bindSimple(p, h == null ? null : List.of(h), b);
        }
        case BODY -> bindBody(p, req, b);
      }
    }
    return b;
  }

  private static void bindSimple(EndpointSpec.Param p, List<String> raw, Bound b) {
    String loc = p.location();
    if (raw == null || raw.isEmpty()) {
      if (!p.optional()) {
        b.issues.add(new Issue(loc, "required", "is required"));
      }
      return;
    }
    Json v = coerceMany(p.type(), raw);
    List<Issue> issues = b.check ? Wire.validate(p.type(), v, loc, false) : List.of();
    b.issues.addAll(issues);
    if (issues.isEmpty()) {
      // #if conditional
      b.canonical.put(p.name(), Canon.scalars(p.type(), v, true));
      // #endif
      // #if audit
      b.prepared.put(p.name(), v);
      // #endif
      b.values.put(p.name(), v);
    }
  }

  private static void bindQueryObject(EndpointSpec.Param p, Map<String, List<String>> query, Bound b) {
    Schema s = p.type().resolve();
    if (s.kind != Schema.Kind.OBJECT) {
      return;
    }
    Map<String, Json> wire = new LinkedHashMap<>();
    for (Schema.Field f : s.fields) {
      // #if derived
      if (s.derives(f.wire())) {
        continue;
      }
      // #endif
      List<String> raw = query.get(f.wire());
      if (raw != null) {
        wire.put(f.wire(), coerceMany(f.type(), raw));
      }
    }
    Json obj = new Json.Obj(wire);
    List<Issue> issues = b.check ? Wire.validate(p.type(), obj, p.location(), true) : List.of();
    b.issues.addAll(issues);
    if (issues.isEmpty()) {
      // #if derived
      Json prepared = Derive.input(p.type(), Wire.prepare(p.type(), obj, Wire.Mode.REQUEST), p.location());
      // #endif
      // #if no_derived_conditional
      b.canonical.put(p.name(), Canon.scalars(p.type(), Wire.prepare(p.type(), obj, Wire.Mode.REQUEST), true));
      // #endif
      // #if derived_conditional
      b.canonical.put(p.name(), Canon.scalars(p.type(), prepared, true));
      // #endif
      // #if no_derived
      b.values.put(p.name(), Wire.fillReadonly(p.type(), Wire.prepare(p.type(), obj, Wire.Mode.REQUEST)));
      // #endif
      // #if derived
      b.values.put(p.name(), Wire.fillReadonly(p.type(), prepared));
      // #endif
      // #if audit_plain_values
      b.prepared.put(p.name(), Wire.prepare(p.type(), obj, Wire.Mode.REQUEST));
      // #endif
      // #if audit_derived
      b.prepared.put(p.name(), prepared);
      // #endif
    }
  }

  private static void bindBody(EndpointSpec.Param p, VeldRequest req, Bound b) {
    String text = req.body();
    Json raw = null;
    boolean badJson = false;
    if (text != null && !text.isBlank()) {
      try {
        raw = Json.parse(text);
      } catch (Json.ParseException e) {
        badJson = true;
        b.issues.add(new Issue("body", "json", "body is not valid JSON"));
      }
    }
    if (raw == null) {
      if (!p.optional() && !badJson) {
        b.issues.add(new Issue("body", "required", "is required"));
      }
      return;
    }
    List<Issue> issues = b.check ? Wire.validate(p.type(), raw, "body", true) : List.of();
    b.issues.addAll(issues);
    if (issues.isEmpty()) {
      // #if derived
      Json prepared = Derive.input(p.type(), Wire.prepare(p.type(), raw, Wire.Mode.REQUEST), p.location());
      // #endif
      // #if no_derived_conditional
      b.canonical.put(p.name(), Canon.scalars(p.type(), Wire.prepare(p.type(), raw, Wire.Mode.REQUEST), true));
      // #endif
      // #if derived_conditional
      b.canonical.put(p.name(), Canon.scalars(p.type(), prepared, true));
      // #endif
      // #if no_derived
      b.values.put(p.name(), Wire.fillReadonly(p.type(), Wire.prepare(p.type(), raw, Wire.Mode.REQUEST)));
      // #endif
      // #if derived
      b.values.put(p.name(), Wire.fillReadonly(p.type(), prepared));
      // #endif
      // #if audit_plain_values
      b.prepared.put(p.name(), Wire.prepare(p.type(), raw, Wire.Mode.REQUEST));
      // #endif
      // #if audit_derived
      b.prepared.put(p.name(), prepared);
      // #endif
    }
  }

  private static Json coerceMany(Schema s, List<String> raw) {
    Schema t = s.resolve();
    if (t.kind == Schema.Kind.LIST) {
      List<Json> items = new ArrayList<>();
      for (String x : raw) {
        items.add(coerce(t.of, x));
      }
      return Json.array(items);
    }
    return coerce(s, raw.get(0));
  }

  private static Json coerce(Schema s, String raw) {
    Schema t = s.resolve();
    if ((t.kind == Schema.Kind.INT || t.kind == Schema.Kind.FLOAT) && NUMBER.matcher(raw).matches()) {
      return Json.of(Double.parseDouble(raw));
    }
    if (t.kind == Schema.Kind.BOOL) {
      if (raw.equals("true")) {
        return Json.of(true);
      }
      if (raw.equals("false")) {
        return Json.of(false);
      }
    }
    return Json.of(raw);
  }

  /** Parses a raw query string; keys and values are percent-decoded, {@code +} is a space. */
  static Map<String, List<String>> parseQuery(String qs) {
    Map<String, List<String>> out = new LinkedHashMap<>();
    if (qs == null) {
      return out;
    }
    for (String pair : qs.split("&")) {
      if (pair.isEmpty()) {
        continue;
      }
      int eq = pair.indexOf('=');
      String k = decode((eq < 0 ? pair : pair.substring(0, eq)).replace('+', ' '));
      String v = decode((eq < 0 ? "" : pair.substring(eq + 1)).replace('+', ' '));
      if (k != null && v != null) {
        out.computeIfAbsent(k, x -> new ArrayList<>()).add(v);
      }
    }
    return out;
  }

  /** Percent-decodes UTF-8, or returns {@code null} when the text is malformed. */
  private static String decode(String s) {
    if (s.indexOf('%') < 0) {
      return s;
    }
    ByteArrayOutputStream bytes = new ByteArrayOutputStream();
    for (int i = 0; i < s.length(); i++) {
      char c = s.charAt(i);
      if (c != '%') {
        byte[] raw = String.valueOf(c).getBytes(StandardCharsets.UTF_8);
        if (Character.isHighSurrogate(c) && i + 1 < s.length()) {
          raw = s.substring(i, i + 2).getBytes(StandardCharsets.UTF_8);
          i++;
        }
        bytes.write(raw, 0, raw.length);
        continue;
      }
      if (i + 2 >= s.length()) {
        return null;
      }
      int hi = Character.digit(s.charAt(i + 1), 16);
      int lo = Character.digit(s.charAt(i + 2), 16);
      if (hi < 0 || lo < 0) {
        return null;
      }
      bytes.write(hi * 16 + lo);
      i += 2;
    }
    try {
      return StandardCharsets.UTF_8.newDecoder()
          .onMalformedInput(CodingErrorAction.REPORT)
          .onUnmappableCharacter(CodingErrorAction.REPORT)
          .decode(ByteBuffer.wrap(bytes.toByteArray()))
          .toString();
    } catch (CharacterCodingException e) {
      return null;
    }
  }
}
