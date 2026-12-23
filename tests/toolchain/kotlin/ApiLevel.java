import java.io.File;
import java.io.FileInputStream;
import java.io.InputStream;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.TreeSet;
import org.codehaus.mojo.animal_sniffer.ClassListBuilder;
import org.codehaus.mojo.animal_sniffer.SignatureChecker;
import org.codehaus.mojo.animal_sniffer.logging.Logger;

/**
 * Compares the compiled client with the API of an Android release: {@code signature jar...}.
 * Prints every class, method and field that the jars called {@code generated*} use and that release
 * does not have.
 */
public class ApiLevel {
  /** The compiler of Android turns lambdas into classes, so these calls never reach a device. */
  private static final String LAMBDAS = "java.lang.invoke.LambdaMetafactory";

  public static void main(String[] args) throws Exception {
    Set<String> missing = new TreeSet<>();
    Logger log = new Logger() {
      @Override public void info(String message) {}
      @Override public void info(String message, Throwable t) {}
      @Override public void debug(String message) {}
      @Override public void debug(String message, Throwable t) {}
      @Override public void warn(String message) { missing.add(message); }
      @Override public void warn(String message, Throwable t) { missing.add(message); }
      @Override public void error(String message) { missing.add(message); }
      @Override public void error(String message, Throwable t) { missing.add(message + ": " + t); }
    };
    ClassListBuilder own = new ClassListBuilder(log);
    for (int i = 1; i < args.length; i++) own.process(new File(args[i]));
    Set<String> known = new HashSet<>(own.getPackages());
    try (InputStream signature = new FileInputStream(args[0])) {
      SignatureChecker checker = new SignatureChecker(signature, known, log);
      checker.setSourcePath(List.of());
      for (int i = 1; i < args.length; i++) {
        File jar = new File(args[i]);
        if (jar.getName().startsWith("generated")) checker.process(jar);
      }
    }
    missing.removeIf(m -> m.contains(LAMBDAS));
    for (String m : missing) System.out.println(m);
    System.out.println("checked, " + missing.size() + " missing");
  }
}
