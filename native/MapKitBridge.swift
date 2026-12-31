import Foundation
import MapKit

private typealias Object = [String: Any]

private struct Failure: LocalizedError {
  let errorDescription: String?
  init(_ message: String) { errorDescription = message }
}

private func required(_ value: String?) throws -> String {
  guard let text = value?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else {
    throw Failure("A nonempty place or address is required.")
  }
  return text
}

private func coordinates(_ text: String) throws -> CLLocation? {
  let parts = text.components(separatedBy: ",").map { $0.trimmingCharacters(in: .whitespaces) }
  guard parts.count == 2, let lat = Double(parts[0]), let lon = Double(parts[1]) else {
    return nil
  }
  guard CLLocationCoordinate2DIsValid(.init(latitude: lat, longitude: lon)) else {
    throw Failure("Latitude must be within ±90 and longitude within ±180.")
  }
  return CLLocation(latitude: lat, longitude: lon)
}

private func location(_ text: String) throws -> CLLocation {
  guard let value = try coordinates(text) else { throw Failure("Expected latitude,longitude.") }
  return value
}

private func place(_ item: MKMapItem) -> Object {
  let point = item.location.coordinate
  let pair = "\(point.latitude),\(point.longitude)"
  let address = item.address?.fullAddress
  let id = item.identifier?.rawValue
  var link = URLComponents()
  link.scheme = "https"
  link.host = "maps.apple.com"
  link.path = "/place"
  link.queryItems = [URLQueryItem(name: id == nil ? "coordinate" : "place-id", value: id ?? pair)]
  var result: Object = [
    "name": item.name ?? address ?? pair,
    "latitude": point.latitude,
    "longitude": point.longitude,
  ]
  result["id"] = id
  result["address"] = address
  result["url"] = link.string
  result["website"] = item.url?.absoluteString
  result["phone"] = item.phoneNumber
  result["category"] = item.pointOfInterestCategory?.rawValue
  return result
}

@MainActor
private struct Request: Decodable {
  let command: String
  let query: String?
  let near: String?
  let limit: Int?
  let from: String?
  let to: String?
  let mode: String?

  func search(_ text: String) async throws -> [MKMapItem] {
    let request = MKLocalSearch.Request()
    request.naturalLanguageQuery = text
    if let near {
      request.region = MKCoordinateRegion(
        center: try location(near).coordinate, latitudinalMeters: 20_000, longitudinalMeters: 20_000
      )
    }
    do {
      return try await MKLocalSearch(request: request).start().mapItems
    } catch MKError.placemarkNotFound {
      return []
    }
  }

  func lookup(_ id: String) async throws -> MKMapItem {
    guard let identifier = MKMapItem.Identifier(rawValue: id) else {
      throw Failure("Invalid Apple Place ID.")
    }
    return try await MKMapItemRequest(mapItemIdentifier: identifier).mapItem
  }

  func resolve(_ value: String?) async throws -> MKMapItem {
    let text = try required(value)
    if text.hasPrefix("id:") { return try await lookup(String(text.dropFirst(3))) }
    if let point = try coordinates(text) {
      let item = MKMapItem(location: point, address: nil)
      item.name = text
      return item
    }
    guard let item = try await search(text).first else { throw Failure("No matching place found.") }
    return item
  }

  func route() async throws -> Object {
    let request = MKDirections.Request()
    let mode = self.mode ?? "driving"
    switch mode {
    case "driving": request.transportType = .automobile
    case "walking": request.transportType = .walking
    case "transit" where command == "eta": request.transportType = .transit
    case "transit":
      throw Failure("Transit is available for eta only. Use driving or walking for directions.")
    default: throw Failure("Unsupported travel mode.")
    }
    let start = try await resolve(from)
    let end = try await resolve(to)
    request.source = start
    request.destination = end
    let directions = MKDirections(request: request)
    var result: Object = ["from": place(start), "to": place(end), "mode": mode]
    if command == "eta" {
      let eta = try await directions.calculateETA()
      result["distanceMeters"] = eta.distance
      result["durationSeconds"] = eta.expectedTravelTime
    } else {
      guard let route = try await directions.calculate().routes.first else {
        throw Failure("No route found.")
      }
      result["distanceMeters"] = route.distance
      result["durationSeconds"] = route.expectedTravelTime
      result["steps"] = route.steps.map { step -> Object in
        ["instruction": step.instructions, "distanceMeters": step.distance]
      }
    }
    return result
  }

  private func editLibrary() async throws -> Object {
    let id = try required(query)
    _ = try MapsLibrary.muid(id)
    _ = try MapsLibrary.model()
    let environment = ProcessInfo.processInfo.environment
    let url: URL
    #if FIXTURE
      guard let path = environment["APPLE_MAPS_FIXTURE_STORE"] else {
        throw Failure("Set APPLE_MAPS_FIXTURE_STORE.")
      }
      url = URL(fileURLWithPath: path).resolvingSymlinksInPath().standardizedFileURL
      let testRoots = [
        FileManager.default.temporaryDirectory, URL(fileURLWithPath: "target", isDirectory: true),
        URL(fileURLWithPath: "/tmp", isDirectory: true),
      ]
      guard
        testRoots.contains(where: {
          url.path.hasPrefix($0.resolvingSymlinksInPath().standardizedFileURL.path + "/")
        })
      else { throw Failure("Fixture must be under target/ or a temporary directory.") }
      if let coords = environment["APPLE_MAPS_FIXTURE_COORDINATE"] {
        let point = try location(coords).coordinate
        var result = try MapsLibrary(url: url).apply(
          action: command, id: id, name: "Fixture", latitude: point.latitude,
          longitude: point.longitude)
        result["place"] =
          ["id": id, "name": "Fixture", "latitude": point.latitude, "longitude": point.longitude]
          as Object
        return result
      }
    #else
      guard environment["APPLE_MAPS_FIXTURE_STORE"] == nil,
        environment["APPLE_MAPS_FIXTURE_COORDINATE"] == nil
      else { throw Failure("Use make fixture for synthetic stores.") }
      let home = FileManager.default.homeDirectoryForCurrentUser
      guard home.path == environment["HOME"] else {
        throw Failure("HOME mismatch. Refusing a native edit.")
      }
      url = home.appendingPathComponent(
        "Library/Containers/com.apple.Maps/Data/Maps/MapsSync_0.0.1")
    #endif
    let item = try await lookup(id)
    guard item.identifier?.rawValue == id, let name = item.name else {
      throw Failure("Cannot verify the exact Apple Place ID and name.")
    }
    let point = item.location.coordinate
    let bytes = try PlaceRecord.data(for: item, pin: command == "star")
    var result = try MapsLibrary(url: url).apply(
      action: command, id: id, name: name, latitude: point.latitude, longitude: point.longitude,
      encoded: bytes, address: item.address?.fullAddress)
    result["place"] = place(item)
    return result
  }

  func run() async throws -> Object {
    let items: [MKMapItem]
    switch command {
    case "doctor":
      return ["available": true, "nativeModelSupported": (try? MapsLibrary.model()) != nil]
    case "save", "star", "unstar", "remove": return try await editLibrary()
    case "search": items = try await search(required(query))
    case "show": items = [try await lookup(required(query))]
    case "geocode":
      guard let request = MKGeocodingRequest(addressString: try required(query)) else {
        throw Failure("Invalid address.")
      }
      items = try await request.mapItems
    case "reverse":
      guard let request = MKReverseGeocodingRequest(location: try location(required(query))) else {
        throw Failure("Invalid coordinates.")
      }
      items = try await request.mapItems
    case "directions", "eta": return try await route()
    case "open":
      let item = try await resolve(query)
      if let query, query.hasPrefix("id:"), item.identifier?.rawValue != String(query.dropFirst(3))
      {
        throw Failure("Place ID changed. Use show to check its current ID before opening.")
      }
      guard await item.openInMaps(launchOptions: nil) else {
        throw Failure("Maps did not accept the place.")
      }
      return ["opened": true, "place": place(item)]
    default: throw Failure("Unknown MapKit command.")
    }
    return ["places": items.prefix(max(0, limit ?? items.count)).map(place)]
  }
}

@main
private enum MapKitBridge {
  static func fail(_ message: String) -> Never {
    if let data = try? JSONEncoder().encode(["error": message]) {
      FileHandle.standardOutput.write(data)
    }
    exit(1)
  }

  static func main() async {
    do {
      let input = FileHandle.standardInput.readDataToEndOfFile()
      let request = try JSONDecoder().decode(Request.self, from: input)
      DispatchQueue.main.asyncAfter(deadline: .now() + 45) {
        fail("MapKit did not respond within 45 seconds.")
      }
      let data = try JSONSerialization.data(
        withJSONObject: await request.run(), options: .withoutEscapingSlashes)
      FileHandle.standardOutput.write(data)
    } catch {
      fail(error.localizedDescription)
    }
  }
}
