import Foundation

/// Swift adapter for the shared corpus in `tests/bindings-conformance`.
///
/// Reads newline-delimited case IDs from the file named by the only argument and
/// writes one JSON record per line. Standard output is protocol data only.
@main
struct Adapter {
  struct Record: Encodable {
    let `case`: String
    let result: JSON
  }

  static func main() async {
    let arguments = CommandLine.arguments
    guard arguments.count == 2 else {
      fail("usage: bindings-conformance CASE_IDS_PATH", code: 2)
    }
    var current = "startup"
    do {
      let ids = try String(contentsOf: URL(fileURLWithPath: arguments[1]), encoding: .utf8)
      for id in ids.split(separator: "\n") {
        current = String(id)
        let record = Record(case: current, result: try await observe(current))
        var line = try JSONEncoder().encode(record)
        line.append(contentsOf: Array("\n".utf8))
        FileHandle.standardOutput.write(line)
      }
    } catch {
      fail("swift conformance adapter (\(current)): \(error)", code: 1)
    }
  }

  private static func fail(_ message: String, code: Int32) -> Never {
    FileHandle.standardError.write(Data("\(message)\n".utf8))
    exit(code)
  }
}
