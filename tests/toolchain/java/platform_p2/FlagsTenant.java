package veldtest;

import gen.b.flags_tenant.flags_tenant.Room;
import gen.b.flags_tenant.flags_tenant.User;
import gen.b.flags_tenant.server.BookRoomFacts;
import gen.b.flags_tenant.server.BookRoomRequest;
import gen.b.flags_tenant.server.RoomsFactLoaders;
import gen.b.flags_tenant.server.RoomsHandler;
import gen.b.flags_tenant.server.RoomsHooks;
import gen.b.flags_tenant.server.RoomsService;
import gen.b.runtime.Flags;
import gen.b.runtime.RequestContext;
import gen.b.runtime.VeldHandler;
import gen.b.runtime.VeldRequest;
import gen.b.runtime.VeldResponse;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.UUID;
import java.util.concurrent.CopyOnWriteArrayList;

/**
 * The tenant of the flag context (spec/platform.md section 11): the provider is asked with the
 * caller's tenant text, the text the tenant check compares (a {@code uuid} in lower case), and with
 * no tenant for a caller that has none. Against {@code
 * tests/toolchain/contract/platform_p2/flags_tenant.veld}. Prints {@code OK}.
 */
public final class FlagsTenant {
  private FlagsTenant() {}

  private static final UUID ID = UUID.fromString("00000000-0000-4000-8000-000000000001");
  private static final UUID TENANT = UUID.fromString("00000000-0000-4000-8000-0000000000ab");

  private static void check(boolean ok, String what) {
    if (!ok) {
      throw new AssertionError(what);
    }
  }

  public static void main(String[] args) {
    List<Flags.Context> contexts = new CopyOnWriteArrayList<>();
    RoomsService service = new RoomsService() {
      @Override
      public Room bookRoom(BookRoomRequest request, BookRoomFacts facts, RequestContext ctx) {
        return facts.room();
      }
    };
    RoomsFactLoaders loaders = new RoomsFactLoaders() {
      @Override
      public Optional<Room> room(UUID key, RequestContext ctx) {
        return Optional.of(new Room(ID, true));
      }
    };
    Flags.Provider provider = (name, context) -> {
      contexts.add(context);
      return true;
    };
    VeldHandler handler = RoomsHandler.create(
        service,
        loaders,
        new RoomsHooks(
            (token, ctx) -> new User(ID, token.equals("none") ? null : UUID.fromString(token)), provider));

    call(handler, TENANT.toString().toUpperCase(java.util.Locale.ROOT));
    call(handler, "none");
    check(contexts.size() == 2, "one reading per request: " + contexts.size());
    check(
        TENANT.toString().equals(contexts.get(0).tenant()),
        "the tenant is the caller's tenant text: " + contexts.get(0).tenant());
    check(contexts.get(1).tenant() == null, "a caller without a tenant has none: " + contexts.get(1).tenant());
    check(contexts.get(0).operation() != null, "the operation is still there");
    System.out.println("OK");
  }

  private static void call(VeldHandler handler, String token) {
    VeldResponse answer = handler
        .handle(new VeldRequest(
            "POST", "/rooms/" + ID + "/book", "", Map.of("authorization", List.of("Bearer " + token)), null, null))
        .orElseThrow(() -> new AssertionError("no route"));
    check(answer.status() == 201, "answered 201, got " + answer.status() + " " + answer.body());
  }
}
