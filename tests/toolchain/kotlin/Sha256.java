import java.nio.file.Files;
import java.nio.file.Path;
import java.security.MessageDigest;
import java.util.HexFormat;

/** Prints the SHA-256 of a file: {@code java Sha256.java <file>}. */
public final class Sha256 {
  private Sha256() {}

  public static void main(String[] args) throws Exception {
    byte[] content = Files.readAllBytes(Path.of(args[0]));
    System.out.println(HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(content)));
  }
}
