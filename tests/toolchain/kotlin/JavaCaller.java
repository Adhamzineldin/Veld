import gen.ca.orders.CreateOrder;
import gen.ca.orders.CreateOrderRequest;
import gen.ca.orders.GetOrderRequest;
import gen.ca.orders.Order;
import gen.ca.orders.OrderItem;
import gen.ca.orders.OrdersClient;
import gen.ca.orders.Status;
import gen.ca.runtime.ClientOptions;
import gen.ca.runtime.Veld;
import gen.ca.veld.NotFound;
import java.util.List;
import java.util.UUID;

/** The generated Kotlin client from Java: {@code java JavaCaller.java <url>}. */
public final class JavaCaller {
  private JavaCaller() {}

  public static void main(String[] args) {
    OrdersClient orders = new OrdersClient(new ClientOptions(args[0], () -> "good"));
    CreateOrder body = new CreateOrder(UUID.randomUUID(), List.of(new OrderItem("ABC-1", 2)), "from Java", null);
    Order made = orders.createOrderBlocking(new CreateOrderRequest(body, null));
    Order read = orders.getOrderBlocking(new GetOrderRequest(made.getId()));
    if (!Veld.same(made, read) || read.getStatus() != Status.PENDING || !"from Java".equals(read.getNote())) {
      throw new AssertionError(read);
    }
    if (!OrderItem.Companion.validate(new OrderItem("bad", 0)).get(0).getCode().equals("pattern")) {
      throw new AssertionError("validate");
    }
    try {
      orders.getOrderBlocking(new GetOrderRequest(UUID.randomUUID()));
      throw new AssertionError("no error");
    } catch (NotFound e) {
      if (e.getStatus() != 404 || !"order".equals(e.getData().getResource())) throw new AssertionError(e);
    }
    System.out.println("java caller ok");
  }
}
