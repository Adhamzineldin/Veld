package veldtest;

import gen.b.runtime.MemorySagaStore;
import gen.b.runtime.SagaHooks;
import gen.b.runtimeconfig.GenBClients;
import gen.b.runtimeconfig.GenBRuntime;
import gen.b.shop.server.ShopHooks;
import gen.b.shop.server.ShopService;
import org.springframework.boot.SpringApplication;
import org.springframework.boot.autoconfigure.SpringBootApplication;
import org.springframework.context.annotation.Bean;

/**
 * The Spring application of the saga test: the generated adapter around the {@code Shop} server of
 * tests/toolchain/contract/sagas/shop.veld. A saga endpoint has no method in {@code ShopService}, so
 * the service bean is empty; the orchestrator has a memory store and clients that point nowhere (the
 * test sends requests the pipeline refuses before the first step).
 */
@SpringBootApplication(scanBasePackages = {"veldtest", "gen.b.adapters"})
public class SpringSagasApp {
  public static void main(String[] args) {
    SpringApplication.run(SpringSagasApp.class, args);
  }

  @Bean
  ShopService shopService() {
    return new ShopService() {};
  }

  @Bean
  ShopHooks shopHooks() {
    GenBClients clients = GenBClients.create(GenBRuntime.builder().shopUrl("http://127.0.0.1:1").build());
    return new ShopHooks(
        (token, ctx) -> token,
        (principal, ctx) -> String.valueOf(principal),
        new SagaHooks<GenBClients>(new MemorySagaStore(), clients));
  }
}
