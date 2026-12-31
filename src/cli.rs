use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "apple-maps",
    version,
    about = "Apple Maps search, directions and places on macOS. No API key required.",
    after_help = "Examples:
  apple-maps search 'Calgary Tower' --limit 1 --pretty
  apple-maps directions --from 'Calgary Tower' --to 'Central Library, Calgary' --mode walking
  apple-maps save I64BD068092775A82 --maps
  apple-maps star I64BD068092775A82 --local
  apple-maps list favorites --maps

Use --maps to change Apple Maps or --local for the separate CLI library.
Run apple-maps <COMMAND> --help for more options."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Action,
    /// Output format (default text, schema always JSON)
    #[arg(long, global = true, value_enum, conflicts_with_all=["json","jsonl"])]
    pub format: Option<Format>,
    /// Emit compact JSON
    #[arg(long, global = true, conflicts_with = "jsonl")]
    pub json: bool,
    /// Emit one versioned JSON record per result
    #[arg(long, global = true, conflicts_with = "pretty")]
    pub jsonl: bool,
    /// Indent the output and imply JSON
    #[arg(short, long, global = true)]
    pub pretty: bool,
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
pub enum Format {
    Text,
    Json,
    Jsonl,
}

#[derive(Subcommand)]
pub enum Action {
    /// Find places and their Apple Place IDs
    Search {
        query: String,
        /// Bias results toward LAT,LON (20 km region)
        #[arg(long, value_name = "LAT,LON", allow_hyphen_values = true)]
        near: Option<String>,
        #[arg(long, default_value_t=5, value_parser=clap::value_parser!(u32).range(1..=50))]
        limit: u32,
    },
    /// Look up an exact Apple Place ID from search
    Show { id: String },
    /// Find coordinates for an address
    Geocode { address: String },
    /// Find addresses for a coordinate pair
    Reverse {
        #[arg(value_name = "LAT,LON", allow_hyphen_values = true)]
        coordinates: String,
    },
    /// Get step-by-step driving or walking directions
    Directions(Route),
    /// Estimate distance and travel time, including transit where available
    Eta(Route),
    /// Open a search result, LAT,LON or id:PLACE_ID in Apple Maps
    Open {
        #[arg(allow_hyphen_values = true)]
        place: String,
    },
    /// Save a place in Apple Maps or the CLI library
    Save(Change),
    /// Pin a place in Apple Maps or star it locally
    Star(Change),
    /// Unpin a place and keep it saved
    Unstar(Change),
    /// Remove a saved place from the selected library
    Remove(Change),
    /// List local places or read the native Maps library
    #[command(group(ArgGroup::new("library").args(["local","maps"]).required(true)))]
    List {
        /// Favorites means pinned places. Guides are named collections
        #[arg(value_parser=["saved","favorites","guides","recents"], default_value="saved")]
        kind: String,
        /// Read the separate CLI library (saved and favorites)
        #[arg(long)]
        local: bool,
        /// Read a private snapshot of MapsSync (may require Full Disk Access)
        #[arg(long)]
        maps: bool,
        #[arg(long, default_value_t=100, value_parser=clap::value_parser!(u32).range(1..=10000))]
        limit: u32,
    },
    /// Check the native bridge without accessing personal data
    Doctor {
        /// Also look up Calgary Tower with MapKit
        #[arg(long)]
        live: bool,
    },
    /// Print the JSON Schema for v1 results
    Schema,
}

#[derive(Args)]
#[command(group(ArgGroup::new("target").args(["local","maps","handoff"]).required(true)))]
pub struct Change {
    /// Exact Apple Place ID from search
    pub id: String,
    /// Change only this CLI's library
    #[arg(long)]
    pub local: bool,
    /// Edit Apple Maps through its private model. Changes may sync via iCloud
    #[arg(long)]
    pub maps: bool,
    /// Open the exact card and finish the action yourself in Maps
    #[arg(long)]
    pub handoff: bool,
    /// Check Maps before opening and wait for a save or pin (1–300 seconds)
    #[arg(long, requires="handoff", conflicts_with_all=["local","maps"], value_name="SECONDS", num_args=0..=1, default_missing_value="60",
          value_parser=clap::value_parser!(u64).range(1..=300))]
    pub wait: Option<u64>,
}

#[derive(Args)]
pub struct Route {
    /// Starting point as text, LAT,LON or id:PLACE_ID
    #[arg(long, allow_hyphen_values = true)]
    pub from: String,
    /// Destination as text, LAT,LON or id:PLACE_ID
    #[arg(long, allow_hyphen_values = true)]
    pub to: String,
    /// Travel mode (transit for ETA only)
    #[arg(long, default_value="driving", value_parser=["driving","walking","transit"])]
    pub mode: String,
}
