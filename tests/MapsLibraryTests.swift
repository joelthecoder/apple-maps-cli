import CoreData
import Foundation

/// Only the installed model is shared with Maps. Every store here starts empty under target/.
@main
enum MapsLibraryTests {
  struct Failure: Error { let reason: String }

  static let blob = Data("synthetic test record".utf8)
  static let id = "I000000000000002A"
  static let lat = 51.044
  static let lon = -114.063

  static func require(_ condition: Bool, _ reason: String) throws {
    guard condition else { throw Failure(reason: reason) }
  }

  static func expectRefusal(_ reason: String, _ operation: () throws -> Void) throws {
    do { try operation() } catch { return }
    throw Failure(reason: "Expected refusal for \(reason)")
  }

  static func withStore(_ url: URL, _ body: (NSManagedObjectContext) throws -> Void) throws {
    let coordinator = NSPersistentStoreCoordinator(managedObjectModel: try MapsLibrary.model())
    let store = try coordinator.addPersistentStore(
      type: .sqlite, at: url,
      options: [
        NSPersistentHistoryTrackingKey: true,
        NSMigratePersistentStoresAutomaticallyOption: false,
        NSInferMappingModelAutomaticallyOption: false,
      ])
    defer { try? coordinator.remove(store) }
    let context = NSManagedObjectContext(.mainQueue)
    context.persistentStoreCoordinator = coordinator
    try body(context)
  }

  static func seed(_ context: NSManagedObjectContext) throws {
    let recent = NSEntityDescription.insertNewObject(
      forEntityName: "HistoryPlaceItem", into: context)
    let record = NSEntityDescription.insertNewObject(forEntityName: "MixinMapItem", into: context)
    for item in [recent, record] {
      item.setValue(lat, forKey: "latitude")
      item.setValue(lon, forKey: "longitude")
      item.setValue(Date(), forKey: "createTime")
      item.setValue(Date(), forKey: "modificationTime")
    }
    record.setValue(blob, forKey: "mapItemStorage")
    recent.setValue(UUID(), forKey: "identifier")
    recent.setValue(Int64(42), forKey: "muid")
    recent.setValue(record, forKey: "mapItem")
    try context.save()
  }

  static func verify(_ url: URL, saved: Int, pinned: Int) throws {
    try withStore(url) { context in
      for (entity, count) in [
        ("HistoryPlaceItem", 1), ("CollectionPlaceItem", saved), ("FavoriteItem", pinned),
      ] {
        let rows = try context.fetch(NSFetchRequest<NSManagedObject>(entityName: entity))
        try require(rows.count == count, "\(entity) count \(rows.count), expected \(count)")
        for item in rows {
          try require(item.value(forKey: "identifier") is UUID, "\(entity) UUID")
          try require(item.value(forKey: "muid") as? Int64 == 42, "\(entity) MUID")
          let record = item.value(forKey: "mapItem") as? NSManagedObject
          try require(record?.value(forKey: "mapItemStorage") as? Data == blob, "\(entity) storage")
          if entity == "FavoriteItem" {
            try require(item.value(forKey: "type") as? Int16 == 1, "Expected a pin")
          }
        }
      }
      let records = try context.count(
        for: NSFetchRequest<NSManagedObject>(entityName: "MixinMapItem"))
      try require(records == 1 + saved + pinned, "Missing or orphaned place record")
    }
  }

  static func main() throws {
    if CommandLine.arguments.count == 2 {
      let path = URL(fileURLWithPath: CommandLine.arguments[1])
      let root = URL(fileURLWithPath: "target", isDirectory: true).resolvingSymlinksInPath()
      try require(
        path.resolvingSymlinksInPath().path.hasPrefix(root.path + "/"), "Expected target fixture")
      try require(!FileManager.default.fileExists(atPath: path.path), "Fixture must be new")
      try withStore(path, seed)
      return
    }
    let folder = URL(fileURLWithPath: "target", isDirectory: true)
      .appendingPathComponent(UUID().uuidString, isDirectory: true)
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: folder) }
    let url = folder.appendingPathComponent("MapsSync_0.0.1")
    let library = MapsLibrary(url: url)
    func apply(_ action: String) throws -> [String: Any] {
      try library.apply(
        action: action, id: id, name: "Synthetic Tower", latitude: lat, longitude: lon)
    }
    try expectRefusal("missing store") { _ = try apply("save") }
    try require(!FileManager.default.fileExists(atPath: url.path), "Created a missing store")
    try withStore(url) { _ in }
    try expectRefusal("missing source") { _ = try apply("save") }
    try withStore(url, seed)
    try expectRefusal("coordinate mismatch") {
      _ = try library.apply(action: "star", id: id, name: "Elsewhere", latitude: 0, longitude: 0)
    }
    try verify(url, saved: 0, pinned: 0)
    for (action, saved, pinned) in [
      ("save", 1, 0), ("star", 1, 1), ("unstar", 1, 0), ("remove", 0, 0),
    ] {
      try require(try apply(action)["changed"] as? Bool == true, "\(action) did not change")
      try verify(url, saved: saved, pinned: pinned)
      if action == "save" || action == "star" {
        try require(try apply(action)["changed"] as? Bool == false, "\(action) was not idempotent")
      } else {
        try expectRefusal("absent target") { _ = try apply(action) }
      }
      try verify(url, saved: saved, pinned: pinned)
    }
    // Unpin a place that has no saved copy, then protect that new copy from ambiguous removal.
    _ = try apply("star")
    try verify(url, saved: 0, pinned: 1)
    _ = try apply("unstar")
    try verify(url, saved: 1, pinned: 0)
    try withStore(url) { context in
      let target = "CollectionPlaceItem"
      let rows = try context.fetch(NSFetchRequest<NSManagedObject>(entityName: target))
      let item = NSEntityDescription.insertNewObject(forEntityName: target, into: context)
      let record = NSEntityDescription.insertNewObject(forEntityName: "MixinMapItem", into: context)
      record.setValuesForKeys(["latitude": lat, "longitude": lon, "mapItemStorage": blob])
      item.setValuesForKeys(
        rows[0].dictionaryWithValues(forKeys: ["muid", "latitude", "longitude"]))
      item.setValue(UUID(), forKey: "identifier")
      item.setValue(record, forKey: "mapItem")
      try context.save()
    }
    try expectRefusal("duplicate target") { _ = try apply("remove") }
    try verify(url, saved: 2, pinned: 0)
    let duplicate = folder.appendingPathComponent("duplicate")
    try withStore(duplicate, seed)
    try withStore(duplicate, seed)
    try expectRefusal("ambiguous history") {
      _ = try MapsLibrary(url: duplicate).apply(
        action: "save", id: id, name: "Duplicate", latitude: lat, longitude: lon)
    }
    print("Synthetic MapsSync library tests passed")
  }
}
