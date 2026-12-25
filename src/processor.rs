use crate::darwin_types::{Loading, Location, Pport, Schedule, StationMessage, TrainOrder, TrainStatus};
use crate::state::{AppState, instance_key, split_instance_key};
use compact_str::CompactString;
// use anyhow::Result;

use chrono::{Duration, NaiveDate, TimeZone, Utc};
use chrono_tz::Europe::London;

use gtfs_realtime::{
    FeedEntity, TripUpdate, VehiclePosition,
    trip_update::{StopTimeEvent, StopTimeUpdate},
    trip_descriptor::ScheduleRelationship,
};

use std::collections::HashMap;

pub fn process_pmap(pport: Pport, state: &AppState) {
    for ur in [pport.update_record, pport.schedule_record].into_iter().flatten() {
        for schedule in ur.schedules {
            update_schedule(&schedule, state);
        }
        for deactivated in ur.deactivated {
            remove_rid(&deactivated.rid, state);
        }
        for ts in ur.train_status {
            update_trip(&ts, state);
        }
        for to in ur.train_order {
            update_trip_from_order(&to, state);
        }
        for msg in ur.station_message {
            process_station_message(&msg, state);
        }
        for load in ur.loading.iter().chain(ur.loading_alias.iter()) {
            process_loading(load, state);
        }
        for schedule_formation in ur.schedule_formations {
            process_formation(&schedule_formation, state);
        }
    }
}

fn remove_rid(rid: &str, state: &AppState) {
    if let Some((_, key)) = state.rid_to_trip_id.remove(rid) {
        state.trip_updates.remove(&key);
        state.trip_updates.remove(CompactString::from(format!("{key}_VP")).as_str());
        state.platforms_v2.remove(&key);
    }
}

fn update_schedule(schedule: &Schedule, state: &AppState) {
    if schedule.deleted {
        remove_rid(&schedule.rid, state);
        return;
    }
    let Ok(date) = NaiveDate::parse_from_str(&schedule.ssd, "%Y-%m-%d") else { return; };
    if !crate::gc::service_date_in_window(date, Utc::now()) { return; }
    let Some(matched) = state.gtfs.find_matching_trip(&schedule.uid, date) else { return; };
    let key = instance_key(&matched.trip_id, date);
    if schedule.whole_trip_canceled() {
        let mut tu = TripUpdate::default();
        tu.trip.trip_id = Some(matched.trip_id.to_string());
        tu.trip.start_date = Some(date.format("%Y%m%d").to_string());
        tu.trip.schedule_relationship = Some(ScheduleRelationship::Canceled as i32);
        tu.timestamp = Some(Utc::now().timestamp() as u64);
        state.rid_to_trip_id.insert(schedule.rid.clone(), key.clone());
        state.trip_updates.insert(key.clone(), FeedEntity {
            id: key.to_string(), trip_update: Some(tu), ..Default::default()
        });
        state.platforms_v2.remove(&key);
    } else if schedule.is_active.unwrap_or(true) {
        // A later active schedule can reinstate a previously canceled trip.
        // Remove the canceled record rather than mixing it with new forecasts.
        state.trip_updates.remove_if(&key, |_, entity|
            entity.trip_update.as_ref().is_some_and(|tu|
                tu.trip.schedule_relationship == Some(ScheduleRelationship::Canceled as i32)));
    }
}

fn process_formation(
    schedule_formation: &crate::formations::v2::ScheduleFormations,
    state: &AppState,
) {
    state
        .formations
        .insert(schedule_formation.rid.clone(), schedule_formation.clone());

    println!("Processed Formation for RID: {}", schedule_formation.rid);
}

fn update_trip(ts: &TrainStatus, state: &AppState) {
    let Ok(date_parsed) = NaiveDate::parse_from_str(&ts.ssd, "%Y-%m-%d") else {
        return;
    };
    if !crate::gc::service_date_in_window(date_parsed, Utc::now()) {
        return;
    }

    let Some(matched) = state.gtfs.find_matching_trip(&ts.uid, date_parsed) else {
        println!("No static match for UID: {} on {}", ts.uid, ts.ssd);
        return;
    };
    let trip_id = matched.trip_id.clone();

    let key = instance_key(&trip_id, date_parsed);
    // Store the dated instance, while the public RID compatibility API still
    // returns the canonical static trip ID.
    state.rid_to_trip_id.insert(ts.rid.clone(), key.clone());

    println!(
        "Processed TrainStatus for RID: {}, Trip: {}",
        ts.rid, trip_id
    );

    // The shared stop pattern is immutable and indexed by stop ID; a cursor
    // preserves forward matching for stations visited repeatedly on loop trips.
    let mut current_static_idx = 0;

    // Static GTFS may encode trips after midnight using times >= 24:00:00. Keep
    // that information for resolving Darwin's HH:MM-only realtime timestamps, but
    // do not use it to move the GTFS-RT start_date away from the service date.
    let trip_start_secs = matched.trip_start_seconds;

    // 2. Prepare GTFS-RT Entity
    let mut entity = state
        .trip_updates
        .entry(key.clone())
        .or_insert_with(|| {
            let mut fe = FeedEntity::default();
            fe.id = key.to_string();
            let mut tu = TripUpdate::default();
            tu.trip.trip_id = Some(trip_id.to_string());

            // GTFS-RT start_date is the GTFS service date (the date used to select
            // the static service), not necessarily the civil date of the first stop.
            // In static GTFS, after-midnight stop_times are commonly >= 24:00:00.
            // Adding those seconds to SSD incorrectly advances start_date by a day.
            tu.trip.start_date = Some(date_parsed.format("%Y%m%d").to_string());

            // route_id? We don't have it easily. gtfs-rt spec says optional if trip_id is unique.
            fe.trip_update = Some(tu);
            fe
        });

    let trip_update = entity.trip_update.as_mut().unwrap();
    if trip_update.trip.schedule_relationship == Some(ScheduleRelationship::Canceled as i32) {
        return;
    }
    trip_update.timestamp = Some(Utc::now().timestamp() as u64);

    // 3. Process Locations
    // Map Sequence -> (StopID, Platform)
    let mut platform_v2_updates: HashMap<u32, (CompactString, CompactString)> = HashMap::new();

    for loc in &ts.locations {
        // Check if tiploc exists
        if let Some(tiploc) = &loc.tiploc {
            // Map TIPLOC -> Stop ID
            let stop_id_opt = state.gtfs.get_stop_id(tiploc);

            if let Some(stop_id) = stop_id_opt {
                // Find matching sequence (Forward greedy match)
                let found_seq = matched.next_stop_sequence(&stop_id, &mut current_static_idx);

                let (scheduled_arr, scheduled_dep) = if found_seq.is_some() {
                    matched.scheduled_times_after_match(current_static_idx)
                } else {
                    (None, None)
                };

                // Platform Logic
                if let Some(plat) = &loc.platform {
                    // Suppression Check:
                    // 1. platsup="true" (Platform attr) -> Hide
                    // 2. suppr="true" (Location elem) -> Hide
                    // 3. cisPlatsup and conf are informational.
                    let is_suppressed = plat.platsup.unwrap_or(false) || loc.suppr.unwrap_or(false);

                    if !is_suppressed {
                        // Only update if not suppressed
                        if let Some(num) = &plat.number {
                            // V2 (Sequence based)
                            if let Some(seq) = found_seq {
                                platform_v2_updates.insert(seq, (stop_id.clone(), num.clone()));
                            }
                        }
                    }
                }

                // Delay / Time Logic
                if has_time_data(loc) {
                    let stu = build_stop_time_update(
                        loc,
                        &stop_id,
                        &ts.ssd,
                        found_seq,
                        trip_start_secs,
                        scheduled_arr,
                        scheduled_dep,
                    );
                    // Pass-only or unparseable forecasts are not passenger arrival/departure
                    // updates. Never overwrite a usable earlier update with an empty one.
                    if stu.arrival.is_none() && stu.departure.is_none() {
                        continue;
                    }

                    // Update Logic: Prefer sequence match if available
                    if let Some(seq) = found_seq {
                        if let Some(idx) = trip_update
                            .stop_time_update
                            .iter()
                            .position(|u| u.stop_sequence == Some(seq))
                        {
                            merge_stop_time_update(&mut trip_update.stop_time_update[idx], stu);
                        } else {
                            trip_update.stop_time_update.push(stu);
                        }
                    } else {
                        // Fallback to stop_id match
                        if let Some(existing_idx) = trip_update
                            .stop_time_update
                            .iter()
                            .position(|u| u.stop_sequence.is_none() && u.stop_id.as_deref() == Some(stop_id.as_str()))
                        {
                            merge_stop_time_update(&mut trip_update.stop_time_update[existing_idx], stu);
                        } else {
                            trip_update.stop_time_update.push(stu);
                        }
                    }
                }
            }
        }
    }

    // Sort updates by sequence
    trip_update
        .stop_time_update
        .sort_by_key(|u| u.stop_sequence.unwrap_or(u32::MAX));
    drop(entity);

    // Update Platform Maps
    if !platform_v2_updates.is_empty() {
        use crate::state::PlatformInfo;
        let mut platforms_entry = state.platforms_v2.entry(key.clone()).or_default();

        for (seq, (stop_id, plat)) in platform_v2_updates {
            // Check if we already have an entry for this sequence
            if let Some(existing) = platforms_entry.iter_mut().find(|p| p.sequence == seq) {
                existing.platform = plat;
                existing.stop_id = stop_id;
            } else {
                platforms_entry.push(PlatformInfo {
                    stop_id,
                    sequence: seq,
                    platform: plat,
                });
            }
        }
        // Keep sorted by sequence
        platforms_entry.sort_by_key(|p| p.sequence);
    }
}

fn update_trip_from_order(to: &TrainOrder, state: &AppState) {
    if let Some(set) = &to.set {
        let items = vec![&set.first, &set.second, &set.third];

        for (idx, item_opt) in items.iter().enumerate() {
            if let Some(item) = item_opt {
                if let Some(rid_data) = &item.rid {
                    if let Some(instance) = state.rid_to_trip_id.get(&rid_data.value) {
                        let Some((trip_id, service_date)) = split_instance_key(instance.value()) else {
                            continue;
                        };
                        // 1. Update Platform (existing logic) REMOVED
                        if let Some(_stop_id) = state.gtfs.get_stop_id(&to.tiploc) {
                            if let Some(_platform) = &to.platform {
                                // state
                                //     .platforms
                                //     .entry(trip_id.clone())
                                //     .or_default()
                                //     .insert(stop_id.clone(), platform.clone());
                            }
                        }

                        // 2. Update VehiclePosition for Consist
                        let vp_key = CompactString::from(format!("{}_VP", instance.value()));
                        let mut entity =
                            state.trip_updates.entry(vp_key.clone()).or_insert_with(|| {
                                let mut fe = FeedEntity::default();
                                fe.id = vp_key.to_string();
                                let mut vp = VehiclePosition::default();

                                // Library TripUpdate has TripDescriptor direct, but VehiclePosition?
                                // VehiclePosition typically has optional TripDescriptor.
                                // Let's check typical usage. Usually `vp.trip = Some(...)`
                                // I'll assume standard usage.
                                let mut td = gtfs_realtime::TripDescriptor::default();
                                td.trip_id = Some(trip_id.to_string());
                                td.start_date = Some(service_date.format("%Y%m%d").to_string());
                                vp.trip = Some(td);

                                fe.vehicle = Some(vp);
                                fe
                            });

                        let vp = entity.vehicle.as_mut().unwrap();

                        if let Some(stop_id) = state.gtfs.get_stop_id(&to.tiploc) {
                            vp.stop_id = Some(stop_id.to_string());
                        }

                        // Populate CarriageDetails
                        // Reuse existing entry if sequence matches, else create new.
                        let seq = (idx + 1) as u32;
                        let mut cd = gtfs_realtime::vehicle_position::CarriageDetails::default();
                        cd.id = Some(rid_data.value.to_string());
                        cd.label = item.train_id.clone().map(|s| s.into_string());
                        cd.carriage_sequence = Some(seq);

                        if let Some(existing) = vp
                            .multi_carriage_details
                            .iter_mut()
                            .find(|c| c.carriage_sequence == Some(seq))
                        {
                            *existing = cd;
                        } else {
                            vp.multi_carriage_details.push(cd);
                        }
                        // Keep sorted
                        vp.multi_carriage_details
                            .sort_by_key(|c| c.carriage_sequence.unwrap_or(0));

                        println!("Updated VP Consist for Trip {}", trip_id);
                    }
                }
            }
        }
    }
}

fn process_station_message(msg: &StationMessage, state: &AppState) {
    let full_msg = format!("{}: {}", msg.category, msg.message);
    state.station_messages.insert(msg.id.clone(), full_msg);
    println!("Processed StationMessage: {} ({})", msg.id, msg.category);
}

fn process_loading(load: &Loading, state: &AppState) {
    // Need Loading fields to be useful.
    if let Some(_trip_id) = state.rid_to_trip_id.get(&load.rid) {
        // TODO: Update OccupancyStatus if Loading struct has fields.
        // For now, valid placeholder.
        println!("Processed Loading for RID: {}", load.rid);
    }
}

fn has_time_data(loc: &Location) -> bool {
    // Check arr, dep, pass for 'et' or 'at'
    check_forecast(&loc.arr) || check_forecast(&loc.dep) || check_forecast(&loc.pass)
}

fn check_forecast(f: &Option<crate::darwin_types::Forecast>) -> bool {
    if let Some(f) = f {
        f.et.is_some() || f.at.is_some()
    } else {
        false
    }
}

fn merge_stop_time_update(old: &mut StopTimeUpdate, new: StopTimeUpdate) {
    if new.arrival.is_some() { old.arrival = new.arrival; }
    if new.departure.is_some() { old.departure = new.departure; }
}

fn build_stop_time_update(
    loc: &Location,
    stop_id: &str,
    ssd: &str,
    seq: Option<u32>,
    trip_start_secs: u32,
    scheduled_arr: Option<u32>,
    scheduled_dep: Option<u32>,
) -> StopTimeUpdate {
    let mut stu = StopTimeUpdate::default();
    stu.stop_id = Some(stop_id.to_string());
    stu.stop_sequence = seq;

    if let Some(arr) = &loc.arr {
        stu.arrival = parse_time_at_stop(arr, ssd, loc.wta.as_deref(), trip_start_secs, scheduled_arr.or(scheduled_dep));
    }
    if let Some(dep) = &loc.dep {
        let scheduled_departure = loc.wtd.as_deref().or(loc.ptd.as_deref());
        stu.departure = parse_time_at_stop(dep, ssd, scheduled_departure, trip_start_secs, scheduled_dep.or(scheduled_arr));
    } else if let Some(_pass) = &loc.pass {
        // Ignored
    }

    stu
}

fn parse_hm(time_str: &str) -> Option<(u32, u32)> {
    let mut parts = time_str.split(':');
    let hour: u32 = parts.next()?.parse().ok()?;
    let min: u32 = parts.next()?.parse().ok()?;

    if hour > 23 || min > 59 {
        return None;
    }

    Some((hour, min))
}

#[cfg(test)]
fn parse_time(
    f: &crate::darwin_types::Forecast,
    ssd: &str,
    scheduled_time: Option<&str>,
    trip_start_secs: u32,
) -> Option<StopTimeEvent> {
    parse_time_at_stop(f, ssd, scheduled_time, trip_start_secs, None)
}

fn parse_time_at_stop(
    f: &crate::darwin_types::Forecast,
    ssd: &str,
    scheduled_time: Option<&str>,
    trip_start_secs: u32,
    static_stop_seconds: Option<u32>,
) -> Option<StopTimeEvent> {
    let time_str = f.at.as_ref().or(f.et.as_ref())?;
    let (hour, min) = parse_hm(time_str)?;
    let forecast_secs = i64::from(hour * 3600 + min * 60);
    let day = 86_400_i64;
    // Prefer the precise extended-hour GTFS stop time. For unmatched operational
    // locations, anchor Darwin's scheduled clock to the trip origin instead.
    let reference = static_stop_seconds.map(i64::from).unwrap_or_else(|| {
        let start = i64::from(trip_start_secs);
        if let Some((h, m)) = scheduled_time.and_then(parse_hm) {
            let clock = i64::from(h * 3600 + m * 60);
            // Scheduled locations occur on/after the trip start, allowing a
            // small backwards difference for an arrival before first departure.
            let candidate = start.div_euclid(day) * day + clock;
            if candidate + day / 2 < start { candidate + day } else { candidate }
        } else { start }
    });
    // Select the civil day whose forecast clock is closest to that stop's
    // scheduled absolute clock. This handles both early and late midnight crossings.
    let day_offset = (reference - forecast_secs + day / 2).div_euclid(day);
    let date = NaiveDate::parse_from_str(ssd, "%Y-%m-%d")
        .ok()?
        .checked_add_signed(Duration::days(day_offset))?;
    let dt = date.and_hms_opt(hour, min, 0)?;

    // Darwin times are UK local time (Europe/London), not UTC.
    // Convert local wall-clock time to a Unix timestamp with DST awareness.
    let ts = match London.from_local_datetime(&dt) {
        chrono::LocalResult::Single(local_dt) => local_dt.timestamp(),
        chrono::LocalResult::Ambiguous(earliest, _) => earliest.timestamp(),
        chrono::LocalResult::None => {
            // Spring-forward DST gap: move forward one hour to the next valid local instant.
            let shifted = dt + Duration::hours(1);
            London.from_local_datetime(&shifted).earliest()?.timestamp()
        }
    };

    let mut event = StopTimeEvent::default();
    event.time = Some(ts);
    // Remove uncertainty for now
    Some(event)
}

#[cfg(test)]
mod tests {
    use super::{parse_time, parse_time_at_stop};
    use crate::darwin_types::Forecast;
    use chrono::{TimeZone, Utc};

    #[test]
    fn train_status_updates_do_not_mix_operating_dates() {
        use crate::state::{AppState, instance_key};
        use crate::darwin_types::Pport;
        let state = AppState::new("http://localhost".into());
        let today = Utc::now().with_timezone(&chrono_tz::Europe::London).date_naive();
        let tomorrow = today.succ_opt().unwrap();
        let id = "A12345_hash";
        state.gtfs.set_test_trip(id, &[today, tomorrow]);
        for (date, rid, time, platform) in [(today, "rid1", "12:01", "1"), (tomorrow, "rid2", "12:09", "2")] {
            let xml = format!(r#"<Pport><uR><TS rid="{rid}" uid="A12345" ssd="{date}"><Location tpl="STOP"><dep et="{time}"/><plat>{platform}</plat></Location></TS></uR></Pport>"#);
            let msg: Pport = quick_xml::de::from_str(&xml).unwrap();
            super::process_pmap(msg, &state);
        }
        let first = instance_key(id, today);
        let second = instance_key(id, tomorrow);
        let time = |key: &str| {
            let e = state.trip_updates.get(key).unwrap();
            let tu = e.trip_update.as_ref().unwrap();
            tu.stop_time_update[0].departure.as_ref().unwrap().time.unwrap()
        };
        assert_eq!(state.trip_updates.len(), 2);
        assert_ne!(time(first.as_str()), time(second.as_str()));
        assert_eq!(state.platforms_v2.get(&first).unwrap()[0].platform.as_str(), "1");
        assert_eq!(state.platforms_v2.get(&second).unwrap()[0].platform.as_str(), "2");
        // Existing static ID disappears during a refresh: the next cleanup
        // must evict both old instances without waiting for their forecasts.
        state.gtfs.set_test_trip("A12345_newhash", &[today, tomorrow]);
        crate::gc::cleanup_old_trips(&state, std::time::Duration::from_secs(3600));
        assert!(state.trip_updates.is_empty());
        assert!(state.platforms_v2.is_empty());
        assert!(state.rid_to_trip_id.is_empty());
    }

    #[test]
    fn schedule_cancellation_requires_all_passenger_calls() {
        use crate::darwin_types::Pport;
        let xml = r#"<Pport><sR><schedule rid="rid" uid="UID" ssd="2026-12-25"><OR tpl="A" can="true"/><PP tpl="X"/><IP tpl="B" can="true"/><DT tpl="C" can="true"/><cancelReason>1</cancelReason></schedule></sR></Pport>"#;
        let parsed: Pport = quick_xml::de::from_str(xml).unwrap();
        assert!(parsed.schedule_record.unwrap().schedules[0].whole_trip_canceled());
        let partial = xml.replace("tpl=\"B\" can=\"true\"", "tpl=\"B\" can=\"false\"");
        let parsed: Pport = quick_xml::de::from_str(&partial).unwrap();
        assert!(!parsed.schedule_record.unwrap().schedules[0].whole_trip_canceled());
    }

    #[test]
    fn early_arrival_at_after_midnight_stop_uses_previous_civil_day() {
        let forecast = Forecast { at: Some("23:59".into()), et: None };
        let actual = parse_time_at_stop(&forecast, "2026-12-24", Some("00:01"),
            23 * 3600 + 25 * 60, Some(24 * 3600 + 60)).unwrap();
        assert_eq!(actual.time, Some(Utc.with_ymd_and_hms(2026, 12, 24, 23, 59, 0)
            .single().unwrap().timestamp()));
    }

    #[test]
    fn parse_time_uses_london_timezone_in_winter() {
        let f = Forecast {
            et: Some("12:00".into()),
            at: None,
        };

        let event = parse_time(&f, "2026-01-15", None, 0).expect("expected parsed event");
        let expected = Utc
            .with_ymd_and_hms(2026, 1, 15, 12, 0, 0)
            .single()
            .expect("valid UTC datetime")
            .timestamp();

        assert_eq!(event.time, Some(expected));
    }

    #[test]
    fn parse_time_uses_london_timezone_in_summer_bst() {
        let f = Forecast {
            et: Some("12:00".into()),
            at: None,
        };

        let event = parse_time(&f, "2026-07-15", None, 0).expect("expected parsed event");
        // 12:00 in London during BST is 11:00 UTC.
        let expected = Utc
            .with_ymd_and_hms(2026, 7, 15, 11, 0, 0)
            .single()
            .expect("valid UTC datetime")
            .timestamp();

        assert_eq!(event.time, Some(expected));
    }
    #[test]
    fn parse_time_rolls_forecast_over_midnight() {
        let f = Forecast {
            et: Some("00:12".into()),
            at: None,
        };

        // A 23:11 scheduled stop reported as 00:12 is 61 minutes late on the next day,
        // not 22h59 early on the service date.
        let event = parse_time(&f, "2026-08-07", Some("23:11"), 21 * 60 * 60)
            .expect("expected parsed event");
        let expected = Utc
            .with_ymd_and_hms(2026, 8, 7, 23, 12, 0)
            .single()
            .expect("valid UTC datetime")
            .timestamp();

        // 00:12 Europe/London on Aug 8 is 23:12 UTC on Aug 7 during BST.
        assert_eq!(event.time, Some(expected));
    }

    #[test]
    fn parse_time_respects_static_after_midnight_trip_start() {
        let f = Forecast {
            et: Some("00:12".into()),
            at: None,
        };

        // 24:05 in static GTFS means 00:05 on the civil day after the service date.
        let event = parse_time(&f, "2026-08-07", Some("00:10"), 24 * 60 * 60 + 5 * 60)
            .expect("expected parsed event");
        let expected = Utc
            .with_ymd_and_hms(2026, 8, 7, 23, 12, 0)
            .single()
            .expect("valid UTC datetime")
            .timestamp();

        assert_eq!(event.time, Some(expected));
    }

}
