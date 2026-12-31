// Core Data operations adapted from mgcrea/cupertino's CoreDataStore and MapsWriter.
// See THIRD_PARTY_NOTICES.md. Never create, migrate or issue SQL against a Maps store.
import CoreData
import CoreLocation
import Foundation

struct MapsLibrary {
  let url: URL
  static let modelURL = URL(
    fileURLWithPath:
      "/System/Library/PrivateFrameworks/MapsSync.framework/Versions/A/Resources/DataModel_0_0_1.momd"
  )
  static let checksum = "CaxhFkDDBEvVUHzx/wKUv4k+QehKTgcfEuPWR91+uhk="

  enum Problem: LocalizedError {
    case missingSource
    case refused(String)
    var errorDescription: String? {
      switch self {
      case .missingSource:
        "No matching native place record. Maps must have the exact place in Recents, Pinned or Saved Places."
      case .refused(let message): message
      }
    }
  }

  static func model() throws -> NSManagedObjectModel {
    let info = try Data(contentsOf: modelURL.appendingPathComponent("VersionInfo.plist"))
    let plist =
      try PropertyListSerialization.propertyList(from: info, format: nil) as? [String: Any]
    let versions = plist?["NSManagedObjectModel_VersionChecksums"] as? [String: String]
    guard versions?["DataModel_0_0_1"] == checksum,
      let model = NSManagedObjectModel(contentsOf: modelURL)?.copy() as? NSManagedObjectModel
    else { throw Problem.refused("Unsupported MapsSync model. Use --handoff or --local.") }
    // Keep model metadata but avoid loading app-specific object subclasses.
    for entity in model.entities { entity.managedObjectClassName = "NSManagedObject" }
    let common = [
      "identifier", "createTime", "modificationTime", "mapItemLastRefreshed",
      "muid", "mapItem", "latitude", "longitude", "positionIndex", "type",
      "mapItemName", "mapItemAddress", "mapItemCategory", "customName",
    ]
    let needed = [
      "FavoriteItem": common + ["version", "source", "hidden", "shortcutIdentifier"],
      "CollectionPlaceItem": common + [
        "origin", "droppedPinFloorOrdinal", "collections", "placeItemNote",
      ],
      "HistoryPlaceItem": ["muid", "mapItem", "modificationTime"],
      "MixinMapItem": [
        "mapItemStorage", "latitude", "longitude", "createTime", "modificationTime",
      ],
    ]
    for (entity, keys) in needed {
      guard let fields = model.entitiesByName[entity]?.propertiesByName,
        keys.allSatisfy({ fields[$0] != nil })
      else {
        throw Problem.refused("Incompatible MapsSync entity: \(entity).")
      }
    }
    return model
  }

  static func muid(_ id: String) throws -> Int64 {
    guard id.first == "I", id.count == 17, let raw = UInt64(id.dropFirst(), radix: 16), raw != 0
    else {
      throw Problem.refused("Use an Apple POI Place ID beginning with I and 16 hexadecimal digits.")
    }
    return Int64(bitPattern: raw)
  }

  // The public entry point checks the model and existing store before creating a coordinator.
  func apply(
    action: String, id: String, name: String, latitude: Double, longitude: Double,
    encoded: Data? = nil, address: String? = nil
  ) throws
    -> [String: Any]
  {
    let muid = try Self.muid(id)
    let location = CLLocation(latitude: latitude, longitude: longitude)
    guard ["save", "star", "unstar", "remove"].contains(action), !name.isEmpty,
      CLLocationCoordinate2DIsValid(location.coordinate)
    else { throw Problem.refused("Invalid native request.") }
    let model = try Self.model()
    let files = FileManager.default
    guard let attrs = try? files.attributesOfItem(atPath: url.path),
      attrs[.type] as? FileAttributeType == .typeRegular,
      (attrs[.size] as? NSNumber)?.intValue ?? 0 > 0,
      files.isWritableFile(atPath: url.path)
    else {
      throw Problem.refused(
        "MapsSync store unavailable. Check that Maps is set up and the terminal has access.")
    }
    // Serialize CLI transactions without locking or creating anything in Maps' directory.
    let lock = files.temporaryDirectory.appendingPathComponent("apple-maps-native.lock")
    let fd = Darwin.open(lock.path, O_CREAT | O_NOFOLLOW | O_CLOEXEC | O_RDWR, 0o600)
    guard fd >= 0 else { throw Problem.refused("Cannot create the native writer lock.") }
    defer { Darwin.close(fd) }
    guard flock(fd, LOCK_EX | LOCK_NB) == 0 else {
      throw Problem.refused("Another apple-maps write is in progress.")
    }
    let metadata = try NSPersistentStoreCoordinator.metadataForPersistentStore(
      type: .sqlite, at: url, options: [NSReadOnlyPersistentStoreOption: true])
    let configurations: [String?] = [nil] + model.configurations
    guard
      let configuration = configurations.first(where: {
        model.isConfiguration(withName: $0, compatibleWithStoreMetadata: metadata)
      })
    else {
      throw Problem.refused("Incompatible Maps store. Migration refused.")
    }
    let coordinator = NSPersistentStoreCoordinator(managedObjectModel: model)
    let store = try coordinator.addPersistentStore(
      type: .sqlite, configuration: configuration, at: url,
      options: [
        NSMigratePersistentStoresAutomaticallyOption: false,
        NSInferMappingModelAutomaticallyOption: false,
        NSPersistentHistoryTrackingKey: true,
        NSPersistentStoreRemoteChangeNotificationPostOptionKey: true,
      ])
    defer { try? coordinator.remove(store) }
    let context = NSManagedObjectContext(.privateQueue)
    context.persistentStoreCoordinator = coordinator
    context.transactionAuthor = "apple-maps-cli"
    return try context.performAndWait {
      let edit = Edit(
        context: context, muid: muid, name: name, location: location, encoded: encoded,
        address: address)
      let pin = action == "star" || action == "unstar"
      let adding = action == "save" || action == "star"
      let target = try edit.existing(pin: pin)
      if adding && target == nil {
        let other = try edit.existing(pin: !pin)
        let source = try other ?? (encoded == nil ? edit.recent() : nil)
        try edit.insert(pin: pin, source: source)
      } else if !adding {
        guard let target else { throw Problem.refused("No exact matching item to remove.") }
        if pin {
          if try edit.existing(pin: false) == nil { try edit.insert(pin: false, source: target) }
        } else {
          guard (target.value(forKey: "collections") as? NSSet)?.count == 0,
            target.value(forKey: "placeItemNote") == nil,
            (target.value(forKey: "type") as? NSNumber)?.intValue == 0
          else {
            throw Problem.refused(
              "Remove places with notes, Guide membership or special types in Maps.")
          }
        }
        context.delete(target)
      }
      let changed = context.hasChanges
      if changed { try context.save() }
      context.reset()
      guard (try edit.existing(pin: pin) != nil) == adding else {
        throw Problem.refused(
          "Native save returned but the requested state could not be confirmed. Check Maps before retrying."
        )
      }
      if action == "unstar", try edit.existing(pin: false) == nil {
        throw Problem.refused("Could not verify the saved copy after unpinning.")
      }
      return [
        "changed": changed, "kind": pin ? "favorites" : "saved",
        "status": changed ? "verified" : "alreadyPresent",
      ]
    }
  }

  private struct Edit {
    let context: NSManagedObjectContext
    let muid: Int64
    let name: String
    let location: CLLocation
    let encoded: Data?
    let address: String?

    func fetch(_ entity: String, matching predicate: NSPredicate) throws -> [NSManagedObject] {
      let request = NSFetchRequest<NSManagedObject>(entityName: entity)
      request.predicate = predicate
      request.fetchLimit = 2
      return try context.fetch(request)
    }

    func existing(pin: Bool) throws -> NSManagedObject? {
      let target = pin ? "FavoriteItem" : "CollectionPlaceItem"
      let rows = try fetch(
        target, matching: NSPredicate(format: "muid == %@", NSNumber(value: muid)))
      guard rows.count <= 1 else {
        throw Problem.refused("Duplicate native records. Resolve the ambiguity in Maps.")
      }
      if let row = rows.first {
        if pin
          && ((row.value(forKey: "type") as? NSNumber)?.intValue != 1
            || (row.value(forKey: "hidden") as? NSNumber)?.boolValue != false)
        {
          throw Problem.refused("Cannot change hidden or special pins.")
        }
        _ = try record(row)
        return row
      }
      // A place with incomplete metadata at this location might already be the target.
      let lat = location.coordinate.latitude
      let lon = location.coordinate.longitude
      let nearby = NSPredicate(
        format:
          "(muid == nil OR muid == 0) AND latitude BETWEEN {%lf,%lf} AND longitude BETWEEN {%lf,%lf}",
        lat - 0.00001, lat + 0.00001, lon - 0.00001, lon + 0.00001)
      guard try fetch(target, matching: nearby).isEmpty else {
        throw Problem.refused("An item here lacks a reliable ID. Check Maps.")
      }
      return nil
    }

    func recent() throws -> NSManagedObject? {
      let rows = try fetch(
        "HistoryPlaceItem", matching: NSPredicate(format: "muid == %@", NSNumber(value: muid)))
      guard rows.count <= 1 else {
        throw Problem.refused("Ambiguous Maps history. Multiple records for this place.")
      }
      return rows.first
    }

    func record(_ source: NSManagedObject) throws -> (Data, Double, Double) {
      guard let item = source.value(forKey: "mapItem") as? NSManagedObject,
        let data = item.value(forKey: "mapItemStorage") as? Data, !data.isEmpty,
        let lat = item.value(forKey: "latitude") as? Double,
        let lon = item.value(forKey: "longitude") as? Double,
        lat != 0 || lon != 0, CLLocationCoordinate2DIsValid(.init(latitude: lat, longitude: lon)),
        location.distance(from: CLLocation(latitude: lat, longitude: lon)) <= 50
      else {
        throw Problem.refused(
          "Native place data is incomplete or over 50 m from the requested place.")
      }
      return (data, lat, lon)
    }

    func insert(pin: Bool, source: NSManagedObject?) throws {
      let bytes: Data
      let lat: Double
      let lon: Double
      if let encoded, !encoded.isEmpty {
        (bytes, lat, lon) = (encoded, location.coordinate.latitude, location.coordinate.longitude)
      } else if let source {
        (bytes, lat, lon) = try record(source)
      } else {
        throw Problem.missingSource
      }
      let now = Date()
      let record = NSEntityDescription.insertNewObject(forEntityName: "MixinMapItem", into: context)
      record.setValuesForKeys([
        "mapItemStorage": bytes, "latitude": lat, "longitude": lon, "createTime": now,
        "modificationTime": now,
      ])
      let row = NSEntityDescription.insertNewObject(
        forEntityName: pin ? "FavoriteItem" : "CollectionPlaceItem", into: context)
      row.setValuesForKeys([
        "identifier": UUID(), "createTime": now, "modificationTime": now,
        "mapItemLastRefreshed": now,
        "latitude": lat, "longitude": lon, "muid": muid, "mapItemName": name, "mapItem": record,
      ])
      if let address { row.setValue(address, forKey: "mapItemAddress") }
      if let source {
        for field in ["customName", "mapItemName", "mapItemAddress", "mapItemCategory"]
        where source.entity.attributesByName[field] != nil {
          if let value = source.value(forKey: field) { row.setValue(value, forKey: field) }
        }
      }
      if pin {
        let request = NSFetchRequest<NSManagedObject>(entityName: "FavoriteItem")
        request.includesPendingChanges = false
        request.sortDescriptors = [NSSortDescriptor(key: "positionIndex", ascending: false)]
        request.fetchLimit = 1
        let last = try context.fetch(request).first?.value(forKey: "positionIndex") as? NSNumber
        let (position, overflow) = (last?.int64Value ?? 0).addingReportingOverflow(50_000_000)
        guard !overflow else { throw Problem.refused("Pin positions exhausted.") }
        let shortcut = String(
          format: "%.5f,%.5f", (lat * 10000).rounded() / 10000, (lon * 10000).rounded() / 10000)
        row.setValuesForKeys([
          "type": Int16(1), "version": Int16(2), "source": Int16(0), "hidden": false,
          "positionIndex": position, "shortcutIdentifier": shortcut,
        ])
      } else {
        row.setValuesForKeys([
          "type": Int16(0), "origin": Int16(0), "positionIndex": Int64(0),
          "droppedPinFloorOrdinal": Int32(0),
        ])
      }
    }
  }
}
