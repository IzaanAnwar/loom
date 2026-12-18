import Foundation

/// `NSCache`, which Foundation documents as safe to use from any thread at once, as a type the compiler accepts as
/// shared: this is the one place that vouches for it. Keys are strings, copied into the cache's own immutable keys,
/// and values must themselves be safe to share. A limit of 0 is no limit.
nonisolated final class SharedCache<Value: AnyObject & Sendable>: @unchecked Sendable {
    private let cache = NSCache<NSString, Value>()

    init(countLimit: Int = 0, totalCostLimit: Int = 0) {
        cache.countLimit = countLimit
        cache.totalCostLimit = totalCostLimit
    }

    func object(forKey key: String) -> Value? { cache.object(forKey: key as NSString) }

    func setObject(_ value: Value, forKey key: String, cost: Int = 0) { cache.setObject(value, forKey: key as NSString, cost: cost) }
}
