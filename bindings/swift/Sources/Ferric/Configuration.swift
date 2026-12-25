import CFerric

/// Encoding accepted by native symbols and strings.
public enum StringEncoding: UInt32, Sendable, Equatable {
  case ascii = 0
  case utf8 = 1
  case asciiSymbolsUTF8Strings = 2
}

/// Ordering used to select equally salient rule activations.
public enum ConflictResolutionStrategy: UInt32, Sendable, Equatable {
  case depth = 0
  case breadth = 1
  case lex = 2
  case mea = 3
}

/// Configuration used when creating an engine.
public struct EngineConfig: Sendable, Equatable {
  public var stringEncoding: StringEncoding
  public var strategy: ConflictResolutionStrategy
  /// Requested callable depth. Zero disables user calls; the native ceiling is 32.
  public var maxCallDepth: Int
  /// Partial matches (tokens, activations, and what `not`, `exists` and
  /// multifield patterns list) held at a time at most, or `nil` for no limit. An operation that
  /// exceeds it throws `EngineError.native` with code 16, as do later ones
  /// until a successful reset or a clear.
  public var maxPartialMatches: Int?
  /// Lengths that one operation tries at most for the multifields of patterns, or
  /// `nil` for no limit. An operation is one call of a method, such as an
  /// assertion, a load or a reset; in a run, it is the firing of one rule. An
  /// operation that exceeds it throws like one that exceeds `maxPartialMatches`.
  public var maxSplitAttempts: Int?

  public init(
    stringEncoding: StringEncoding = .utf8,
    strategy: ConflictResolutionStrategy = .depth,
    maxCallDepth: Int = 64,
    maxPartialMatches: Int? = nil,
    maxSplitAttempts: Int? = nil
  ) {
    self.stringEncoding = stringEncoding
    self.strategy = strategy
    self.maxCallDepth = maxCallDepth
    self.maxPartialMatches = maxPartialMatches
    self.maxSplitAttempts = maxSplitAttempts
  }

  func nativeConfiguration() throws -> FerricConfig {
    guard maxCallDepth >= 0 else {
      throw EngineError.invalidArgument("maximum call depth must be nonnegative")
    }
    if let maxPartialMatches, maxPartialMatches < 1 {
      throw EngineError.invalidArgument("maximum partial matches must be positive")
    }
    if let maxSplitAttempts, maxSplitAttempts < 1 {
      throw EngineError.invalidArgument("maximum split attempts must be positive")
    }
    return FerricConfig(
      string_encoding: stringEncoding.rawValue,
      strategy: strategy.rawValue,
      max_call_depth: UInt(maxCallDepth),
      max_partial_matches: UInt(maxPartialMatches ?? 0),
      max_split_attempts: UInt(maxSplitAttempts ?? 0)
    )
  }
}

/// One native stepping result. A fired rule may have produced action diagnostics.
public enum StepResult: Sendable, Equatable {
  /// Owned diagnostics are copied before another operation can clear them.
  case fired(diagnostics: [String])
  case agendaEmpty
  case halted
}

/// Registered rule metadata returned by the native introspection API.
public struct RuleInfo: Sendable, Equatable {
  public let name: String
  public let salience: Int32
}

/// Registered template metadata; slot names retain declaration order.
public struct TemplateInfo: Sendable, Equatable {
  public let name: String
  public let slotNames: [String]
}
