package veldtest;

import gen.b.runtime.MemorySagaStore;
import gen.b.runtime.SagaHooks;
import gen.b.runtime.SagaOptions;
import gen.b.runtime.SagaState;
import gen.b.runtime.SagaStore;
import gen.b.runtime.Sagas;
import gen.b.runtime.VeldHandler;
import gen.b.runtime.VeldResponse;
import gen.b.runtimeconfig.GenBClients;
import gen.b.shop.server.ShopHandler;
import gen.b.shop.server.ShopHooks;
import gen.b.shop.server.ShopSagas;
import gen.b.shop.server.ShopService;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/**
 * The gate of spec/platform.md section 21, with the memory store and real HTTP between the services:
 * the orchestrator is stopped after every save and resumed, for a saga that completes and for sagas
 * that fail at each step, and every run ends {@code COMPLETED} or {@code COMPENSATED} with each call's
 * effect present once or undone once. Two resumers on one store do not double an effect. A stop is a
 * process that dies: an {@link Error} unwinds the orchestrator at the save (nothing in the runtime
 * catches an {@code Error}), so the saga stays where it was saved; the "restart" is a second store
 * object over the same data (another process) and {@code ShopSagas.resume}.
 *
 * <p>Every orchestrator holds a claim while it runs (spec/platform.md 18.1 item 13): a resumer leaves
 * a saga that a live orchestrator runs, one that holds an old listing leaves a saga that has ended,
 * and an orchestrator whose renewal is refused stops at once and saves nothing more. A process that
 * dies takes its claims with it (its lease lapses), which {@code Process} models by giving them up
 * when it dies. Prints {@code OK}.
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
  private static class Process implements SagaStore {
    private final MemorySagaStore data;
    private final int dieAfter;
    private int saves;
    volatile boolean died;
    /** How many times a claim was asked for, and how many of them were granted. */
    int claims;
    int granted;
    /** From this claim on (1 is the first) the store refuses every claim: {@code 0} never. */
    int refuseFrom;
    private final Map<String, String> held = new HashMap<>();

    Process(MemorySagaStore data, int dieAfter) {
      this.data = data;
      this.dieAfter = dieAfter;
    }

    synchronized int saves() {
      return saves;
    }

    private synchronized void counted() throws Exception {
      saves += 1;
      if (saves == dieAfter) {
        // The process dies, and its leases lapse.
        for (Map.Entry<String, String> lease : held.entrySet()) {
          data.claim(lease.getKey(), lease.getValue(), 0L);
        }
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
    public synchronized boolean claim(String id, String owner, long untilMs) throws Exception {
      claims += 1;
      if (refuseFrom > 0 && claims >= refuseFrom) {
        return false;
      }
      boolean ok = data.claim(id, owner, untilMs);
      if (ok) {
        granted += 1;
        held.put(id, owner);
      }
      return ok;
    }
  }

  /** A process whose listing of unfinished sagas is an old one. */
  private static final class StaleListing extends Process {
    private final List<SagaState> listing;

    StaleListing(MemorySagaStore data, List<SagaState> listing) {
      super(data, 0);
      this.listing = listing;
    }

    @Override
    public List<SagaState> unfinished(int limit) {
      return listing;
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
    return hooksOf(store, url, stuck, "process-" + UUID.randomUUID());
  }

  private static ShopHooks hooksOf(SagaStore store, String url, List<SagaState> stuck, String owner) {
    SagaHooks<GenBClients> sagas =
        SagaSteps.sagaHooks(store, url, stuck).withOptions(SagaOptions.defaults().withOwner(owner));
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

  /** A resumer that holds an old listing, after the orchestrator that ran the saga has finished it: it does nothing. */
  private static void staleListing() throws Exception {
    SagaSteps.Ledger ledger = new SagaSteps.Ledger();
    try (SagaSteps.Running steps = SagaSteps.serve(ledger)) {
      MemorySagaStore data = new MemorySagaStore();
      List<SagaState> stuck = Collections.synchronizedList(new ArrayList<>());
      Process first = new Process(data, 2);
      VeldHandler handler = ShopHandler.create(new ShopService() {}, hooksOf(first, steps.url, stuck), SagaSteps.runtime());
      SagaSteps.book(handler, "alice", "k-1", "r-1", 100);
      check(first.died, "the first process died");
      String id = Sagas.sagaId("alice", "k-1");
      List<SagaState> listing = data.unfinished(100);
      equal(1, listing.size(), "the saga was left running");
      // Another process finishes it. Its lease ends afterwards (the time passes), so the old listing can claim it.
      Sagas.Report finisher = ShopSagas.resume(hooksOf(new Process(data, 0), steps.url, stuck, "finisher"));
      equal(List.of(id), finisher.resumed(), "the finisher");
      data.claim(id, "finisher", 0L);
      String before = data.load(id).copy().status.wire() + data.load(id).answer;
      List<Integer> effects = List.of(ledger.holds.size(), ledger.charges.size(), ledger.confirms.size(), ledger.seen.size());
      StaleListing late = new StaleListing(data, listing);
      Sagas.Report report = ShopSagas.resume(hooksOf(late, steps.url, stuck));
      equal(List.of(), report.resumed(), "a saga that has ended is left alone");
      equal(1, report.skipped(), "skipped");
      equal(1, late.granted, "the claim was granted: it is the reload that left the saga alone");
      equal(0, late.saves(), "nothing was saved");
      equal(before, data.load(id).status.wire() + data.load(id).answer, "the saga");
      equal(
          effects,
          List.of(ledger.holds.size(), ledger.charges.size(), ledger.confirms.size(), ledger.seen.size()),
          "no call was made");
    }
  }

  /** A resumer meets a saga that a live orchestrator is running (it is in the middle of a call): it leaves it alone. */
  private static void liveOrchestrator() throws Exception {
    SagaSteps.Ledger ledger = new SagaSteps.Ledger();
    try (SagaSteps.Running steps = SagaSteps.serve(ledger)) {
      MemorySagaStore data = new MemorySagaStore();
      List<SagaState> stuck = Collections.synchronizedList(new ArrayList<>());
      CountDownLatch gate = new CountDownLatch(1);
      ledger.gate = gate;
      VeldHandler handler = ShopHandler.create(new ShopService() {}, hooksOf(new Process(data, 0), steps.url, stuck), SagaSteps.runtime());
      CompletableFuture<VeldResponse> request = CompletableFuture.supplyAsync(() -> SagaSteps.book(handler, "alice", "k-1", "r-1", 100));
      check(ledger.entered.await(30, TimeUnit.SECONDS), "the call began");
      String id = Sagas.sagaId("alice", "k-1");
      // The saga is RUNNING in the store and a resumer in another process sees it, but the starter holds the claim.
      Process other = new Process(data, 0);
      Sagas.Report report = ShopSagas.resume(hooksOf(other, steps.url, stuck));
      equal(List.of(), report.resumed(), "one saga is run by one orchestrator at a time");
      equal(1, report.skipped(), "skipped");
      equal(0, other.granted, "granted");
      gate.countDown();
      equal(201, request.get(30, TimeUnit.SECONDS).status(), "the answer");
      equal(SagaState.Status.COMPLETED, data.load(id).status, "state");
      equal(List.of(1, 1, 1), List.of(ledger.holds.size(), ledger.charges.size(), ledger.confirms.size()), "effects");
    }
  }

  /** An orchestrator whose renewal is refused stops at once: no call, nothing more saved, and the request is told the saga is running. */
  private static void refusedRenewal() throws Exception {
    SagaSteps.Ledger ledger = new SagaSteps.Ledger();
    try (SagaSteps.Running steps = SagaSteps.serve(ledger)) {
      MemorySagaStore data = new MemorySagaStore();
      List<SagaState> stuck = Collections.synchronizedList(new ArrayList<>());
      // The first claim (right after create) is granted; the renewal before the first call is refused.
      Process only = new Process(data, 0);
      only.refuseFrom = 2;
      VeldHandler handler = ShopHandler.create(new ShopService() {}, hooksOf(only, steps.url, stuck), SagaSteps.runtime());
      VeldResponse response = SagaSteps.book(handler, "alice", "k-1", "r-1", 100);
      equal(409, response.status(), "another orchestrator has the saga: the key is still running");
      equal(1, only.saves(), "only the save that created the saga");
      equal(0, ledger.seen.size(), "no call was made");
      SagaState state = data.load(Sagas.sagaId("alice", "k-1"));
      equal(SagaState.Status.RUNNING, state.status, "state");
      for (SagaState.Step step : state.steps) {
        equal(SagaState.StepStatus.PENDING, step.status, step.name);
      }
    }
  }

  public static void main(String[] args) throws Exception {
    everyStop();
    twoResumers();
    staleListing();
    liveOrchestrator();
    refusedRenewal();
    System.out.println("OK");
  }
}
