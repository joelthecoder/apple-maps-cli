import Foundation
import MapKit
import ObjectiveC

/// Produce the destination-specific MapsSync payload in memory. No store is opened.
enum PlaceRecord {
  private typealias Problem = MapsLibrary.Problem

  // NSObject.perform assumes object arguments and an object result. Reject ABI drift
  // before calling any private selector, including scalar access via KVC.
  private static func require(_ receiver: AnyObject, _ name: String, _ signature: String) throws
    -> Selector
  {
    let selector = NSSelectorFromString(name)
    guard let method = class_getInstanceMethod(object_getClass(receiver), selector),
      let types = method_getTypeEncoding(method), String(cString: types) == signature
    else { throw Problem.refused("Unsupported native place API (\(name)).") }
    return selector
  }

  private static func checkMUID(_ item: MKMapItem, expected: UInt64) throws {
    _ = try require(item, "_muid", "Q16@0:8")
    guard (item.value(forKey: "_muid") as? NSNumber)?.uint64Value == expected else {
      throw Problem.refused("The native place number does not match the Apple Place ID.")
    }
  }

  static func data(for item: MKMapItem, pin: Bool) throws -> Data {
    guard let id = item.identifier?.rawValue, let name = item.name, !name.isEmpty,
      CLLocationCoordinate2DIsValid(item.location.coordinate)
    else {
      throw Problem.refused("A named MapKit place with valid coordinates and ID is required.")
    }
    let muid = UInt64(bitPattern: try MapsLibrary.muid(id))
    try checkMUID(item, expected: muid)
    guard Bundle(path: "/System/Library/PrivateFrameworks/MapsSync.framework")?.load() == true,
      let sync = NSClassFromString(pin ? "MSFavoriteItem" : "MSCollectionPlaceItem")
        as? NSObject.Type,
      let storage = NSClassFromString("GEOMapItemStorage") as? NSObject.Type
    else { throw Problem.refused("MapsSync place serialization is unavailable.") }

    let persist = try require(item, "_geoMapItemStorageForPersistence", "@16@0:8")
    let strip = try require(sync, "strippedMapItemWith:", "@24@0:8@16")
    guard let raw = item.perform(persist)?.takeUnretainedValue() as? NSObject,
      raw.isKind(of: storage),
      let record = sync.perform(strip, with: raw)?.takeUnretainedValue() as? NSObject,
      record.isKind(of: storage)
    else { throw Problem.refused("MapsSync could not prepare this place.") }

    let encode = try require(record, "encodedData", "@16@0:8")
    let decode = try require(storage, "mapItemStorageForSerializedMapItemStorage:", "@24@0:8@16")
    let wrap = try require(MKMapItem.self, "_itemWithGeoMapItem:", "@24@0:8@16")
    guard let bytes = record.perform(encode)?.takeUnretainedValue() as? Data, !bytes.isEmpty,
      let restored = storage.perform(decode, with: bytes)?.takeUnretainedValue() as? NSObject,
      restored.isKind(of: storage),
      let place = MKMapItem.perform(wrap, with: restored)?.takeUnretainedValue() as? MKMapItem
    else { throw Problem.refused("MapsSync could not decode its place record.") }
    guard place.identifier?.rawValue == id, place.name == name else {
      throw Problem.refused("The MapsSync record changed the Apple Place ID or name.")
    }
    try checkMUID(place, expected: muid)
    let point = place.location.coordinate
    guard point.latitude == item.location.coordinate.latitude,
      point.longitude == item.location.coordinate.longitude
    else { throw Problem.refused("The MapsSync record changed the place coordinates.") }
    let reencode = try require(restored, "encodedData", "@16@0:8")
    guard restored.perform(reencode)?.takeUnretainedValue() as? Data == bytes else {
      throw Problem.refused("MapsSync place bytes changed during verification.")
    }
    return bytes
  }
}
