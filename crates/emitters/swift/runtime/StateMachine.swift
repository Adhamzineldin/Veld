import Foundation

/// A move of a state machine that the server makes by itself.
public struct TimedMove<State: Sendable & Hashable>: Sendable, Hashable {
    public let from: State
    public let to: State
    /// How long after the state was reached the move is due.
    public let milliseconds: Int64

    public init(from: State, to: State, milliseconds: Int64) {
        self.from = from
        self.to = to
        self.milliseconds = milliseconds
    }

    /// The same time in seconds, for `Date` arithmetic.
    public var interval: TimeInterval { Double(milliseconds) / 1000 }
}
