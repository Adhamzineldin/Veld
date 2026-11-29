package veldtest;

import gen.b.runtime.MemorySagaStore;
import gen.b.runtime.SagaHooks;
import gen.b.runtime.SagaOptions;
import gen.b.runtime.SagaState;
import gen.b.runtime.SagaStore;
import gen.b.runtime.Sagas;
import gen.b.runtime.VeldHandler;
import gen.b.runtimeconfig.GenBClients;
import gen.b.shop.server.ShopHandler;
import gen.b.shop.server.ShopHooks;
import gen.b.shop.server.ShopSagas;
import gen.b.shop.server.ShopService;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;

/**
 * The gate of spec/platform.md section 21, with the memory store and real HTTP between the services:
 * the orchestrator is stopped after every save and resumed, for a saga that completes and for sagas
 * that fail at each step, and every run ends {@code COMPLETED} or {@code COMPENSATED} with each call's
 * effect present once or undone once. Two resumers on one store do not double an effect. A stop is a
 * process that dies: an {@link Error} unwinds the orchestrator at the save (nothing in the runtime
 * catches an {@code Error}), so the saga stays where it was saved; the "restart" is a second store
 * object over the same data (another process) and {@code ShopSagas.resume}. Prints {@code OK}.
 */
public final class SagaResume {
  private SagaResume() {}

  /** The process dies. */
  private static final class Died extends Error {
    private static final long serialVersionUID = 1L;

    Died() {
      super("the process was stopped", null, false, false);
    }
  }

  /** The data of the store is shared; each "process" has a view of its own that can be told to die after its n-th save. */
  private static final class Process implements SagaStore {
    private final MemorySagaStore data;
    private final int dieAfter;
    private int saves;
    volatile boolean died;

    Process(MemorySagaStore data, int dieAfter) {
      this.data = data;
      this.dieAfter = dieAfter;
    }

    private synchronized void counted() {
      saves += 1;
      if (saves == dieAfter) {
        died = true;
        throw new Died();
      }
    }

    @Override
    public Created create(SagaState state) throws Exception {
      Created made = data.create(state);
      if (made == Created.CREATED) {
        counted();
      }
      return made;
    }

    @Override
    public void save(SagaState state) throws Exception {
      data.save(state);
      counted();
    }

    @Override
    public SagaState load(String id) throws Exception {
      return data.load(id);
    }

    @Override
    public List<SagaState> unfinished(int limit) throws Exception {
      return data.unfinished(limit);
    }

    @Override
    public boolean claim(String id, String owner, long untilMs) throws Exception {
      return data.claim(id, owner, untilMs);
    }
  }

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

  private static ShopHooks hooksOf(SagaStore store, String url, List<SagaState> stuck) {
    SagaHooks<GenBClients> sagas = SagaSteps.sagaHooks(store, url, stuck)
        .withOptions(SagaOptions.defaults().withOwner("process-" + UUID.randomUUID()));
    return SagaSteps.shopHooks(sagas);
  }

  private static void configure(SagaSteps.Ledger ledger, String failure) {
    ledger.failHold = failure.equals("hold");
    ledger.failCharge = failure.equals("charge");
    ledger.failConfirm = failure.equals("confirm");
  }

  /** One run: stopped after the {@code n}-th save ({@code 0}: never), then resumed. Answers whether the run reached the stop. */
  private static boolean run(String failure, int n) throws Exception {
    SagaSteps.Ledger ledger = new SagaSteps.Ledger();
    configure(ledger, failure);
    try (SagaSteps.Running steps = SagaSteps.serve(ledger)) {
      MemorySagaStore data = new MemorySagaStore();
      Process first = new Process(data, n);
      List<SagaState> stuck = Collections.synchronizedList(new ArrayList<>());
      VeldHandler handler = ShopHandler.create(new ShopService() {}, hooksOf(first, steps.url, stuck), SagaSteps.runtime());
      try {
        // A stop in the saga's own thread is answered 500 (reported to onError); one in this thread unwinds it.
        SagaSteps.book(handler, "alice", "k-1", "r-1", 100);
      } catch (Died stopped) {
        // The process died in the request thread (the save that created the saga).
      }
      String id = Sagas.sagaId("alice", "k-1");
      String where = "stop after save " + n + " (" + failure + ")";
      if (first.died) {
        // Another process takes over the saga that was left. After the last save there is nothing to
        // take over: the state is already COMPLETED or COMPENSATED.
        SagaState left = data.load(id);
        boolean unfinished = left != null && !left.status.ended();
        Process second = new Process(data, 0);
        Sagas.Report report = ShopSagas.resume(hooksOf(second, steps.url, stuck));
        equal(unfinished ? List.of(id) : List.of(), report.resumed(), where);
      }
      SagaState state = data.load(id);
      check(state != null, where);
      check(state.status.ended() && state.status != SagaState.Status.STUCK, where + ": " + state.status);
      check(stuck.isEmpty(), where + ": stuck");
      // Each effect is present once, or undone once: the balance is zero when it failed, one of each when it did not.
      boolean done = failure.equals("none");
      equal(done ? List.of(1, 1) : List.of(0, 0), List.of(ledger.openRooms(), ledger.openCharged()), where);
      check(
          ledger.holds.size() <= 1
              && ledger.charges.size() <= 1
              && ledger.releases.size() <= 1
              && ledger.refunds.size() <= 1,
          where + ": an effect was doubled");
      equal(done ? 1 : 0, ledger.confirms.size(), where);
      equal(done ? SagaState.Status.COMPLETED : SagaState.Status.COMPENSATED, state.status, where);
      return first.died;
    }
  }

  private static void everyStop() throws Exception {
    for (String failure : new String[] {"none", "hold", "charge", "confirm"}) {
      int stops = 0;
      for (int n = 1; run(failure, n); n++) {
        stops += 1;
      }
      check(stops >= 2, failure + ": the run saves more than once");
    }
  }

  /** Two processes resume one saga that was left: one of them takes it, the effects are not doubled. */
  private static void twoResumers() throws Exception {
    SagaSteps.Ledger ledger = new SagaSteps.Ledger();
    try (SagaSteps.Running steps = SagaSteps.serve(ledger)) {
      MemorySagaStore data = new MemorySagaStore();
      List<SagaState> stuck = Collections.synchronizedList(new ArrayList<>());
      // The process dies after the save that follows the first step.
      Process first = new Process(data, 2);
      VeldHandler handler = ShopHandler.create(new ShopService() {}, hooksOf(first, steps.url, stuck), SagaSteps.runtime());
      SagaSteps.book(handler, "alice", "k-1", "r-1", 100);
      check(first.died, "the first process died");
      List<CompletableFuture<Sagas.Report>> reports = new ArrayList<>();
      for (int i = 0; i < 2; i++) {
        Process p = new Process(data, 0);
        reports.add(CompletableFuture.supplyAsync(() -> {
          try {
            return ShopSagas.resume(hooksOf(p, steps.url, stuck));
          } catch (Exception e) {
            throw new IllegalStateException(e);
          }
        }));
      }
      List<Integer> resumed = new ArrayList<>();
      for (CompletableFuture<Sagas.Report> r : reports) {
        resumed.add(r.get(30, TimeUnit.SECONDS).resumed().size());
      }
      Collections.sort(resumed);
      equal(List.of(0, 1), resumed, "one resumer takes the saga, the other leaves it alone");
      equal(List.of(1, 1), List.of(ledger.openRooms(), ledger.openCharged()), "what is open");
      equal(List.of(1, 1, 1), List.of(ledger.holds.size(), ledger.charges.size(), ledger.confirms.size()), "effects");
      SagaState state = data.load(Sagas.sagaId("alice", "k-1"));
      equal(SagaState.Status.COMPLETED, state.status, "state");
    }
  }

  public static void main(String[] args) throws Exception {
    everyStop();
    twoResumers();
    System.out.println("OK");
  }
}
