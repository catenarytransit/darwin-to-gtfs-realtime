use crate::static_data::GTFSManager;
use compact_str::CompactString;
use chrono::NaiveDate;
use dashmap::DashMap;
use gtfs_realtime::FeedEntity;

use serde::{Deserialize, Serialize};
// use std::collections::HashMap; REMOVED

// Platform Map: StopID -> Platform Number REMOVED
// pub type PlatformMap = HashMap<String, String>;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlatformInfo {
    pub stop_id: CompactString,
    pub sequence: u32,
    pub platform: CompactString,
}

pub struct AppState {
    // Map dated instance ID -> GTFS-RT Entity (TripUpdate or consist metadata)
    pub trip_updates: DashMap<CompactString, FeedEntity>,

    // platforms field REMOVED

    // Map dated instance ID -> List of Platform Info (V2 Schema)
    pub platforms_v2: DashMap<CompactString, Vec<PlatformInfo>>,

    // Map RID -> Formations
    pub formations: DashMap<CompactString, crate::formations::v2::ScheduleFormations>,

    // Map Station CRS -> List of Messages
    // For simplicity, we might just store all messages, or map by ID.
    // Let's map by Message ID for now to avoid duplications, or by Station CRS.
    // User requirement: "Store".
    // Let's store by ID.
    pub station_messages: DashMap<CompactString, String>, // ID -> Msg Content

    // Map RID -> dated instance ID (for TrainOrder and Loading lookups)
    pub rid_to_trip_id: DashMap<CompactString, CompactString>,

    pub gtfs: GTFSManager,
}

impl AppState {
    pub fn new(gtfs_url: String) -> Self {
        Self {
            trip_updates: DashMap::new(),
            // platforms: DashMap::new(), REMOVED
            platforms_v2: DashMap::new(),
            formations: DashMap::new(),
            station_messages: DashMap::new(),
            rid_to_trip_id: DashMap::new(),
            gtfs: GTFSManager::new(gtfs_url),
        }
    }
}

/// GTFS trip_id identifies a schedule, not an operating-day instance.
pub fn instance_key(trip_id: &str, service_date: NaiveDate) -> CompactString {
    CompactString::from(format!("{}@{}", trip_id, service_date.format("%Y%m%d")))
}

pub fn split_instance_key(key: &str) -> Option<(&str, NaiveDate)> {
    let (trip_id, date) = key.rsplit_once('@')?;
    Some((trip_id, NaiveDate::parse_from_str(date, "%Y%m%d").ok()?))
}
