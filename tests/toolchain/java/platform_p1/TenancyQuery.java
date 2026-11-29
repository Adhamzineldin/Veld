package veldtest;

import gen.b.runtime.Json;
import gen.b.runtime.RequestContext;
import gen.b.runtime.RuleWalk;
import gen.b.runtime.VeldHandler;
import gen.b.runtime.VeldRequest;
import gen.b.runtime.VeldResponse;
import gen.b.tenancyq.server.FinderHandler;
import gen.b.tenancyq.server.FinderHooks;
import gen.b.tenancyq.server.FinderService;
import gen.b.tenancyq.server.ListRequest;
import gen.b.tenancyq.tenancyq.Filter;
import gen.b.tenancyq.tenancyq.Room;
import gen.b.tenancyq.tenancyq.User;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.CopyOnWriteArrayList;

/**
 * A {@code @tenant} member of a query object (spec/platform.md sections 3 and 9.1) over the real
 * entry point, against {@code tests/toolchain/contract/platform_p1/tenancy_query.veld}: a query that
 * lacks the member is not a {@code 422} and the handler sees none, one that carries it is kept as
 * received and validated like any member (a value that is not a uuid is a {@code 422}), the
 * application sets the tenant from the caller, and a value of another tenant in the answer is never
 * sent ({@code 500}, one event). Prints {@code OK}.
 */
public final class TenancyQuery {
  private TenancyQuery() {}

  private static final UUID MINE = UUID.fromString("00000000-0000-4000-8000-0000000000aa");
  private static final UUID THEIRS = UUID.fromString("00000000-0000-4000-8000-0000000000bb");
  private static final UUID CALLER = UUID.fromString("00000000-0000-4000-8000-0000000000c1");
  private static final UUID ID = UUID.fromString("00000000-0000-4000-8000-000000000001");

  private static volatile Filter seen;
  private static volatile int calls;

  /** What {@code Wire.fillReadonly} gives a record whose request lacked the member (spec/targets/java.md 2). */
  private static final UUID PLACEHOLDER = new UUID(0L, 0L);

  /** The handler answers one room: in the tenant the query carried, else in the caller's. */
  private static final class Impl implements FinderService {
    @Override
    public List<Room> list(ListRequest request, RequestContext ctx) {
      calls++;
      seen = request.query();
      UUID given = request.query().tenantId();
      UUID tenant = !PLACEHOLDER.equals(given) ? given : ((User) ctx.principal()).tenantId();
      String title = request.query().title() != null ? request.query().title() : "none";
      return List.of(new Room(ID, tenant, title));
    }
  }

  private static void check(boolean ok, String what) {
    if (!ok) {
      throw new AssertionError(what);
    }
  }

  private static VeldHandler handler(List<RuleWalk.Event> events, List<Throwable> errors) {
    FinderHooks hooks = new FinderHooks((token, ctx) -> new User(CALLER, MINE))
        .onRuleViolation(events::add)
        .onError((e, ctx) -> errors.add(e));
    return FinderHandler.create(new Impl(), hooks);
  }

  private static VeldResponse get(VeldHandler handler, String query) {
    Map<String, List<String>> headers = new LinkedHashMap<>();
    headers.put("authorization", List.of("Bearer mine"));
    return handler
        .handle(new VeldRequest("GET", "/finder", query, headers, null, null))
        .orElseThrow(() -> new AssertionError("no route GET /finder"));
  }

  public static void main(String[] args) {
    List<RuleWalk.Event> events = new CopyOnWriteArrayList<>();
    List<Throwable> errors = new ArrayList<>();
    VeldHandler handler = handler(events, errors);

    // A query without the member: not a 422, and the handler sees none.
    VeldResponse lacking = get(handler, "title=a");
    check(lacking.status() == 200, "a query without the tenant member is not a 422: " + lacking.status() + " " + lacking.body());
    // Java has no absent member of a record: the generated record holds a placeholder that no code
    // reads (spec/targets/java.md section 2), never a value the caller wrote.
    check(calls == 1 && PLACEHOLDER.equals(seen.tenantId()), "the handler sees no tenant: " + seen);
    check("a".equals(seen.title()), "the other member is read");
    check(MINE.toString().equals(Json.parse(lacking.body()).asArray().items().get(0).asObject().get("tenantId").asString()),
        "the application sets the tenant from the caller");

    // A query that carries the caller's own tenant: kept as received, answered. The rule of `Filter`
    // reads the tenant and is false for any value: it is skipped for a request (9.1), so no 422.
    VeldResponse own = get(handler, "tenantId=" + MINE + "&title=b");
    check(own.status() == 200, "the caller's own tenant: " + own.status() + " " + own.body());
    check(MINE.equals(seen.tenantId()), "a member the query carries is kept as received");

    // A query that carries another tenant: kept as received (no rule reads it), and what is answered
    // in that tenant is never sent.
    events.clear();
    VeldResponse other = get(handler, "tenantId=" + THEIRS + "&title=c");
    check(THEIRS.equals(seen.tenantId()), "the other tenant reaches the handler as received");
    check(other.status() == 500, "a value of another tenant is never sent: " + other.status() + " " + other.body());
    check(other.body() == null || !other.body().contains(THEIRS.toString()), "nothing of the other tenant in the body");
    check(events.size() == 1, "one violation event: " + events);

    // Validated like any member: a value that is not a uuid is a 422 and the handler is not called.
    int before = calls;
    VeldResponse bad = get(handler, "tenantId=nope");
    check(bad.status() == 422, "a tenant member that is not a uuid is validated: " + bad.status());
    check(calls == before, "the handler is not called");
    check(errors.isEmpty(), "no hook failed: " + errors);
    System.out.println("OK");
  }
}
