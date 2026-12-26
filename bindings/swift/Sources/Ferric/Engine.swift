import CFerric
import Dispatch
import Foundation
import Synchronization

struct NativeState {
  var handle: OpaquePointer?

  func requireHandle() throws -> OpaquePointer {
    guard let handle else { throw EngineError.closed }
    return handle
  }

  mutating func close() throws {
    guard let handle else { return }
    // A failed ownership-consuming C free can leave lifetime indeterminate.
    // Remove the pointer before calling, so cleanup never retries a stale one.
    self.handle = nil
    try check(ferric_engine_free(handle))
  }
}

/// Mutex owns the non-Sendable opaque pointer. Only owned Sendable results leave
/// its synchronous protected block; no custom unchecked conformance is needed.
final class Storage: Sendable {
  let identity = UUID()
  private let state = Mutex(NativeState())
  private let runAdmission = Mutex(RunAdmissionState())
  private let queue = DispatchQueue(label: "org.ferric-rules.engine", qos: .userInitiated)

  func perform<Result: Sendable>(
    _ operation: @escaping @Sendable (inout NativeState) throws -> Result
  ) async throws -> Result {
    try await enqueue(operation)
  }

  private func enqueue<Result: Sendable>(
    _ operation: @escaping @Sendable (inout NativeState) throws -> Result,
    didEnqueue: (@Sendable () -> Void)? = nil
  ) async throws -> Result {
    try await withCheckedThrowingContinuation { continuation in
      queue.async { [self] in
        do {
          let result = try state.withLock { try operation(&$0) }
          continuation.resume(returning: result)
        } catch {
          continuation.resume(throwing: error)
        }
      }
      didEnqueue?()
    }
  }

  func run(limit: Int?, control: RunControl) async throws -> RunResult {
    let observer = runAdmission.withLock { $0.observer }
    return try await enqueue(
      { [self] state in
        let handle = try state.requireHandle()
        try runAdmission.withLock { admission in
          guard !admission.closing else { throw EngineError.closed }
          admission.active = control
        }
        defer {
          runAdmission.withLock { admission in
            if admission.active === control { admission.active = nil }
          }
          observer?(.finished(control))
        }
        observer?(.admitted(control))
        return try executeNativeRun(handle: handle, limit: limit, control: control) { count, reason in
          observer?(.chunk(control, rulesFired: count, reason: reason))
        }
      },
      didEnqueue: { observer?(.queued(control)) }
    )
  }

  func haltActiveRun() {
    let active = runAdmission.withLock { $0.active }
    active?.requestStop()
  }

  func requestClose() {
    let (active, observer) = runAdmission.withLock { admission in
      admission.closing = true
      return (admission.active, admission.observer)
    }
    active?.requestStop()
    observer?(.closing)
  }

  // Set before scheduling test operations. Capturing one observer per run keeps
  // hooks local to an engine and avoids races between parallel test cases.
  func observeRuns(_ observer: RunObserver?) {
    runAdmission.withLock { $0.observer = observer }
  }

  func scheduleCleanup() {
    requestClose()
    // The queued block retains storage until all earlier work and cleanup
    // finish. Deinitializing an Engine never blocks a UI/cooperative executor.
    queue.async { [self] in
      state.withLock { try? $0.close() }
    }
  }
}

/// A transferable rules engine with serialized, asynchronous native operations.
/// Each operation runs on a dispatch queue, away from cooperative/UI executors.
/// Independent tasks may share this object; individual calls are serialized.
public final class Engine: Sendable {
  let storage: Storage

  private init(storage: Storage) { self.storage = storage }

  deinit { storage.scheduleCleanup() }

  /// Create an empty engine with the default native configuration.
  public static func create() async throws -> Engine {
    try await create(config: EngineConfig())
  }

  /// Create an empty engine with a typed native configuration.
  public static func create(config: EngineConfig) async throws -> Engine {
    let storage = Storage()
    try await storage.perform { state in
      var nativeConfig = try config.nativeConfiguration()
      guard let handle = ferric_engine_new_with_config(&nativeConfig) else {
        try check(FERRIC_ERROR_INTERNAL_ERROR)
        return
      }
      state.handle = handle
    }
    return Engine(storage: storage)
  }

  /// Restore the recommended CBOR snapshot, including its versioned envelope.
  public static func restore(_ data: Data) async throws -> Engine {
    let storage = Storage()
    try await storage.perform { state in
      var handle: OpaquePointer?
      let code = data.withUnsafeBytes { bytes in
        ferric_engine_deserialize_as(
          bytes.baseAddress?.assumingMemoryBound(to: UInt8.self),
          UInt(bytes.count),
          FERRIC_SERIALIZATION_FORMAT_CBOR.rawValue,
          &handle
        )
      }
      try check(code)
      guard let handle else {
        throw EngineError.unsupportedValue("native restore returned no engine")
      }
      state.handle = handle
    }
    return Engine(storage: storage)
  }

  /// Stop an active run between chunks, drain earlier ordinary operations, and
  /// destroy the native engine. Queued runs fail with `EngineError.closed` once
  /// closing begins. Repeated calls succeed, even if the awaiting task is cancelled.
  public func close() async throws {
    storage.requestClose()
    try await storage.perform { try $0.close() }
  }

  /// Load constructs incrementally. Call reset to install named deffacts.
  public func load(_ source: String) async throws {
    try await storage.perform { state in
      let handle = try state.requireHandle()
      try withCString(source) { try check(ferric_engine_load_string(handle, $0), handle: handle) }
    }
  }

  /// Reset working memory and activate the loaded named deffacts.
  public func reset() async throws {
    try await storage.perform { state in
      let handle = try state.requireHandle()
      try check(ferric_engine_reset(handle), handle: handle)
    }
  }

  /// Assert an ordered fact with fully owned typed values.
  ///
  /// It uses the relation of that name which the current module has or imports, or else a
  /// new one of the current module; `A::name` is the relation of module `A`. The name of a
  /// deftemplate that the module sees, a plain name of which the current module sees no
  /// relation while another module has one, and an unknown module throw. `reset()` makes
  /// `MAIN` current.
  @discardableResult
  public func assertFact(_ relation: String, fields: [Value] = []) async throws -> FactID {
    let owner = storage.identity
    return try await storage.perform { state in
      let handle = try state.requireHandle()
      var id: UInt64 = 0
      try withCString(relation) { relation in
        try withNativeValues(fields) { fields in
          try check(
            ferric_engine_assert_ordered(
              handle,
              relation,
              fields.baseAddress,
              UInt(fields.count),
              &id
            ),
            handle: handle
          )
        }
      }
      return FactID(rawValue: id, owner: owner)
    }
  }

  /// Assert a declared template fact. Omitted slots use their native defaults.
  ///
  /// `A::name` is the template of module `A`, however it was declared. A plain name is the
  /// template that was declared with it, or else the one that the current module sees (see
  /// `docs/host-api.md`).
  @discardableResult
  public func assertTemplate(_ name: String, slots: [String: Value] = [:]) async throws -> FactID {
    let owner = storage.identity
    return try await storage.perform { state in
      let handle = try state.requireHandle()
      var id: UInt64 = 0
      let entries = slots.sorted { $0.key < $1.key }
      let names = entries.map(\.key)
      let values = entries.map(\.value)
      // Keep each name's allocation alive for the one native assertion.
      var namesStorage: [UnsafeMutablePointer<CChar>] = []
      defer { for pointer in namesStorage { pointer.deallocate() } }
      for name in names {
        guard !name.utf8.contains(0) else {
          throw EngineError.invalidArgument("slot name contains an embedded NUL")
        }
        let bytes = Array(name.utf8CString)
        let pointer = UnsafeMutablePointer<CChar>.allocate(capacity: bytes.count)
        pointer.initialize(from: bytes, count: bytes.count)
        namesStorage.append(pointer)
      }
      let pointers = namesStorage.map { Optional(UnsafePointer($0)) }
      try withCString(name) { name in
        try withNativeValues(values) { values in
          try pointers.withUnsafeBufferPointer { names in
            try check(
              ferric_engine_assert_template(
                handle,
                name,
                names.baseAddress,
                values.baseAddress,
                UInt(values.count),
                &id
              ),
              handle: handle
            )
          }
        }
      }
      return FactID(rawValue: id, owner: owner)
    }
  }

  /// Retract a fact identified by this engine's assertion or query result.
  public func retract(_ id: FactID) async throws {
    guard id.owner == storage.identity else {
      throw EngineError.invalidArgument("fact identity belongs to a different engine")
    }
    try await storage.perform { state in
      let handle = try state.requireHandle()
      try check(ferric_engine_retract(handle, id.rawValue), handle: handle)
    }
  }

  /// Run cooperatively in bounded native chunks. Task cancellation returns
  /// partial progress with `haltRequested`; it cannot interrupt one activation.
  /// Native terminal results and a completed explicit limit take precedence.
  public func run(limit: Int? = nil) async throws -> RunResult {
    if let limit, limit < 0 { throw EngineError.invalidArgument("run limit must be nonnegative") }
    let control = RunControl()
    if Task.isCancelled { control.requestStop() }
    return try await withTaskCancellationHandler {
      try await storage.run(limit: limit, control: control)
    } onCancel: {
      control.requestStop()
    }
  }

  /// Ask the run currently executing on the engine queue to stop at its next
  /// chunk boundary, without entering the queue. A `run()` still waiting for the
  /// queue (for example, one just started in a new `Task` or one queued behind
  /// earlier operations) is not affected and runs normally; cancel that run's
  /// `Task` to stop it reliably. Idle/closed engines are unchanged, and this does
  /// not latch the native halt flag.
  public func halt() { storage.haltActiveRun() }

  /// Return owned copies of all current facts and their typed values.
  public func facts() async throws -> [Fact] {
    let owner = storage.identity
    return try await storage.perform { state in
      let handle = try state.requireHandle()
      var count: UInt = 0
      try check(ferric_engine_fact_ids(handle, nil, 0, &count), handle: handle)
      var ids = [UInt64](repeating: 0, count: try checkedCount(count))
      try check(ferric_engine_fact_ids(handle, &ids, UInt(ids.count), &count), handle: handle)
      return try ids.map { try fact(handle: handle, id: $0, owner: owner) }
    }
  }

  /// Return accumulated output, or nil when the channel has no output.
  public func output(channel: String = "t") async throws -> String? {
    try await storage.perform { state in
      let handle = try state.requireHandle()
      return try withCString(channel) { channel in
        try copiedString(handle: handle, optional: true) {
          ferric_engine_get_output_copy(handle, channel, $0, $1, $2)
        }
      }
    }
  }

  /// Copy a recommended CBOR snapshot into independent Swift-owned bytes.
  public func snapshot() async throws -> Data {
    try await storage.perform { state in
      let handle = try state.requireHandle()
      var bytes: UnsafeMutablePointer<UInt8>?
      var count: UInt = 0
      try check(
        ferric_engine_serialize_as(
          handle,
          FERRIC_SERIALIZATION_FORMAT_CBOR.rawValue,
          nil,
          nil,
          &bytes,
          &count
        ),
        handle: handle
      )
      guard let bytes else {
        throw EngineError.unsupportedValue("native snapshot returned no bytes")
      }
      defer { ferric_bytes_free(bytes, count) }
      return Data(bytes: bytes, count: try checkedCount(count))
    }
  }
}
