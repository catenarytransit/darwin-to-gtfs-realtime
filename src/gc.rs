use crate::state::{AppState, split_instance_key};
use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Europe::London;
use compact_str::CompactString;
use gtfs_realtime::{FeedEntity, TripDescriptor, trip_descriptor::ScheduleRelationship};
use std::time::Duration;

// Permit overnight trips and near-future forecasts, but never let historical
// service dates accumulate indefinitely (even if an event timestamp is wrong).
pub fn service_date_in_window(date: NaiveDate, now: DateTime<Utc>) -> bool {
    let today = now.with_timezone(&London).date_naive();
    (-1..=1).contains(&date.signed_duration_since(today).num_days())
}

pub fn descriptor(entity: &FeedEntity) -> Option<&TripDescriptor> {
    entity.trip_update.as_ref().map(|tu| &tu.trip)
        .or_else(|| entity.vehicle.as_ref()?.trip.as_ref())
}

pub fn current_entity(state: &AppState, entity: &FeedEntity, now: DateTime<Utc>, threshold: Duration) -> bool {
    let Some(trip) = descriptor(entity) else { return false; };
    let Some(id) = trip.trip_id.as_deref() else { return false; };
    let Some(date) = trip.start_date.as_deref()
        .and_then(|s| NaiveDate::parse_from_str(s, "%Y%m%d").ok()) else { return false; };
    if !service_date_in_window(date, now) { return false; }
    if state.gtfs.has_data() && !state.gtfs.trip_runs_on_date(id, date) { return false; }

    let last_event = entity.trip_update.as_ref().and_then(|tu| {
        tu.stop_time_update.iter()
            .flat_map(|stu| [&stu.arrival, &stu.departure])
            .filter_map(|event| event.as_ref()?.time)
            .max()
    });
    match last_event {
        Some(last) => last.saturating_add(threshold.as_secs() as i64) >= now.timestamp(),
        // Platform-only and canceled instances may still be useful today or
        // tomorrow. For yesterday, retain only recently received data.
        None => date >= now.with_timezone(&London).date_naive()
            || entity.trip_update.as_ref().and_then(|tu| tu.timestamp)
                .is_some_and(|last| last.saturating_add(threshold.as_secs()) >= now.timestamp() as u64),
    }
}

pub fn publishable(entity: &FeedEntity) -> bool {
    entity.trip_update.as_ref().is_some_and(|tu| {
        tu.trip.schedule_relationship == Some(ScheduleRelationship::Canceled as i32)
            || tu.delay.is_some()
            || tu.stop_time_update.iter().any(|stu| {
                [&stu.arrival, &stu.departure].into_iter()
                    .any(|event| event.as_ref().is_some_and(|e| e.time.is_some() || e.delay.is_some()))
            })
    })
}

// Legacy platform and RID endpoints lack a service-date parameter. Prefer the
// current service day, falling back to yesterday only for an active overnight trip.
// Upcoming dates must never overwrite today's platform/formation data.
pub fn select_instance<'a>(
    state: &AppState, key: &'a str, now: DateTime<Utc>, requested_date: Option<NaiveDate>,
) -> Option<&'a str> {
    let (trip_id, date) = split_instance_key(key)?;
    let today = now.with_timezone(&London).date_naive();
    if !service_date_in_window(date, now) { return None; }
    if let Some(requested) = requested_date {
        if date != requested { return None; }
    } else {
        if date > today { return None; }
        if date < today && state.trip_updates.contains_key(&crate::state::instance_key(trip_id, today)) {
            return None;
        }
    }
    let entity = state.trip_updates.get(key)?;
    current_entity(state, entity.value(), now, Duration::from_secs(3600)).then_some(trip_id)
}

pub fn cleanup_old_trips(state: &AppState, threshold: Duration) {
    let now = Utc::now();
    let before = state.trip_updates.len();
    state.trip_updates.retain(|_, entity| current_entity(state, entity, now, threshold));
    state.platforms_v2.retain(|key, _| state.trip_updates.contains_key(key));
    state.rid_to_trip_id.retain(|_, key| state.trip_updates.contains_key(key));
    let count = before.saturating_sub(state.trip_updates.len());
    if count > 0 {
        println!("GC: Removed {count} expired or obsolete trip instances");
    }

    // GC for formations
    // "only if the trip has already passed and the departures were more than 24hrs ago"
    // RIDs start with YYYYMMDD. We can use this to reliably determine if it's an old schedule.
    let mut formations_to_remove: Vec<CompactString> = Vec::new();
    for r in state.formations.iter() {
        let rid = r.key();
        if rid.len() >= 8 {
            if let Ok(schedule_date) = chrono::NaiveDate::parse_from_str(&rid[0..8], "%Y%m%d") {
                // schedule_date is the YYYYMMDD of the trip.
                // The trip could depart at 23:59 that day.
                // So max departure could be schedule date + 24 hours.
                // We want to remove if those departures were > 48 hours ago.
                // Therefore, if now > schedule_date at midnight + 72 hours.
                let schedule_timestamp = schedule_date
                    .and_hms_opt(0, 0, 0)
                    .unwrap_or_default()
                    .and_utc()
                    .timestamp();

                // 3 days * 24 hours * 3600 seconds = 259200
                if now.timestamp() > schedule_timestamp + 259200 {
                    formations_to_remove.push(rid.clone());
                }
            }
        }
    }

    let f_count = formations_to_remove.len();
    if f_count > 0 {
        println!("GC: Found {} expired formations. Cleaning up...", f_count);
        for rid in formations_to_remove {
            state.formations.remove(&rid);
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::instance_key;
    use gtfs_realtime::{TripUpdate, trip_update::{StopTimeEvent, StopTimeUpdate}};

    fn entity(id: &str, date: NaiveDate, time: Option<i64>) -> FeedEntity {
        let mut tu = TripUpdate::default();
        tu.trip.trip_id = Some(id.to_owned());
        tu.trip.start_date = Some(date.format("%Y%m%d").to_string());
        if let Some(time) = time {
            let mut stu = StopTimeUpdate::default();
            stu.departure = Some(StopTimeEvent { time: Some(time), ..Default::default() });
            tu.stop_time_update.push(stu);
        }
        FeedEntity { id: instance_key(id, date).to_string(), trip_update: Some(tu), ..Default::default() }
    }

    #[test]
    fn expires_empty_and_obsolete_instances_but_preserves_active_overnight() {
        let state = AppState::new("http://localhost".into());
        let now = Utc::now();
        let today = now.with_timezone(&London).date_naive();
        let yesterday = today.pred_opt().unwrap();
        let old = yesterday.pred_opt().unwrap();
        for (rid, date, time) in [
            ("rid_active", yesterday, Some(now.timestamp())),
            ("rid_today", today, None),
            ("rid_empty_old", old, None),
            ("rid_bad_time", old, Some(now.timestamp() + 3600)),
            ("rid_finished", today, Some(now.timestamp() - 7200)),
        ] {
            let key = instance_key(rid, date);
            state.trip_updates.insert(key.clone(), entity(rid, date, time));
            state.rid_to_trip_id.insert(rid.into(), key);
        }
        cleanup_old_trips(&state, Duration::from_secs(3600));
        assert_eq!(state.trip_updates.len(), 2);
        assert_eq!(state.rid_to_trip_id.len(), 2);
        assert!(state.rid_to_trip_id.contains_key("rid_active"));
        assert!(state.rid_to_trip_id.contains_key("rid_today"));
    }

    #[test]
    fn same_static_id_on_two_dates_and_no_empty_publication() {
        let state = AppState::new("http://localhost".into());
        let now = Utc::now();
        let today = now.with_timezone(&London).date_naive();
        let yesterday = today.pred_opt().unwrap();
        let old = entity("A12345_hash", yesterday, Some(now.timestamp()));
        let current = entity("A12345_hash", today, None);
        assert_ne!(old.id, current.id);
        assert!(publishable(&old));
        assert!(!publishable(&current));
        state.trip_updates.insert(old.id.clone().into(), old);
        state.trip_updates.insert(current.id.clone().into(), current.clone());
        assert_eq!(state.trip_updates.len(), 2);
        assert!(select_instance(&state, &instance_key("A12345_hash", yesterday), now, None).is_none());
        assert_eq!(select_instance(&state, &instance_key("A12345_hash", yesterday), now, Some(yesterday)), Some("A12345_hash"));
        let mut canceled = current;
        canceled.trip_update.as_mut().unwrap().trip.schedule_relationship = Some(ScheduleRelationship::Canceled as i32);
        assert!(publishable(&canceled));
    }
}
