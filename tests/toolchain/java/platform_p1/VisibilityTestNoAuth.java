package veldtest;

import gen.b.runtime.Json;
import gen.b.runtime.RequestContext;
import gen.b.runtime.VeldHandler;
import gen.b.runtime.VeldRequest;
import gen.b.runtime.VeldResponse;
import gen.b.visibility.server.NoticesHooks;
import gen.b.visibility.server.NoticesService;
import gen.b.visibility.server.NoticesTestHandler;
import gen.b.visibility.server.PublicBookingRequest;
import gen.b.visibility.visibility.Booking;
import gen.b.visibility.visibility.Guest;
import java.time.Instant;
import java.util.List;
import java.util.Map;
import java.util.UUID;

/**
 * The test handler and {@code @auth(none)} (spec/platform.md 9.2): an endpoint without authentication
 * has no caller in the test handler either, so a {@code Veld-Test-Principal} sent to it is ignored
 * and the {@code @visible} fields that name the caller are hidden, as in production. Generated with
 * {@code testing = true} from {@code tests/toolchain/contract/platform_p1/visibility.veld}
 * ({@code Notices} is its service without a caller). Prints {@code OK}.
 */
public final class VisibilityTestNoAuth {
  private VisibilityTestNoAuth() {}

  private static final UUID ID = UUID.fromString("00000000-0000-4000-8000-000000000001");

  public static void main(String[] args) {
    NoticesService notices = new NoticesService() {
      @Override
      public Booking publicBooking(PublicBookingRequest request, RequestContext ctx) {
        return new Booking(ID, new Guest(ID, "Guest", "+1"), 1, Instant.parse("2026-06-10T12:00:00Z"), "n", "r", "e");
      }
    };
    VeldHandler handler = NoticesTestHandler.create(notices, new NoticesHooks());
    String support = "{\"id\":\"" + ID + "\",\"roles\":[\"support\"]}";
    Map<String, List<String>> headers = Map.of("Veld-Test-Principal", List.of(support));
    VeldResponse answer = handler
        .handle(new VeldRequest("GET", "/notices/" + ID, null, headers, null, null))
        .orElseThrow(() -> new AssertionError("no route"));
    check(answer.status() == 200, "the endpoint answers 200, got " + answer.status());
    Json.Obj body = Json.parse(answer.body()).asObject();
    check(body.get("note") == null, "a Veld-Test-Principal is ignored: the support note stays hidden");
    check(
        body.get("guest").asObject().get("phone") == null,
        "a Veld-Test-Principal is ignored: the guest's phone stays hidden");
    System.out.println("OK");
  }

  private static void check(boolean ok, String what) {
    if (!ok) {
      throw new AssertionError(what);
    }
  }
}
