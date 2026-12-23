/// One page of a list.
public struct Page<Item: Sendable & Hashable>: Sendable, Hashable {
    public var items: [Item]
    /// How many items there are on all pages.
    public var total: Int64
    /// The number of this page.
    public var page: Int32
    /// How many items a page holds.
    public var size: Int32

    public init(items: [Item], total: Int64, page: Int32, size: Int32) {
        self.items = items
        self.total = total
        self.page = page
        self.size = size
    }

    /// The page with every item changed.
    public func map<Other: Sendable & Hashable>(_ change: (Item) throws -> Other) rethrows -> Page<Other> {
        Page<Other>(items: try items.map(change), total: total, page: page, size: size)
    }
}
