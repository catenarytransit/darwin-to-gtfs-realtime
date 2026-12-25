use crate::state::{AppState, instance_key};
use compact_str::CompactString;

use anyhow::Result;
use gtfs_realtime::{FeedHeader, FeedMessage};

use prost::Message;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

pub fn save_state(state: &AppState, dir: &str) -> Result<()> {
    let _ = std::fs::create_dir_all(dir);

    // 1. Save Trips (Protobuf)
    let trips_path = format!("{}/trips.pb", dir);
    let mut msg = FeedMessage::default();
    msg.header = FeedHeader::default();
    msg.header.gtfs_realtime_version = "2.0".to_string();
    msg.header.timestamp = Some(chrono::Utc::now().timestamp() as u64);

    for r in state.trip_updates.iter() {
        msg.entity.push(r.value().clone());
    }

    let mut buf = Vec::new();
    msg.encode(&mut buf)?;
    let mut f = File::create(trips_path)?;
    f.write_all(&buf)?;

    // 2. Save Platforms V2 (Bincode)
    let platforms_v2_path = format!("{}/platforms_by_instance.bin", dir);
    // Collect DashMap to HashMap for serialization
    let mut v2_map = std::collections::HashMap::new();
    for r in state.platforms_v2.iter() {
        v2_map.insert(r.key().clone(), r.value().clone());
    }
    let f = File::create(platforms_v2_path)?;
    bincode::serialize_into(f, &v2_map)?;

    let rid_map: std::collections::HashMap<CompactString, CompactString> =
        state.rid_to_trip_id.iter().map(|r| (r.key().clone(), r.value().clone())).collect();
    bincode::serialize_into(File::create(format!("{dir}/rid_by_instance.bin"))?, &rid_map)?;

    // 3. Save Formations V2 (Bincode)
    let formations_path = format!("{}/formations.bin", dir);
    let mut formations_map = std::collections::HashMap::new();
    for r in state.formations.iter() {
        formations_map.insert(r.key().clone(), r.value().clone());
    }
    let f = File::create(formations_path)?;
    bincode::serialize_into(f, &formations_map)?;

    // 4. Save Formations V1 (Bincode)
    let formations_v1_path = format!("{}/formations_v1.bin", dir);
    let mut formations_v1_map = std::collections::HashMap::new();
    for r in state.formations.iter() {
        formations_v1_map.insert(
            r.key().clone(),
            crate::formations::v1::ScheduleFormations::from(r.value().clone()),
        );
    }
    let f_v1 = File::create(formations_v1_path)?;
    bincode::serialize_into(f_v1, &formations_v1_map)?;

    Ok(())
}

pub fn load_state(state: &AppState, dir: &str) -> Result<()> {
    let trips_path = format!("{}/trips.pb", dir);
    if Path::new(&trips_path).exists() {
        let mut f = File::open(trips_path)?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf)?;

        if let Ok(msg) = FeedMessage::decode(&buf[..]) {
            for entity in msg.entity {
                let Some(trip) = crate::gc::descriptor(&entity) else { continue; };
                let Some(id) = trip.trip_id.as_deref() else { continue; };
                let Some(date) = trip.start_date.as_deref()
                    .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y%m%d").ok())
                else { continue; };
                let key = instance_key(id, date);
                // Legacy records keyed only by static ID can contain forecasts
                // from several dates. Do not migrate ambiguous data.
                if entity.id == key.as_str()
                    || (entity.vehicle.is_some() && entity.id == format!("{key}_VP"))
                {
                    state.trip_updates.insert(CompactString::from(entity.id.clone()), entity);
                }
            }
            println!("Loaded {} trips from disk.", state.trip_updates.len());
        }
    }

    // Platform loading removed

    // Load Platforms V2 (Bincode)
    let platforms_v2_path = format!("{}/platforms_by_instance.bin", dir);
    if Path::new(&platforms_v2_path).exists() {
        let f = File::open(platforms_v2_path)?;
        let v2_map: std::collections::HashMap<CompactString, Vec<crate::state::PlatformInfo>> =
            bincode::deserialize_from(f)?;

        for (trip_id, info) in v2_map {
            state.platforms_v2.insert(trip_id, info);
        }
        println!(
            "Loaded platforms_v2 for {} trips.",
            state.platforms_v2.len()
        );
    }

    let rid_path = format!("{dir}/rid_by_instance.bin");
    if Path::new(&rid_path).exists() {
        let rid_map: std::collections::HashMap<CompactString, CompactString> =
            bincode::deserialize_from(File::open(rid_path)?)?;
        for (rid, key) in rid_map {
            state.rid_to_trip_id.insert(rid, key);
        }
    }

    // 3. Load Formations (Bincode)
    let formations_path = format!("{}/formations.bin", dir);
    if Path::new(&formations_path).exists() {
        let f = File::open(formations_path)?;
        let formations_map: std::collections::HashMap<
            CompactString,
            crate::formations::v2::ScheduleFormations,
        > = bincode::deserialize_from(f)?;

        for (rid, formation) in formations_map {
            state.formations.insert(rid, formation);
        }
        println!("Loaded {} formations.", state.formations.len());
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtfs_realtime::{FeedEntity, TripUpdate};

    #[test]
    fn legacy_undated_keys_are_discarded_and_dated_records_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let make = |date: &str, key: &str| {
            let mut tu = TripUpdate::default();
            tu.trip.trip_id = Some("A123_hash".into());
            tu.trip.start_date = Some(date.into());
            FeedEntity { id: key.into(), trip_update: Some(tu), ..Default::default() }
        };
        let mut msg = FeedMessage::default();
        msg.header.gtfs_realtime_version = "2.0".into();
        msg.entity = vec![
            make("20261224", "A123_hash"),
            make("20261224", "A123_hash@20261224"),
            make("20261225", "A123_hash@20261225"),
        ];
        std::fs::write(dir.path().join("trips.pb"), msg.encode_to_vec()).unwrap();
        let state = AppState::new("http://localhost".into());
        load_state(&state, path).unwrap();
        assert_eq!(state.trip_updates.len(), 2);
        assert!(!state.trip_updates.contains_key("A123_hash"));
        state.rid_to_trip_id.insert("rid".into(), "A123_hash@20261225".into());
        state.platforms_v2.insert("A123_hash@20261225".into(), vec![crate::state::PlatformInfo {
            stop_id: "STOP".into(), sequence: 1, platform: "2".into(),
        }]);
        save_state(&state, path).unwrap();
        let restored = AppState::new("http://localhost".into());
        load_state(&restored, path).unwrap();
        assert_eq!(restored.trip_updates.len(), 2);
        assert_eq!(restored.rid_to_trip_id.get("rid").unwrap().value().as_str(), "A123_hash@20261225");
        assert_eq!(restored.platforms_v2.get("A123_hash@20261225").unwrap()[0].platform.as_str(), "2");
    }
}
