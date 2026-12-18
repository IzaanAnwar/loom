import Foundation

/// `NSCache`, which Foundation documents as safe to use from any thread at once, as a type the compiler accepts as
/// shared: this is the one place that vouches for it, and only for keys and values that are themselves safe to share.
/// A limit of 0 is no limit.
nonisolated final class SharedCache<Key: AnyObject & Sendable, Value: AnyObject & Sendable>: @unchecked Sendable {
    private let cache = NSCache<Key, Value>()

    init(countLimit: Int = 0, totalCostLimit: Int = 0) {
        cache.countLimit = countLimit
        cache.totalCostLimit = totalCostLimit
    }

    func object(forKey key: Key) -> Value? { cache.object(forKey: key) }

    func setObject(_ value: Value, forKey key: Key, cost: Int = 0) { cache.setObject(value, forKey: key, cost: cost) }
}
